import { useState, useEffect, useRef, useMemo } from 'react';
import {
  Save,
  Pill,
  Plus,
  Trash2,
  Loader2,
  Image as ImageIcon,
  Edit2,
  Layers,
  Tags,
  Percent,
  ScanBarcode,
} from 'lucide-react';
import {
  getCategories,
  getBrands,
  Category,
  Brand,
  addItem,
  updateItem,
  addItemUnit,
  updateItemUnit,
  deleteItemUnit,
  setItemPrice,
  getItem,
  saveItemPriceTiers,
} from '../../lib/api';
import { usePermissions } from '../../lib/permissions';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { useBarcodeScanner, playScanBeep } from '../../hooks/useBarcodeScanner';
import { toRegistrationCode } from '../../lib/barcode';
import { findItemByScan } from '../../lib/itemLookup';
import BarcodeCameraModal from '../../components/ui/BarcodeCameraModal';
import TabBar, { TabItem } from '../../components/ui/TabBar';
import { toast } from '../../components/ui/Toast';
import Select from '../../components/ui/Select';

interface ItemDrawerProps {
  isOpen: boolean;
  onClose: () => void;
  onItemAdded: () => void;
  editItemId?: string | null;
  /** Barcode to prefill when registering a new product straight from a scan. */
  initialBarcode?: string | null;
}

interface DraftUnit {
  tempId: string;
  savedId?: string;
  unit_name: string;
  conversion: number;
  is_base: boolean;
  barcode?: string;
}

interface DraftPrices {
  [tempId: string]: {
    regular: number;
    member: number;
    vip: number;
  };
}

type ActiveTab = 'info' | 'pricing' | 'inventory';

