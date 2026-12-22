import { useState, useEffect, useMemo, Fragment } from 'react';
import { Loader2, Search } from 'lucide-react';
import { getSupplierPriceComparison, SupplierPriceRow } from '../../lib/api';
import { downloadCsv } from '../../lib/exportCsv';
import ReportHeader from '../../components/reports/ReportHeader';
import { getDaysAgoDateString, getTodayDateString } from './reportUtils';
import Button from '../../components/ui/Button';
import Select from '../../components/ui/Select';

interface Props {
  onBack: () => void;
}

const rupiah = (n: number) => `Rp ${Math.round(n).toLocaleString('id-ID')}`;
const shortDate = (iso: string) =>
  new Date(`${iso}T00:00:00`).toLocaleDateString('id-ID', { day: 'numeric', month: 'short', year: '2-digit' });

/** Percent above the cheapest supplier's average; 0 for the cheapest one. */
const above = (row: SupplierPriceRow, cheapest: SupplierPriceRow) =>
  Math.round((row.avg_price / cheapest.avg_price - 1) * 1000) / 10;

export default function LaporanBandingPemasok({ onBack }: Props) {
  const [dateFrom, setDateFrom] = useState(getDaysAgoDateString(90));
  const [dateTo, setDateTo] = useState(getTodayDateString());
  const [data, setData] = useState<SupplierPriceRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [supplierId, setSupplierId] = useState('');
  const [scope, setScope] = useState('all');

  const fetchData = async () => {
    setLoading(true);
    setError(null);
    try {
      setData(await getSupplierPriceComparison('branch_001', dateFrom, dateTo));
    } catch (e) {
      console.error(e);
      setError('Gagal memuat perbandingan harga pemasok.');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    fetchData();
  }, []);

  const suppliers = useMemo(
    () => [...new Map(data.map((r) => [r.supplier_id, r.supplier_name]))].sort((a, b) => a[1].localeCompare(b[1])),
    [data],
  );

  // One group per item, cheapest supplier first (the backend's order). Items that can
  // actually be compared (two suppliers or more) come before the rest.
  const groups = useMemo(() => {
    const byItem = new Map<string, SupplierPriceRow[]>();
    data.forEach((r) => byItem.set(r.item_id, [...(byItem.get(r.item_id) ?? []), r]));
    const q = search.trim().toLowerCase();
    return [...byItem.values()]
      .filter((g) => !q || g[0].item_name.toLowerCase().includes(q) || g[0].sku.toLowerCase().includes(q))
      .filter((g) => !supplierId || g.some((r) => r.supplier_id === supplierId))
      .filter((g) => scope === 'all' || g.length > 1)
      .sort((a, b) => Number(b.length > 1) - Number(a.length > 1));
  }, [data, search, supplierId, scope]);

  const comparable = groups.filter((g) => g.length > 1).length;

  const handleExportCsv = () => {
    downloadCsv(
      `Banding_Harga_Pemasok_${dateFrom}_${dateTo}.csv`,
      ['Nama Item', 'SKU', 'Satuan', 'Pemasok', 'Jumlah Faktur', 'Qty', 'Harga Rata-rata', 'Harga Terakhir', 'Tanggal Terakhir', 'Terendah', 'Tertinggi', 'Selisih dari Termurah (%)', 'Total Pembelian'],
      groups.flatMap((g) =>
        g.map((r) => [
          r.item_name, r.sku, r.unit_name || '-', r.supplier_name, r.purchase_count, r.qty,
          Math.round(r.avg_price), Math.round(r.last_price), r.last_date,
          Math.round(r.min_price), Math.round(r.max_price), above(r, g[0]), Math.round(r.total_value),
        ]),
      ),
    );
  };

  return (
    <div className="flex flex-col gap-4 animate-fade-in h-full">
      <ReportHeader
        title="Banding Harga Pemasok"
        subtitle="Harga per satuan dasar, dari barang yang sudah diterima"
        onBack={onBack}
        dateFrom={dateFrom}
        dateTo={dateTo}
        onDateFromChange={setDateFrom}
        onDateToChange={setDateTo}
        onFetch={fetchData}
        onExportCsv={groups.length > 0 ? handleExportCsv : undefined}
      />

      <div className="flex flex-wrap items-center gap-2 shrink-0">
        <div className="relative">
          <Search size={14} strokeWidth={1.75} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-dim" />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Cari item atau SKU..."
            aria-label="Cari item atau SKU"
            className="h-8 pl-8 pr-3 bg-input border border-line rounded-lg text-xs text-heading w-52 focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
          />
        </div>
        <Select size="sm" value={supplierId} onChange={setSupplierId} ariaLabel="Filter pemasok" className="w-48">
          <option value="">Semua Pemasok</option>
          {suppliers.map(([id, name]) => (
            <option key={id} value={id}>
              {name}
            </option>
          ))}
        </Select>
        <Select size="sm" value={scope} onChange={setScope} ariaLabel="Item yang ditampilkan" className="w-52">
          <option value="all">Semua item dibeli</option>
          <option value="compare">Hanya 2 pemasok atau lebih</option>
        </Select>
        {!loading && !error && groups.length > 0 && (
          <span className="text-xs text-dim tnum ml-auto">
            {groups.length} item, {comparable} bisa dibandingkan
          </span>
        )}
      </div>

      <div className="bg-card rounded-xl border border-line flex-1 min-h-0 overflow-hidden flex flex-col">
        <div className="overflow-auto flex-1 custom-scrollbar">
          <table className="w-full text-left border-collapse min-w-[720px]">
            <thead className="bg-muted border-b border-line text-xs text-dim font-semibold sticky top-0 z-10">
              <tr>
                <th className="py-3 px-4">Pemasok</th>
                <th className="py-3 px-4 text-right">Harga Rata-rata</th>
                <th className="py-3 px-4 text-right">Harga Terakhir</th>
                <th className="py-3 px-4 text-right">Terendah / Tertinggi</th>
                <th className="py-3 px-4 text-right">Qty</th>
                <th className="py-3 px-4 text-right">Total Pembelian</th>
              </tr>
            </thead>
            <tbody className="text-sm">
              {loading ? (
                <tr>
                  <td colSpan={6} className="py-16 text-center text-dim">
                    <Loader2 className="animate-spin text-primary mx-auto mb-2" size={24} />
                    <span className="text-xs">Memuat data...</span>
                  </td>
                </tr>
              ) : error ? (
                <tr>
                  <td colSpan={6} className="py-16 text-center">
                    <p className="text-sm text-danger font-medium">{error}</p>
                    <Button type="button" variant="outline" size="sm" onClick={fetchData} className="mt-3">
                      Coba Lagi
                    </Button>
                  </td>
                </tr>
              ) : groups.length === 0 ? (
                <tr>
                  <td colSpan={6} className="py-16 px-4 text-center text-dim text-sm">
                    {data.length === 0
                      ? 'Belum ada penerimaan barang pada periode ini. Catat pembelian lewat Terima Barang.'
                      : 'Tidak ada item yang cocok dengan filter.'}
                  </td>
                </tr>
              ) : (
                groups.map((g) => (
                  <Fragment key={g[0].item_id}>
                    <tr className="border-t border-line bg-muted/40">
                      <th colSpan={6} scope="colgroup" className="py-2 px-4 text-left">
                        <span className="font-bold text-heading">{g[0].item_name}</span>
                        <span className="ml-2 text-xs font-normal text-dim">
                          {g[0].sku} · per {g[0].unit_name || 'satuan'}
                        </span>
                      </th>
                    </tr>
                    {g.map((r, i) => (
                      <tr key={r.supplier_id} className="hover:bg-muted/30 transition-colors">
                        <td className="py-2.5 px-4 pl-7">
                          <span className={supplierId === r.supplier_id ? 'font-bold text-primary' : 'text-heading'}>
                            {r.supplier_name}
                          </span>
                          {g.length > 1 && (i === 0 || above(r, g[0]) === 0) && (
                            <span className="ml-2 rounded-full bg-success-soft text-success text-xs font-semibold px-2 py-0.5">
                              Termurah
                            </span>
                          )}
                          {above(r, g[0]) > 0 && (
                            <span className="ml-2 text-xs font-semibold text-danger tnum">
                              +{above(r, g[0]).toLocaleString('id-ID')}%
                            </span>
                          )}
                        </td>
                        <td className="py-2.5 px-4 text-right tnum font-bold text-heading">{rupiah(r.avg_price)}</td>
                        <td className="py-2.5 px-4 text-right tnum text-heading">
                          {rupiah(r.last_price)}
                          <span className="block text-xs text-dim">{shortDate(r.last_date)}</span>
                        </td>
                        <td className="py-2.5 px-4 text-right tnum text-xs text-dim">
                          {rupiah(r.min_price)} / {rupiah(r.max_price)}
                        </td>
                        <td className="py-2.5 px-4 text-right tnum text-body">{r.qty.toLocaleString('id-ID')}</td>
                        <td className="py-2.5 px-4 text-right tnum text-body">
                          {rupiah(r.total_value)}
                          <span className="block text-xs text-dim">{r.purchase_count} faktur</span>
                        </td>
                      </tr>
                    ))}
                  </Fragment>
                ))
              )}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
