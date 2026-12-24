// src/components/pos/SaleDetailModal.tsx
import { useState, useEffect } from 'react';
import { getSaleDetail, correctSaleHpp, SaleDetail } from '../../lib/api';
import { Loader2, Receipt, Pencil, Check, X } from 'lucide-react';
import Modal from '../ui/Modal';
import Button from '../ui/Button';
import { usePermissions } from '../../lib/permissions';
import { toast } from '../ui/Toast';

interface SaleDetailModalProps {
  saleId: string;
  initialDetail?: SaleDetail;
  onClose: () => void;
}

const PAYMENT_LABELS: Record<string, string> = {
  cash: 'Tunai',
  transfer: 'Transfer',
  debit: 'Debit',
  credit: 'Kredit',
  qris: 'QRIS',
};

const formatRp = (n: number) => `Rp ${Math.round(n).toLocaleString('id-ID')}`;

export default function SaleDetailModal({ saleId, initialDetail, onClose }: SaleDetailModalProps) {
  const { can } = usePermissions();
  const canSeeHpp = can('reports.view') || can('accounting.manage') || can('sales.delete');
  const canEditHpp = can('accounting.manage') || can('sales.delete');

  const [detail, setDetail] = useState<SaleDetail | null>(initialDetail ?? null);
  const [loading, setLoading] = useState(!initialDetail);
  const [error, setError] = useState<string | null>(null);

  const [editingHpp, setEditingHpp] = useState(false);
  const [hppDraft, setHppDraft] = useState<Record<string, string>>({});
  const [savingHpp, setSavingHpp] = useState(false);

  const loadDetail = (silent = false) => {
    if (!silent) setLoading(true);
    setError(null);
    getSaleDetail(saleId)
      .then(d => setDetail(d))
      .catch(err => {
        console.error(err);
        if (!silent) setError('Gagal memuat detail transaksi.');
      })
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    setEditingHpp(false);
    if (initialDetail && initialDetail.sale.id === saleId) {
      setDetail(initialDetail);
      setLoading(false);
      return;
    }
    loadDetail();
  }, [saleId, initialDetail]);

  const startEditHpp = () => {
    if (!detail) return;
    const initial: Record<string, string> = {};
    for (const line of detail.lines) {
      initial[line.id] = String(line.hpp_value ?? 0);
    }
    setHppDraft(initial);
    setEditingHpp(true);
  };

  const handleSaveHpp = async () => {
    if (!detail) return;
    const updates: { sale_line_id: string; hpp_value: number }[] = [];
    for (const line of detail.lines) {
      const raw = (hppDraft[line.id] ?? '').trim().replace(',', '.');
      const parsed = Number(raw);
      if (!Number.isFinite(parsed) || parsed < 0) {
        toast.error(`Nilai HPP untuk ${line.item_name || line.item_id} tidak valid.`);
        return;
      }
      if (Math.abs(parsed - (line.hpp_value ?? 0)) > 1e-6) {
        updates.push({ sale_line_id: line.id, hpp_value: parsed });
      }
    }
    if (updates.length === 0) {
      setEditingHpp(false);
      return;
    }

    setSavingHpp(true);
    try {
      await correctSaleHpp(detail.sale.id, updates);
      toast.success('HPP transaksi berhasil dikoreksi.');
      setEditingHpp(false);
      window.dispatchEvent(new Event('kivo:sync'));
      loadDetail();
    } catch (e: any) {
      toast.error('Gagal menyimpan koreksi HPP: ' + (e?.message || String(e)));
    } finally {
      setSavingHpp(false);
    }
  };

  const totalCogs = detail
    ? detail.lines.reduce((sum, line) => {
        const unitHpp = editingHpp
          ? Math.max(0, Number((hppDraft[line.id] ?? '0').replace(',', '.')) || 0)
          : (line.hpp_value ?? 0);
        return sum + line.qty * unitHpp;
      }, 0)
    : 0;
  const grossProfit = detail ? detail.sale.grand_total - totalCogs : 0;

  return (
    <Modal
      isOpen={true}
      onClose={onClose}
      size={canSeeHpp ? '3xl' : '2xl'}
      icon={Receipt}
      title="Detail Transaksi"
      subtitle={detail?.sale?.transaction_no}
      footer={
        <div className="flex items-center justify-between w-full gap-2">
          <div>
            {detail && canEditHpp && !editingHpp && (
              <Button variant="outline" size="sm" onClick={startEditHpp}>
                <Pencil size={13} aria-hidden="true" />
                <span>Koreksi HPP</span>
              </Button>
            )}
          </div>
          <div className="flex items-center gap-2">
            {editingHpp ? (
              <>
                <Button variant="outline" size="sm" onClick={() => setEditingHpp(false)} disabled={savingHpp}>
                  <X size={13} aria-hidden="true" />
                  <span>Batal</span>
                </Button>
                <Button variant="primary" size="sm" onClick={handleSaveHpp} disabled={savingHpp}>
                  {savingHpp ? <Loader2 size={13} className="animate-spin" /> : <Check size={13} aria-hidden="true" />}
                  <span>Simpan HPP</span>
                </Button>
              </>
            ) : (
              <Button variant="outline" size="sm" onClick={onClose}>
                Tutup
              </Button>
            )}
          </div>
        </div>
      }
    >
      {loading ? (
        <div className="flex flex-col items-center justify-center gap-2 py-10">
          <Loader2 size={24} className="animate-spin text-primary" />
          <span className="text-xs text-dim">Memuat detail...</span>
        </div>
      ) : error || !detail ? (
        <div className="text-center py-10 text-sm text-dim">
          {error || 'Detail transaksi tidak tersedia.'}
        </div>
      ) : (
        <div className="space-y-5">
          <div className="bg-card rounded-xl border border-line overflow-x-auto">
            <table className="w-full text-sm">
              <thead className="bg-muted text-dim font-semibold text-xs border-b border-line">
                <tr>
                  <th className="py-2.5 px-3.5 text-left">Item</th>
                  <th className="py-2.5 px-3 text-center">Qty</th>
                  <th className="py-2.5 px-3.5 text-right">Harga</th>
                  {canSeeHpp && <th className="py-2.5 px-3.5 text-right">HPP / Satuan</th>}
                  <th className="py-2.5 px-3.5 text-right">Diskon</th>
                  <th className="py-2.5 px-3.5 text-right">Subtotal</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line">
                {detail.lines.map(line => (
                  <tr key={line.id} className="hover:bg-muted/40 transition-colors">
                    <td className="py-2.5 px-3.5 font-medium text-heading">
                      {line.item_name || line.item_id}
                      <span className="text-dim text-xs ml-1">({line.unit_name || line.unit_id})</span>
                    </td>
                    <td className="py-2.5 px-3 text-center text-heading tnum">{line.qty}</td>
                    <td className="py-2.5 px-3.5 text-right text-heading tnum">
                      {formatRp(line.price)}
                    </td>
                    {canSeeHpp && (
                      <td className="py-2 px-3.5 text-right tnum">
                        {editingHpp ? (
                          <input
                            type="number"
                            min={0}
                            step="any"
                            value={hppDraft[line.id] ?? ''}
                            onChange={e => setHppDraft(prev => ({ ...prev, [line.id]: e.target.value }))}
                            className="w-28 text-right px-2 py-1 text-xs rounded-lg border border-line bg-surface text-heading focus:outline-none focus:ring-2 focus:ring-primary tnum"
                            aria-label={`HPP ${line.item_name || line.item_id}`}
                          />
                        ) : (
                          <span className="text-dim">{formatRp(line.hpp_value ?? 0)}</span>
                        )}
                      </td>
                    )}
                    <td className="py-2.5 px-3.5 text-right text-warning tnum">
                      {line.discount_amount > 0 ? `-${formatRp(line.discount_amount)}` : '-'}
                    </td>
                    <td className="py-2.5 px-3.5 text-right font-semibold text-heading tnum">
                      {formatRp(line.subtotal)}
                    </td>
                  </tr>
                ))}
              </tbody>
              <tfoot className="bg-muted/60 font-bold border-t border-line text-heading">
                <tr>
                  <td colSpan={canSeeHpp ? 5 : 4} className="py-2.5 px-3.5 text-right text-xs text-dim font-semibold">
                    Total Penjualan
                  </td>
                  <td className="py-2.5 px-3.5 text-right text-heading tnum">
                    {formatRp(detail.sale.grand_total)}
                  </td>
                </tr>
                {canSeeHpp && (
                  <>
                    <tr className="border-t border-line/60 font-normal">
                      <td colSpan={5} className="py-1.5 px-3.5 text-right text-xs text-dim">
                        Total HPP
                      </td>
                      <td className="py-1.5 px-3.5 text-right text-xs text-dim tnum">
                        {formatRp(totalCogs)}
                      </td>
                    </tr>
                    <tr className="border-t border-line/60">
                      <td colSpan={5} className="py-2 px-3.5 text-right text-xs text-dim font-semibold">
                        Laba Kotor
                      </td>
                      <td className={`py-2 px-3.5 text-right text-sm font-bold tnum ${grossProfit >= 0 ? 'text-success' : 'text-danger'}`}>
                        {formatRp(grossProfit)}
                      </td>
                    </tr>
                  </>
                )}
              </tfoot>
            </table>
          </div>

          {detail.payments.length > 0 && (
            <div>
              <h4 className="text-xs font-semibold text-dim mb-2">Pembayaran</h4>
              <div className="flex flex-wrap gap-2">
                {detail.payments.map(p => (
                  <div
                    key={p.id}
                    className="bg-muted border border-line px-3 py-2 rounded-lg flex items-center gap-2.5"
                  >
                    <span className="text-xs font-semibold text-body">
                      {PAYMENT_LABELS[p.method?.toLowerCase()] || p.method}
                    </span>
                    <span className="text-sm font-bold text-heading tnum">
                      {formatRp(p.amount)}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}