export default function ItemDrawer({ isOpen, onClose, onItemAdded, editItemId, initialBarcode }: ItemDrawerProps) {
  const { can } = usePermissions();
  const [activeTab, setActiveTab] = useState<ActiveTab>('info');
  const [categories, setCategories] = useState<Category[]>([]);
  const [brands, setBrands] = useState<Brand[]>([]);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [isLoadingEdit, setIsLoadingEdit] = useState(false);
  const [showCameraScanner, setShowCameraScanner] = useState(false);

  // Returns the matching product when `code` already belongs to a different item.
  const findBarcodeOwner = async (code: string) => {
    const owner = await findItemByScan(
      { raw: code, gs1: null, candidates: [code] },
      { activeOnly: false }
    ).catch(() => null);
    return owner && owner.id !== editItemId ? owner : null;
  };

  // A scan (hardware 1D/2D scanner or camera) fills the barcode field. 2D GS1 codes also carry
  // batch/serial/expiry that differ per pack, so only the stable GTIN is stored.
  const handleScannedBarcode = async (raw: string) => {
    const code = toRegistrationCode(raw);
    if (!code) return;
    setFormData((prev) => ({ ...prev, barcode: code }));

    const owner = await findBarcodeOwner(code);
    if (owner) {
      playScanBeep(false);
      toast.warning('Barcode sudah terdaftar', `Dipakai oleh "${owner.name}" (${owner.sku}).`);
    } else {
      playScanBeep(true);
    }
  };

  // Accept scans wherever focus is, except the per-unit barcode cells (those take typed/scanned input as-is).
  useBarcodeScanner(handleScannedBarcode, {
    enabled: isOpen && !showCameraScanner,
    allowInInputs: (el) => !el.hasAttribute('data-unit-barcode'),
    playBeep: false,
  });

  const fileInputRef = useRef<HTMLInputElement>(null);
  const [imagePreview, setImagePreview] = useState<string | null>(null);

  const [formData, setFormData] = useState({
    sku: '',
    name: '',
    generic_name: '',
    barcode: '',
    category_id: '',
    brand_id: '',
    hpp_method: 'avg',
    min_stock: 0,
    has_expiry: 0,
    requires_prescription: 0,
    cost_price: 0,
    rack_location: '',
    item_type: 'INV',
  });

  const [draftUnits, setDraftUnits] = useState<DraftUnit[]>([]);
  const [draftPrices, setDraftPrices] = useState<DraftPrices>({});
  const [draftTiers, setDraftTiers] = useState<Array<{ tempId: string; max_qty: number; price: number }>>([]);
  // Removing every tier only counts when this item's tiers were read first; otherwise an empty list means "unknown".
  const [tiersLoaded, setTiersLoaded] = useState(false);

  useEffect(() => {
    if (isOpen) {
      setActiveTab('info');
      getCategories().then(setCategories);
      getBrands().then(setBrands);
      setImagePreview(null);
      setTiersLoaded(false);

      if (editItemId) {
        setIsLoadingEdit(true);
        getItem(editItemId)
          .then((data) => {
            const { item, units, prices, price_tiers } = data;

            setFormData({
              sku: item.sku,
              name: item.name,
              generic_name: item.generic_name || '',
              barcode: item.barcode || '',
              category_id: item.category_id || '',
              brand_id: item.brand_id || '',
              hpp_method: item.hpp_method || 'avg',
              min_stock: item.min_stock || 0,
              has_expiry: item.has_expiry || 0,
              requires_prescription: item.requires_prescription || 0,
              cost_price: item.cost_price || 0,
              rack_location: item.rack_location || '',
              item_type: item.item_type || 'INV',
            });

            const loadedUnits: DraftUnit[] = units.map((u) => ({
              tempId: `loaded-${u.id}`,
              savedId: u.id,
              unit_name: u.unit_name,
              conversion: u.conversion,
              is_base: u.is_base === 1,
              barcode: u.barcode || '',
            }));
            setDraftUnits(loadedUnits);

            const loadedPrices: DraftPrices = {};
            units.forEach((u) => {
              const uPrices = prices.filter((p) => p.unit_id === u.id);
              loadedPrices[`loaded-${u.id}`] = {
                regular: uPrices.find((p) => p.customer_tier === 'regular')?.price || 0,
                member: uPrices.find((p) => p.customer_tier === 'member')?.price || 0,
                vip: uPrices.find((p) => p.customer_tier === 'vip')?.price || 0,
              };
            });
            setDraftPrices(loadedPrices);

            if (price_tiers && price_tiers.length > 0) {
              setDraftTiers(
                price_tiers.map((t) => ({
                  tempId: Math.random().toString(36).substring(2, 9),
                  max_qty: t.max_qty,
                  price: t.price,
                }))
              );
            } else {
              setDraftTiers([]);
            }
            setTiersLoaded(true);
          })
          .finally(() => setIsLoadingEdit(false));
      } else {
        setFormData({
          sku: `MED-${Math.floor(1000 + Math.random() * 9000)}`,
          name: '',
          generic_name: '',
          barcode: initialBarcode || '',
          category_id: '',
          brand_id: '',
          hpp_method: 'avg',
          min_stock: 10,
          has_expiry: 0,
          requires_prescription: 0,
          cost_price: 0,
          rack_location: 'R01',
          item_type: 'INV',
        });
        setDraftUnits([{ tempId: 'base', unit_name: 'PCS', conversion: 1, is_base: true }]);
        setDraftPrices({ base: { regular: 0, member: 0, vip: 0 } });
        setDraftTiers([]);
      }
    }
  }, [isOpen, editItemId]);

  useEffect(() => {
    setDraftPrices((prev) => {
      const next = { ...prev };
      draftUnits.forEach((u) => {
        if (!next[u.tempId]) next[u.tempId] = { regular: 0, member: 0, vip: 0 };
      });
      return next;
    });
  }, [draftUnits]);

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!isOpen) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault();
        handleSubmit();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [isOpen, formData, draftUnits, draftPrices, draftTiers]);

  const handleImageChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (file) {
      const reader = new FileReader();
      reader.onloadend = () => {
        setImagePreview(reader.result as string);
      };
      reader.readAsDataURL(file);
    }
  };

  const addConversionRow = () =>
    setDraftUnits([
      ...draftUnits,
      { tempId: Math.random().toString(36).substring(2, 9), unit_name: '', conversion: 2, is_base: false },
    ]);

  const updateDraftUnit = (tempId: string, field: keyof DraftUnit, value: any) =>
    setDraftUnits(draftUnits.map((u) => (u.tempId === tempId ? { ...u, [field]: value } : u)));

  const removeDraftUnit = (tempId: string) =>
    setDraftUnits(draftUnits.filter((u) => u.tempId !== tempId));

  const addTierRow = () => {
    const lastTier = draftTiers[draftTiers.length - 1];
    const newMax = lastTier ? lastTier.max_qty + 50 : 10;
    setDraftTiers([
      ...draftTiers,
      { tempId: Math.random().toString(36).substring(2, 9), max_qty: newMax, price: lastTier ? lastTier.price : 0 },
    ]);
  };

  const updateDraftTier = (tempId: string, field: 'max_qty' | 'price', value: number) =>
    setDraftTiers(draftTiers.map((t) => (t.tempId === tempId ? { ...t, [field]: value } : t)));

  const removeDraftTier = (tempId: string) =>
    setDraftTiers(draftTiers.filter((t) => t.tempId !== tempId));

  const updatePrice = (tempId: string, tier: 'regular' | 'member' | 'vip', value: number) => {
    setDraftPrices((prev) => ({ ...prev, [tempId]: { ...prev[tempId], [tier]: value } }));
  };

  const baseUnit = draftUnits.find((u) => u.is_base) || draftUnits[0];
  const basePrice = baseUnit ? draftPrices[baseUnit.tempId]?.regular || 0 : 0;
  const marginPreview = useMemo(() => {
    const cost = Number(formData.cost_price) || 0;
    if (cost <= 0 || basePrice <= 0) return null;
    const profit = basePrice - cost;
    const marginPct = ((profit / basePrice) * 100).toFixed(1);
    return { profit, marginPct };
  }, [formData.cost_price, basePrice]);

  const handleSubmit = async () => {
    if (!formData.name.trim() || !formData.sku.trim()) {
      return toast.info('Nama item dan Kode SKU wajib diisi.');
    }
    if (draftUnits.some((u) => !u.unit_name.trim())) {
      return toast.info('Semua nama satuan kemasan harus diisi.');
    }

    setIsSubmitting(true);
    try {
      const barcodeToSave = formData.barcode.trim();
      if (barcodeToSave) {
        const owner = await findBarcodeOwner(barcodeToSave);
        if (owner) {
          setIsSubmitting(false);
          return toast.error('Barcode sudah terdaftar', `Dipakai oleh "${owner.name}" (${owner.sku}).`);
        }
      }

      const cleanPayload = {
        ...formData,
        barcode: formData.barcode.trim() || undefined,
        generic_name: formData.generic_name.trim() || undefined,
        category_id: formData.category_id || undefined,
        brand_id: formData.brand_id || undefined,
        cost_price: Number(formData.cost_price) || 0,
        rack_location: formData.rack_location.trim() || undefined,
        item_type: formData.item_type || 'INV',
        notes: undefined,
        wholesale_price: 0,
      };

      let targetItemId = editItemId;

      if (editItemId) {
        await updateItem(editItemId, cleanPayload);
        await syncUnitsAndPrices(editItemId, true, draftUnits, draftPrices);
      } else {
        const newItem = await addItem(cleanPayload);
        targetItemId = newItem.id;
        await syncUnitsAndPrices(newItem.id, false, draftUnits, draftPrices);
      }

      if (targetItemId && (draftTiers.length > 0 || (editItemId && tiersLoaded))) {
        await saveItemPriceTiers(
          targetItemId,
          null,
          draftTiers.map((t) => ({ max_qty: Number(t.max_qty), price: Number(t.price) }))
        );
      }

      toast.success(editItemId ? 'Data produk berhasil diperbarui.' : 'Produk baru berhasil ditambahkan.');
      onItemAdded();
      onClose();
    } catch (error) {
      console.error('Backend Error:', error);
      toast.error(`Gagal menyimpan data produk: ${error}`);
    } finally {
      setIsSubmitting(false);
    }
  };

  async function syncUnitsAndPrices(
    itemId: string,
    isEdit: boolean,
    units: DraftUnit[],
    pricesMap: DraftPrices
  ) {
    if (isEdit) {
      const originalData = await getItem(itemId);
      const existingUnitIds = originalData.units.map((u) => u.id);
      const draftUnitIds = units.filter((u) => u.savedId).map((u) => u.savedId as string);

      for (const id of existingUnitIds.filter((id) => !draftUnitIds.includes(id))) {
        await deleteItemUnit(id);
      }

      for (const unit of units) {
        let savedUnitId = unit.savedId;
        if (unit.savedId) {
          await updateItemUnit(
            unit.savedId,
            unit.unit_name.trim(),
            unit.conversion,
            unit.is_base ? 1 : 0,
            unit.barcode?.trim()
          );
        } else {
          const newU = await addItemUnit(
            itemId,
            unit.unit_name.trim(),
            unit.conversion,
            unit.is_base ? 1 : 0,
            unit.barcode?.trim()
          );
          savedUnitId = newU.id;
        }
        const prices = pricesMap[unit.tempId];
        if (prices && savedUnitId) {
          await setItemPrice(itemId, savedUnitId, 'regular', prices.regular);
          await setItemPrice(itemId, savedUnitId, 'member', prices.member || prices.regular);
          await setItemPrice(itemId, savedUnitId, 'vip', prices.vip || prices.regular);
        }
      }
    } else {
      for (const unit of units) {
        const savedUnit = await addItemUnit(
          itemId,
          unit.unit_name.trim(),
          unit.conversion,
          unit.is_base ? 1 : 0,
          unit.barcode?.trim()
        );
        const prices = pricesMap[unit.tempId];
        if (prices) {
          await setItemPrice(itemId, savedUnit.id, 'regular', prices.regular);
          await setItemPrice(itemId, savedUnit.id, 'member', prices.member || prices.regular);
          await setItemPrice(itemId, savedUnit.id, 'vip', prices.vip || prices.regular);
        }
      }
    }
  }

  const TABS: TabItem<ActiveTab>[] = [
    { id: 'info', label: 'Informasi', icon: Pill },
    {
      id: 'pricing',
      label: 'Harga & Satuan',
      icon: Tags,
      badge: draftUnits.length > 1 ? draftUnits.length : null,
    },
    {
      id: 'inventory',
      label: 'Grosir & Stok',
      icon: Layers,
      badge: draftTiers.length > 0 ? draftTiers.length : null,
    },
  ];

  if (!isOpen) return null;

  const uniqueCategories = Array.from(
    new Map(categories.map((c) => [c.name.trim().toUpperCase(), c])).values()
  );
  const uniqueBrands = Array.from(
    new Map(brands.map((b) => [b.name.trim().toUpperCase(), b])).values()
  );

  return (
    <Modal
      isOpen={isOpen}
      onClose={onClose}
      size="3xl"
      title={editItemId ? 'Edit Produk' : 'Tambah Produk'}
      icon={Pill}
      noPadding={true}
      footer={
        !isLoadingEdit ? (
          <div className="flex items-center justify-between w-full">
            <div className="text-xs text-dim hidden sm:flex items-center gap-1.5">
              <kbd className="px-1.5 py-0.5 rounded-md bg-muted border border-line font-mono text-[11px] text-body">
                Ctrl+S
              </kbd>
              <span>Simpan cepat</span>
            </div>
            <div className="flex items-center gap-2 ml-auto">
              <Button type="button" variant="outline" onClick={onClose}>
                Batal
              </Button>
              <Button type="button" variant="primary" onClick={handleSubmit} loading={isSubmitting}>
                {!isSubmitting && <Save size={15} />}
                {editItemId ? 'Simpan Perubahan' : 'Simpan Produk'}
              </Button>
            </div>
          </div>
        ) : null
      }
    >
      {isLoadingEdit ? (
        <div className="py-20 flex flex-col items-center justify-center text-dim">
          <Loader2 className="animate-spin mb-2.5 text-primary" size={24} />
          <p className="text-xs font-medium">Memuat data produk...</p>
        </div>
      ) : (
        <div className="flex flex-col">
          <div className="px-5 py-3 border-b border-line bg-muted/30">
            <TabBar tabs={TABS} activeTab={activeTab} onTabChange={setActiveTab} />
          </div>

          <div className="p-5 overflow-y-auto max-h-[62vh] custom-scrollbar space-y-4">
            {activeTab === 'info' && (
              <div className="space-y-4 animate-fade-in">
                <div className="flex flex-col sm:flex-row gap-4 p-4 bg-muted/40 border border-line rounded-xl">
                  <div
                    onClick={() => fileInputRef.current?.click()}
                    className="w-24 h-24 shrink-0 border border-dashed border-line-strong rounded-lg flex flex-col items-center justify-center cursor-pointer hover:border-primary hover:bg-primary-soft/40 transition-colors overflow-hidden relative group bg-card"
                    title="Unggah foto produk"
                  >
                    <input
                      type="file"
                      ref={fileInputRef}
                      onChange={handleImageChange}
                      className="hidden"
                      accept="image/*"
                    />
                    {imagePreview ? (
                      <>
                        <img src={imagePreview} alt="Preview" className="w-full h-full object-cover" />
                        <div className="absolute inset-0 bg-black/50 flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity">
                          <Edit2 className="text-white" size={16} />
                        </div>
                      </>
                    ) : (
                      <>
                        <ImageIcon size={18} className="text-dim group-hover:text-primary mb-1" />
                        <span className="text-[11px] font-medium text-dim group-hover:text-primary">
                          Foto
                        </span>
                      </>
                    )}
                  </div>

                  <div className="flex-1 space-y-3">
                    <div>
                      <label className="block text-xs font-semibold text-heading mb-1">
                        Nama Produk <span className="text-danger">*</span>
                      </label>
                      <input
                        type="text"
                        autoFocus
                        value={formData.name}
                        onChange={(e) => setFormData({ ...formData, name: e.target.value })}
                        className="w-full h-9 bg-input border border-line rounded-lg px-3 text-sm font-medium text-heading focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none"
                        placeholder="Contoh: PARACETAMOL 500 MG TAB"
                      />
                    </div>

                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                      <div>
                        <label className="block text-xs font-semibold text-heading mb-1">
                          Kode SKU <span className="text-danger">*</span>
                        </label>
                        <input
                          type="text"
                          value={formData.sku}
                          onChange={(e) => setFormData({ ...formData, sku: e.target.value })}
                          className="w-full h-9 bg-input border border-line rounded-lg px-3 text-xs font-mono font-semibold text-heading focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none"
                          placeholder="MED-1234"
                        />
                      </div>
                      <div>
                        <label className="block text-xs font-semibold text-heading mb-1">
                          Barcode / EAN
                        </label>
                        <div className="flex items-center gap-1.5">
                          <input
                            type="text"
                            value={formData.barcode}
                            onChange={(e) => setFormData({ ...formData, barcode: e.target.value })}
                            className="flex-1 min-w-0 h-9 bg-input border border-line rounded-lg px-3 text-xs font-mono text-heading focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none"
                            placeholder="Scan atau ketik barcode"
                          />
                          <button
                            type="button"
                            onClick={() => setShowCameraScanner(true)}
                            aria-label="Scan barcode dengan kamera"
                            title="Scan Barcode"
                            className="h-9 w-9 flex items-center justify-center rounded-lg border border-line bg-card hover:bg-muted text-dim hover:text-primary transition-colors cursor-pointer shrink-0"
                          >
                            <ScanBarcode size={15} />
                          </button>
                        </div>
                      </div>
                    </div>
                  </div>
                </div>

                <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
                  <div>
                    <label className="block text-xs font-semibold text-heading mb-1">Kategori</label>
                    <Select
                      value={formData.category_id}
                      onChange={(v) => setFormData({ ...formData, category_id: v })}
                      className="w-full"
                    >
                      <option value="">Pilih Kategori</option>
                      {uniqueCategories.map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.name}
                        </option>
                      ))}
                    </Select>
                  </div>

                  <div>
                    <label className="block text-xs font-semibold text-heading mb-1">Brand</label>
                    <Select
                      value={formData.brand_id}
                      onChange={(v) => setFormData({ ...formData, brand_id: v })}
                      className="w-full"
                    >
                      <option value="">Pilih Brand</option>
                      {uniqueBrands.map((b) => (
                        <option key={b.id} value={b.id}>
                          {b.name}
                        </option>
                      ))}
                    </Select>
                  </div>

                  <div>
                    <label className="block text-xs font-semibold text-heading mb-1">Tipe Item</label>
                    <Select
                      value={formData.item_type}
                      onChange={(v) => setFormData({ ...formData, item_type: v })}
                      className="w-full"
                    >
                      <option value="INV">INV (Barang Inventori)</option>
                      <option value="NON">NON (Jasa / Non-Inventori)</option>
                    </Select>
                  </div>
                </div>

                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div>
                    <label className="block text-xs font-semibold text-heading mb-1">
                      Kandungan Generik
                    </label>
                    <input
                      type="text"
                      value={formData.generic_name}
                      onChange={(e) => setFormData({ ...formData, generic_name: e.target.value })}
                      className="w-full h-9 bg-input border border-line rounded-lg px-3 text-sm text-heading focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none"
                      placeholder="Contoh: Analgesik & Antipiretik"
                    />
                  </div>

                  <div>
                    <label className="block text-xs font-semibold text-heading mb-1">
                      Lokasi Rak
                    </label>
                    <input
                      type="text"
                      value={formData.rack_location}
                      onChange={(e) => setFormData({ ...formData, rack_location: e.target.value })}
                      className="w-full h-9 bg-input border border-line rounded-lg px-3 text-sm font-mono text-heading focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none"
                      placeholder="Contoh: R01-A"
                    />
                  </div>
                </div>
              </div>
            )}

            {activeTab === 'pricing' && (
              <div className="space-y-4 animate-fade-in">
                <div className="p-3.5 bg-muted/40 border border-line rounded-xl flex flex-col sm:flex-row items-start sm:items-center justify-between gap-3">
                  <label className="text-xs font-semibold text-heading">
                    Harga Pokok Pembelian (HPP Dasar)
                  </label>

                  <div className="flex items-center gap-3 w-full sm:w-auto">
                    <div className="flex items-center h-9 bg-input border border-line rounded-lg px-3 focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20 min-w-[160px]">
                      <span className="text-xs text-dim mr-1.5">Rp</span>
                      <input
                        type="number"
                        value={formData.cost_price || ''}
                        onChange={(e) =>
                          setFormData({ ...formData, cost_price: Number(e.target.value) })
                        }
                        className="w-full bg-transparent border-none outline-none text-sm font-semibold text-heading tnum p-0"
                        placeholder="0"
                      />
                    </div>

                    {marginPreview && (
                      <div className="hidden sm:flex flex-col text-right tnum">
                        <span className="text-xs font-semibold text-success flex items-center gap-1 justify-end">
                          <Percent size={11} /> {marginPreview.marginPct}%
                        </span>
                        <span className="text-[11px] text-dim">
                          +Rp {marginPreview.profit.toLocaleString('id-ID')}
                        </span>
                      </div>
                    )}
                  </div>
                </div>

                <div className="space-y-2.5">
                  <div className="flex items-center justify-between">
                    <h3 className="font-bold text-sm text-heading">Satuan & Harga Jual</h3>
                    <Button type="button" variant="outline" size="sm" onClick={addConversionRow}>
                      <Plus size={14} /> Tambah Satuan
                    </Button>
                  </div>

                  <div className="border border-line rounded-xl overflow-hidden bg-card">
                    <div className="overflow-x-auto">
                      <table className="w-full text-left text-xs">
                        <thead className="bg-muted border-b border-line text-dim font-semibold">
                          <tr>
                            <th className="py-2.5 px-3.5">Satuan / Konversi</th>
                            <th className="py-2.5 px-3">Eceran</th>
                            <th className="py-2.5 px-3">Member</th>
                            <th className="py-2.5 px-3">VIP</th>
                            <th className="py-2.5 px-3">Barcode</th>
                            <th className="py-2.5 px-2 w-10 text-center"></th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-line">
                          {draftUnits.map((unit) => {
                            const prices = draftPrices[unit.tempId] || { regular: 0, member: 0, vip: 0 };
                            return (
                              <tr key={unit.tempId} className="hover:bg-muted/30 transition-colors">
                                <td className="p-2.5">
                                  <div className="space-y-1.5">
                                    <input
                                      type="text"
                                      value={unit.unit_name}
                                      onChange={(e) =>
                                        updateDraftUnit(unit.tempId, 'unit_name', e.target.value)
                                      }
                                      className="w-28 h-8 bg-input border border-line rounded-lg px-2.5 text-xs font-semibold text-heading outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                                      placeholder="PCS, BOX"
                                    />
                                    {unit.is_base ? (
                                      <div className="text-[11px] text-dim">Satuan Dasar (1:1)</div>
                                    ) : (
                                      <div className="flex items-center gap-1.5 text-[11px] text-dim">
                                        <span>=</span>
                                        <input
                                          type="number"
                                          value={unit.conversion}
                                          onChange={(e) =>
                                            updateDraftUnit(
                                              unit.tempId,
                                              'conversion',
                                              Number(e.target.value)
                                            )
                                          }
                                          className="w-14 h-7 bg-input border border-line rounded-lg px-1.5 text-xs font-semibold text-center text-heading tnum outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                                        />
                                        <span className="truncate max-w-[60px]">
                                          {draftUnits.find((u) => u.is_base)?.unit_name || 'Dasar'}
                                        </span>
                                      </div>
                                    )}
                                  </div>
                                </td>

                                <td className="p-2.5">
                                  <div className="flex items-center h-8 bg-input border border-line rounded-lg px-2 focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20">
                                    <span className="text-[11px] text-dim mr-1">Rp</span>
                                    <input
                                      type="number"
                                      disabled={!can('items.change_price')}
                                      value={prices.regular || ''}
                                      onChange={(e) =>
                                        updatePrice(unit.tempId, 'regular', Number(e.target.value))
                                      }
                                      className="w-full bg-transparent border-none outline-none text-xs font-semibold text-heading tnum p-0"
                                      placeholder="0"
                                    />
                                  </div>
                                </td>

                                <td className="p-2.5">
                                  <div className="flex items-center h-8 bg-input border border-line rounded-lg px-2 focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20">
                                    <span className="text-[11px] text-dim mr-1">Rp</span>
                                    <input
                                      type="number"
                                      disabled={!can('items.change_price')}
                                      value={prices.member || ''}
                                      onChange={(e) =>
                                        updatePrice(unit.tempId, 'member', Number(e.target.value))
                                      }
                                      className="w-full bg-transparent border-none outline-none text-xs font-semibold text-body tnum p-0"
                                      placeholder={String(prices.regular || 0)}
                                    />
                                  </div>
                                </td>

                                <td className="p-2.5">
                                  <div className="flex items-center h-8 bg-input border border-line rounded-lg px-2 focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20">
                                    <span className="text-[11px] text-dim mr-1">Rp</span>
                                    <input
                                      type="number"
                                      disabled={!can('items.change_price')}
                                      value={prices.vip || ''}
                                      onChange={(e) =>
                                        updatePrice(unit.tempId, 'vip', Number(e.target.value))
                                      }
                                      className="w-full bg-transparent border-none outline-none text-xs font-semibold text-body tnum p-0"
                                      placeholder={String(prices.regular || 0)}
                                    />
                                  </div>
                                </td>

                                <td className="p-2.5">
                                  <input
                                    type="text"
                                    value={unit.barcode || ''}
                                    data-unit-barcode
                                    onChange={(e) =>
                                      updateDraftUnit(unit.tempId, 'barcode', e.target.value)
                                    }
                                    onBlur={(e) => {
                                      const normalized = toRegistrationCode(e.target.value);
                                      if (normalized !== e.target.value) {
                                        updateDraftUnit(unit.tempId, 'barcode', normalized);
                                      }
                                    }}
                                    className="w-full h-8 bg-input border border-line rounded-lg px-2 text-xs font-mono text-heading outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                                    placeholder="Opsional"
                                  />
                                </td>

                                <td className="p-2.5 text-center">
                                  {!unit.is_base && (
                                    <button
                                      type="button"
                                      onClick={() => removeDraftUnit(unit.tempId)}
                                      className="text-dim hover:text-danger p-1.5 rounded-lg hover:bg-danger-soft transition-colors cursor-pointer"
                                      title="Hapus satuan"
                                      aria-label="Hapus satuan"
                                    >
                                      <Trash2 size={14} />
                                    </button>
                                  )}
                                </td>
                              </tr>
                            );
                          })}
                        </tbody>
                      </table>
                    </div>
                  </div>
                </div>
              </div>
            )}

            {activeTab === 'inventory' && (
              <div className="space-y-4 animate-fade-in">
                <div className="space-y-2.5">
                  <div className="flex items-center justify-between">
                    <h3 className="font-bold text-sm text-heading">Tier Harga Grosir</h3>
                    {can('items.change_price') && (
                      <Button type="button" variant="outline" size="sm" onClick={addTierRow}>
                        <Plus size={14} /> Tambah Tier
                      </Button>
                    )}
                  </div>

                  <div className="border border-line rounded-xl overflow-hidden bg-card">
                    <div className="overflow-x-auto">
                      <table className="w-full text-left text-xs">
                        <thead className="bg-muted border-b border-line text-dim font-semibold">
                          <tr>
                            <th className="py-2.5 px-3.5">Level</th>
                            <th className="py-2.5 px-3.5">Maksimal Qty</th>
                            <th className="py-2.5 px-3.5">Harga Satuan (Rp)</th>
                            <th className="py-2.5 px-3 w-10 text-center"></th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-line">
                          {draftTiers.map((tier, idx) => (
                            <tr key={tier.tempId}>
                              <td className="p-2.5 px-3.5 font-semibold text-heading">Tier {idx + 1}</td>
                              <td className="p-2.5">
                                <input
                                  type="number"
                                  disabled={!can('items.change_price')}
                                  value={tier.max_qty || ''}
                                  onChange={(e) =>
                                    updateDraftTier(tier.tempId, 'max_qty', Number(e.target.value))
                                  }
                                  className="w-full h-8 bg-input disabled:opacity-60 border border-line rounded-lg px-2.5 text-xs font-semibold text-heading tnum outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                                  placeholder="10"
                                />
                              </td>
                              <td className="p-2.5">
                                <input
                                  type="number"
                                  disabled={!can('items.change_price')}
                                  value={tier.price || ''}
                                  onChange={(e) =>
                                    updateDraftTier(tier.tempId, 'price', Number(e.target.value))
                                  }
                                  className="w-full h-8 bg-input disabled:opacity-60 border border-line rounded-lg px-2.5 text-xs font-semibold text-heading tnum outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                                  placeholder="8000"
                                />
                              </td>
                              <td className="p-2.5 text-center">
                                {can('items.change_price') && (
                                  <button
                                    type="button"
                                    onClick={() => removeDraftTier(tier.tempId)}
                                    className="text-dim hover:text-danger p-1.5 rounded-lg hover:bg-danger-soft transition-colors cursor-pointer"
                                    aria-label="Hapus tier"
                                  >
                                    <Trash2 size={14} />
                                  </button>
                                )}
                              </td>
                            </tr>
                          ))}
                          {draftTiers.length === 0 && (
                            <tr>
                              <td colSpan={4} className="py-6 text-center text-xs text-dim">
                                Belum ada tier harga grosir.
                              </td>
                            </tr>
                          )}
                        </tbody>
                      </table>
                    </div>
                  </div>
                </div>

                <div className="space-y-2.5 pt-1">
                  <h3 className="font-bold text-sm text-heading">Aturan Stok & Farmasi</h3>

                  <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
                    <div className="p-3.5 rounded-xl bg-muted/40 border border-line flex flex-col justify-between gap-2">
                      <label className="block font-semibold text-heading">Stok Minimum</label>
                      <div className="flex items-center gap-2">
                        <input
                          type="number"
                          value={formData.min_stock}
                          onChange={(e) =>
                            setFormData({ ...formData, min_stock: Number(e.target.value) })
                          }
                          className="w-24 h-8 bg-input border border-line rounded-lg px-2.5 text-xs font-semibold text-center text-heading tnum outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
                        />
                        <span className="text-dim font-medium">{baseUnit?.unit_name || 'Unit'}</span>
                      </div>
                    </div>

                    <label className="p-3.5 rounded-xl bg-muted/40 border border-line flex items-center gap-3 cursor-pointer hover:bg-muted/70 transition-colors">
                      <input
                        type="checkbox"
                        checked={formData.has_expiry === 1}
                        onChange={(e) =>
                          setFormData({ ...formData, has_expiry: e.target.checked ? 1 : 0 })
                        }
                        className="w-4 h-4 rounded text-primary focus:ring-primary"
                      />
                      <span className="font-semibold text-heading">Lacak Kadaluarsa</span>
                    </label>

                    <label className="p-3.5 rounded-xl bg-muted/40 border border-line flex items-center gap-3 cursor-pointer hover:bg-muted/70 transition-colors">
                      <input
                        type="checkbox"
                        checked={formData.requires_prescription === 1}
                        onChange={(e) =>
                          setFormData({
                            ...formData,
                            requires_prescription: e.target.checked ? 1 : 0,
                          })
                        }
                        className="w-4 h-4 rounded text-primary focus:ring-primary"
                      />
                      <span className="font-semibold text-heading">Wajib Resep Dokter</span>
                    </label>
                  </div>
                </div>
              </div>
            )}
          </div>
        </div>
      )}
      <BarcodeCameraModal
        isOpen={showCameraScanner}
        onClose={() => setShowCameraScanner(false)}
        onDetected={handleScannedBarcode}
        title="Scan Barcode Produk"
      />
    </Modal>
  );
}
