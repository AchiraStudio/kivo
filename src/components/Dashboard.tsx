import { useState, useEffect, useMemo } from 'react';
import { RefreshCw } from 'lucide-react';
import {
  getLowStockAlerts,
  LowStockAlert,
  getSalesSummary,
  SalesSummaryRow,
  getSales,
  Sale,
  getTopSellingItems,
  TopItemRow,
  getSalesByPaymentMethod,
  PaymentMethodRow,
  getStockValuation,
  getExpiringItems,
  ExpiringItemRow,
} from '../lib/api';
import { useAuthStore } from '../store/AuthStore';
import { greeting } from '../lib/greeting';
import SaleDetailModal from './pos/SaleDetailModal';
import Button from './ui/Button';

interface DashboardProps {
  setActiveMenu: (menu: string) => void;
}

type PeriodType = 'today' | '7days' | 'month';

const PAYMENT_LABELS: Record<string, string> = {
  cash: 'Tunai', transfer: 'Transfer', debit: 'Debit', credit: 'Kredit', qris: 'QRIS',
};

const formatDateLocal = (date: Date): string => {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
};

const rupiah = (value: number) => `Rp ${value.toLocaleString('id-ID')}`;
const compact = new Intl.NumberFormat('id-ID', { notation: 'compact', maximumFractionDigits: 1 });

/** The chart's top value: the next round number at or above the biggest day. */
const niceCeil = (value: number) => {
  if (value <= 0) return 100000;
  const unit = 10 ** Math.floor(Math.log10(value));
  return ([1, 2, 2.5, 4, 5, 8, 10].find((step) => step * unit >= value) ?? 10) * unit;
};

/** One figure in the strip across the top; the whole cell opens its page. */
function Metric({ label, value, note, loading, onClick }: {
  label: string; value: string; note: string; loading: boolean; onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="min-w-0 bg-card text-left px-4 py-3 cursor-pointer transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary"
    >
      <span className="block text-xs font-semibold text-dim truncate">{label}</span>
      <span className="block text-xl xl:text-2xl font-extrabold text-heading tracking-tight tnum truncate leading-tight mt-0.5" title={loading ? undefined : value}>
        {loading ? '...' : value}
      </span>
      <span className="block text-xs text-dim tnum truncate">{loading ? ' ' : note}</span>
    </button>
  );
}

function SectionHead({ title, extra, action, onClick }: { title: string; extra?: string; action?: string; onClick?: () => void }) {
  return (
    <div className="flex items-baseline gap-2 min-w-0 shrink-0">
      <h2 className="text-sm font-bold text-heading whitespace-nowrap">{title}</h2>
      {extra && <span className="text-xs text-dim tnum truncate">{extra}</span>}
      {action && (
        <button type="button" onClick={onClick} className="ml-auto shrink-0 text-xs font-semibold text-primary hover:underline cursor-pointer pointer-coarse:py-2">
          {action}
        </button>
      )}
    </div>
  );
}

const Empty = ({ children }: { children: string }) => <p className="py-3 text-[13px] text-dim">{children}</p>;

export default function Dashboard({ setActiveMenu }: DashboardProps) {
  const { user } = useAuthStore();
  const branchId = user?.branch_id || 'branch_001';

  const [period, setPeriod] = useState<PeriodType>('today');
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [summary, setSummary] = useState<SalesSummaryRow | null>(null);
  const [weeklySummary, setWeeklySummary] = useState<SalesSummaryRow[]>([]);
  const [sales, setSales] = useState<Sale[]>([]);
  const [topItems, setTopItems] = useState<TopItemRow[]>([]);
  const [paymentMethods, setPaymentMethods] = useState<PaymentMethodRow[]>([]);
  const [lowStockAlerts, setLowStockAlerts] = useState<LowStockAlert[]>([]);
  const [expiringAlerts, setExpiringAlerts] = useState<ExpiringItemRow[]>([]);
  const [totalStockValuation, setTotalStockValuation] = useState<number>(0);

  const [selectedSaleId, setSelectedSaleId] = useState<string | null>(null);
  const [pickedDay, setPickedDay] = useState<number | null>(null);
  const [hoveredDay, setHoveredDay] = useState<number | null>(null);

  const dateRange = useMemo(() => {
    const now = new Date();
    const todayStr = formatDateLocal(now);

    if (period === 'today') {
      return { from: todayStr, to: todayStr };
    }
    if (period === '7days') {
      const sevenDaysAgo = new Date();
      sevenDaysAgo.setDate(now.getDate() - 6);
      return { from: formatDateLocal(sevenDaysAgo), to: todayStr };
    }
    const firstOfMonth = new Date(now.getFullYear(), now.getMonth(), 1);
    return { from: formatDateLocal(firstOfMonth), to: todayStr };
  }, [period]);

  const fetchDashboardData = async (isManualRefresh = false) => {
    if (isManualRefresh) setRefreshing(true);
    else setLoading(true);
    setLoadError(null);

    try {
      const now = new Date();
      const sevenDaysAgo = new Date();
      sevenDaysAgo.setDate(now.getDate() - 6);
      const weekFromStr = formatDateLocal(sevenDaysAgo);
      const todayStr = formatDateLocal(now);

      const [
        summaryRes,
        weeklySummaryRes,
        salesRes,
        topItemsRes,
        paymentsRes,
        lowStockRes,
        expiringRes,
        valuationRes,
      ] = await Promise.all([
        getSalesSummary(branchId, dateRange.from, dateRange.to).catch(() => []),
        getSalesSummary(branchId, weekFromStr, todayStr).catch(() => []),
        getSales(branchId, undefined, undefined, 20).catch(() => []),
        getTopSellingItems(branchId, dateRange.from, dateRange.to, 5).catch(() => []),
        getSalesByPaymentMethod(branchId, dateRange.from, dateRange.to).catch(() => []),
        getLowStockAlerts(branchId).catch(() => []),
        getExpiringItems(branchId, 90).catch(() => []),
        getStockValuation(branchId).catch(() => []),
      ]);

      if (summaryRes.length > 0) {
        const aggregated: SalesSummaryRow = summaryRes.reduce(
          (acc, row) => ({
            period_label: period,
            transaction_count: acc.transaction_count + row.transaction_count,
            total_revenue: acc.total_revenue + row.total_revenue,
            total_discount: acc.total_discount + row.total_discount,
            total_cogs: acc.total_cogs + row.total_cogs,
            gross_profit: acc.gross_profit + row.gross_profit,
          }),
          {
            period_label: period,
            transaction_count: 0,
            total_revenue: 0,
            total_discount: 0,
            total_cogs: 0,
            gross_profit: 0,
          }
        );
        setSummary(aggregated);
      } else {
        setSummary(null);
      }

      setWeeklySummary(weeklySummaryRes);
      setSales(salesRes.slice(0, 20));
      setTopItems(topItemsRes);
      setPaymentMethods(paymentsRes);
      setLowStockAlerts(lowStockRes);
      setExpiringAlerts(expiringRes);
      setTotalStockValuation(valuationRes.reduce((s, r) => s + r.total_value, 0));
    } catch (e: any) {
      console.error('Failed to load dashboard data:', e);
      setLoadError(e?.message || 'Gagal memuat ringkasan.');
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  };

  useEffect(() => {
    fetchDashboardData();
  }, [period, branchId]);

  useEffect(() => {
    const handleSync = () => fetchDashboardData(true);
    window.addEventListener('kivo:sync', handleSync);
    return () => window.removeEventListener('kivo:sync', handleSync);
  }, [period, branchId]);

  const totalRevenue = summary?.total_revenue || 0;
  const transactionCount = summary?.transaction_count || 0;
  const grossProfit = summary?.gross_profit || 0;
  const totalCogs = summary?.total_cogs || 0;
  const avgBasket = transactionCount > 0 ? Math.round(totalRevenue / transactionCount) : 0;
  const margin = totalRevenue > 0 ? (grossProfit / totalRevenue) * 100 : 0;
  const totalPaymentsAmount = paymentMethods.reduce((s, p) => s + p.total_amount, 0);
  const periodNote = period === 'today' ? 'Hari ini' : period === '7days' ? '7 hari terakhir' : 'Bulan ini';
  const topRevenue = Math.max(1, ...topItems.map((t) => t.total_revenue));
  const today = formatDateLocal(new Date());

  // Stock that is running out and batches near their date, in one list.
  const attention = [
    ...lowStockAlerts.map((item) => ({
      name: item.item_name,
      detail: `${item.sku || 'Tanpa SKU'} · minimal ${item.min_stock}`,
      status: `Sisa ${item.current_qty} ${item.unit_name}`,
      tone: 'text-danger',
    })),
    ...[...expiringAlerts].sort((a, b) => a.days_left - b.days_left).map((item) => ({
      name: item.item_name,
      detail: `${item.batch_no || 'Tanpa batch'} · ${item.expiry_date}`,
      status: item.days_left > 0 ? `${item.days_left} hari lagi` : 'Kedaluwarsa',
      tone: item.days_left > 0 ? 'text-warning' : 'text-danger',
    })),
  ];

  // Time of day for today's sales, date and time for older ones.
  const when = (iso: string) => {
    const date = new Date(iso);
    const time = date.toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' });
    return formatDateLocal(date) === today ? time : `${date.toLocaleDateString('id-ID', { day: 'numeric', month: 'short' })}, ${time}`;
  };

  // Always seven columns, ending today: days without sales are real zeroes, not missing bars.
  const week = useMemo(
    () =>
      Array.from({ length: 7 }, (_, i) => {
        const date = new Date();
        date.setDate(date.getDate() - (6 - i));
        const row = weeklySummary.find((d) => d.period_label === formatDateLocal(date));
        return { date, revenue: row?.total_revenue ?? 0, count: row?.transaction_count ?? 0 };
      }),
    [weeklySummary],
  );
  const weekTotal = week.reduce((sum, d) => sum + d.revenue, 0);
  const scaleMax = niceCeil(Math.max(...week.map((d) => d.revenue)));
  const shownDay = hoveredDay ?? pickedDay ?? 6;

  return (
    <div className="flex-1 overflow-y-auto overflow-x-hidden custom-scrollbar min-h-0 min-w-0 flex flex-col gap-2.5 w-full">
      <div className="flex flex-wrap items-center justify-between gap-2 shrink-0">
        <div className="hidden md:flex items-baseline gap-2.5 min-w-0">
          <h1 className="text-lg font-extrabold text-heading tracking-tight truncate">
            {greeting()}, {user?.name?.split(' ')[0] || 'Kasir'}
          </h1>
          <p className="text-[13px] text-dim whitespace-nowrap">{new Date().toLocaleDateString('id-ID', { weekday: 'long', day: 'numeric', month: 'long' })}</p>
        </div>

        <div className="flex items-center justify-between md:justify-end gap-2 w-full md:w-auto shrink-0">
          <div className="bg-card p-1 rounded-full flex items-center gap-1 border border-line" role="tablist" aria-label="Periode">
            {(
              [
                { id: 'today', label: 'Hari Ini' },
                { id: '7days', label: '7 Hari' },
                { id: 'month', label: 'Bulan Ini' },
              ] as const
            ).map(tab => (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={period === tab.id}
                onClick={() => setPeriod(tab.id)}
                className={`px-3 h-7 rounded-full text-xs font-semibold transition-colors cursor-pointer ${
                  period === tab.id ? 'bg-heading text-background' : 'text-dim hover:text-heading hover:bg-muted'
                }`}
              >
                {tab.label}
              </button>
            ))}
          </div>

          <button
            type="button"
            onClick={() => fetchDashboardData(true)}
            disabled={refreshing}
            aria-label="Muat ulang data"
            className="w-9 h-9 flex items-center justify-center rounded-full border border-line bg-card hover:bg-muted text-dim hover:text-heading transition-colors disabled:opacity-50 cursor-pointer shrink-0"
            title="Muat ulang"
          >
            <RefreshCw size={15} className={refreshing ? 'animate-spin text-primary' : ''} />
          </button>
        </div>
      </div>

      {loadError && (
        <div className="shrink-0 px-3.5 py-2.5 rounded-xl bg-danger-soft border border-danger/25 text-danger text-xs font-medium flex items-center justify-between gap-3">
          <span>{loadError}</span>
          <Button variant="outline" size="sm" onClick={() => fetchDashboardData(true)}>
            Coba Lagi
          </Button>
        </div>
      )}

      {/* One panel divided by hairlines. From lg up it fills the window and long lists scroll inside it. */}
      <div className="shrink-0 lg:shrink lg:flex-1 lg:min-h-[500px] flex flex-col bg-card border border-line rounded-xl overflow-hidden">
        <div className="shrink-0 grid grid-cols-2 lg:grid-cols-4 gap-px bg-line border-b border-line">
          <Metric label="Pendapatan" value={rupiah(totalRevenue)} note={periodNote} loading={loading} onClick={() => setActiveMenu('reports')} />
          <Metric label="Transaksi" value={transactionCount.toLocaleString('id-ID')} note={`Rata-rata ${rupiah(avgBasket)}`} loading={loading} onClick={() => setActiveMenu('pos')} />
          <Metric label="Laba kotor" value={rupiah(grossProfit)} note={`Margin ${margin.toLocaleString('id-ID', { maximumFractionDigits: 1 })}% · modal ${compact.format(totalCogs)}`} loading={loading} onClick={() => setActiveMenu('reports')} />
          <Metric label="Nilai stok" value={rupiah(totalStockValuation)} note="Modal di rak saat ini" loading={loading} onClick={() => setActiveMenu('inventory')} />
        </div>

        <div className="lg:flex-1 lg:min-h-0 grid grid-cols-1 lg:grid-cols-12">
          <div className="lg:col-span-8 min-w-0 lg:min-h-0 flex flex-col border-b lg:border-b-0 lg:border-r border-line">
            <section className="shrink-0 px-4 py-3 border-b border-line">
              <SectionHead title="Penjualan 7 hari" extra={rupiah(weekTotal)} action="Laporan" onClick={() => setActiveMenu('reports')} />
              <div className="flex gap-2">
                <div className="relative w-10 shrink-0 h-[clamp(96px,18vh,220px)] mt-8 text-[11px] text-dim tnum text-right" aria-hidden="true">
                  {weekTotal > 0 && [1, 0.5, 0].map((f) => (
                    <span key={f} className="absolute right-0 translate-y-1/2" style={{ bottom: `${f * 100}%` }}>
                      {compact.format(scaleMax * f)}
                    </span>
                  ))}
                </div>
                <div className="flex-1 min-w-0">
                  <div className="relative h-[clamp(96px,18vh,220px)] mt-8">
                    {[1, 0.5, 0].map((f) => (
                      <span key={f} className="absolute inset-x-0 border-t border-line" style={{ bottom: `${f * 100}%` }} aria-hidden="true" />
                    ))}
                    {weekTotal === 0 && !loading && (
                      <p className="absolute inset-x-0 top-1/4 -translate-y-1/2 text-center text-[13px] text-dim">Belum ada penjualan 7 hari terakhir.</p>
                    )}
                    <div className="absolute inset-0 flex items-stretch">
                      {weekTotal > 0 && week.map((day, i) => {
                        const height = (day.revenue / scaleMax) * 100;
                        const shown = shownDay === i;
                        return (
                          <button
                            key={i}
                            type="button"
                            onClick={() => setPickedDay(i)}
                            onPointerEnter={() => setHoveredDay(i)}
                            onPointerLeave={() => setHoveredDay(null)}
                            onFocus={() => setHoveredDay(i)}
                            onBlur={() => setHoveredDay(null)}
                            aria-label={`${day.date.toLocaleDateString('id-ID', { weekday: 'long', day: 'numeric', month: 'long' })}: ${rupiah(day.revenue)}, ${day.count} transaksi`}
                            className="relative flex-1 min-w-0 flex items-end justify-center px-1 sm:px-2 cursor-pointer focus-visible:outline-2 focus-visible:outline-primary rounded-md"
                          >
                            <span
                              className={`w-full max-w-9 rounded-t-md transition-colors ${shown ? 'bg-primary' : 'bg-primary/35'}`}
                              style={{ height: `${height}%`, minHeight: day.revenue > 0 ? 4 : 0 }}
                            />
                            {shown && (
                              <span
                                className={`absolute z-20 whitespace-nowrap rounded-lg bg-heading text-background px-2.5 py-1 text-[11px] font-bold tnum pointer-events-none ${
                                  i === 0 ? 'left-0' : i === 6 ? 'right-0' : 'left-1/2 -translate-x-1/2'
                                }`}
                                style={{ bottom: `calc(${height}% + 6px)` }}
                              >
                                {rupiah(day.revenue)} · {day.count} trx
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                  <div className="flex mt-1.5" aria-hidden="true">
                    {week.map((day, i) => (
                      <span key={i} className={`flex-1 min-w-0 text-center text-[11px] truncate ${weekTotal > 0 && shownDay === i ? 'font-bold text-heading' : 'text-dim'}`}>
                        {day.date.toLocaleDateString('id-ID', { weekday: 'short' })} {day.date.getDate()}
                      </span>
                    ))}
                  </div>
                </div>
              </div>
            </section>

            <section className="lg:flex-1 lg:min-h-0 flex flex-col pt-3">
              <div className="px-4 pb-1.5 shrink-0">
                <SectionHead title="Transaksi terakhir" action="Buka Kasir" onClick={() => setActiveMenu('pos')} />
              </div>
              <div className="lg:flex-1 lg:min-h-0 lg:overflow-y-auto custom-scrollbar pb-1">
                {loading ? (
                  <div className="px-4"><Empty>Memuat transaksi...</Empty></div>
                ) : sales.length === 0 ? (
                  <div className="px-4"><Empty>Belum ada transaksi.</Empty></div>
                ) : (
                  sales.map((s, i) => (
                    <button
                      type="button"
                      key={s.id}
                      onClick={() => setSelectedSaleId(s.id)}
                      title="Detail struk"
                      className={`${i < 6 ? 'grid' : 'hidden lg:grid'} w-full grid-cols-[auto_1fr_auto] sm:grid-cols-[7.5rem_11rem_1fr_auto] items-center gap-x-3 px-4 py-1.5 text-left text-[13px] cursor-pointer transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary`}
                    >
                      <span className="text-dim tnum whitespace-nowrap">{when(s.created_at)}</span>
                      <span className="font-mono text-xs font-semibold text-heading truncate">{s.transaction_no}</span>
                      <span className="hidden sm:block text-body truncate">{(s as any).customer_name || (s.customer_id ? 'Pelanggan' : 'Umum')}</span>
                      <span className="text-right font-bold text-heading tnum whitespace-nowrap">{rupiah(s.grand_total)}</span>
                    </button>
                  ))
                )}
              </div>
            </section>
          </div>

          <div className="lg:col-span-4 min-w-0 lg:min-h-0 flex flex-col lg:overflow-y-auto custom-scrollbar divide-y divide-line">
            <section className="px-4 py-3 flex flex-col lg:flex-1 lg:min-h-[150px]">
              <SectionHead title="Perlu dicek" extra={attention.length ? `${attention.length} item` : undefined} action="Inventaris" onClick={() => setActiveMenu('inventory')} />
              <div className="max-h-64 lg:max-h-none lg:flex-1 lg:min-h-0 overflow-y-auto custom-scrollbar mt-1">
                {attention.length === 0 ? (
                  <Empty>{loading ? 'Memuat...' : 'Stok aman, tidak ada yang mendekati kedaluwarsa.'}</Empty>
                ) : (
                  attention.map((row, i) => (
                    <div key={i} className="py-1.5 flex items-center justify-between gap-3">
                      <div className="min-w-0">
                        <p className="text-[13px] font-semibold text-heading truncate">{row.name}</p>
                        <p className="text-[11px] text-dim truncate">{row.detail}</p>
                      </div>
                      <span className={`shrink-0 text-xs font-bold tnum ${row.tone}`}>{row.status}</span>
                    </div>
                  ))
                )}
              </div>
            </section>

            <section className="shrink-0 px-4 py-3">
              <SectionHead title="Terlaris" extra={periodNote} action="Laporan" onClick={() => setActiveMenu('reports')} />
              {topItems.length === 0 ? (
                <Empty>Belum ada produk terjual.</Empty>
              ) : (
                <ol className="mt-1.5">
                  {topItems.map((item, i) => (
                    // The tint behind each row is its share of the biggest earner.
                    <li key={item.sku || i} className="relative flex items-center justify-between gap-3 px-2 py-1 text-[13px]">
                      <span className="absolute inset-y-px left-0 rounded-md bg-primary-soft" style={{ width: `${(item.total_revenue / topRevenue) * 100}%` }} aria-hidden="true" />
                      <span className="relative flex-1 min-w-0 font-semibold text-heading truncate">{item.item_name}</span>
                      <span className="relative shrink-0 text-[11px] text-dim tnum">{item.qty_sold}x</span>
                      <span className="relative shrink-0 font-bold text-heading tnum">{rupiah(item.total_revenue)}</span>
                    </li>
                  ))}
                </ol>
              )}
            </section>

            <section className="shrink-0 px-4 py-3">
              <SectionHead title="Pembayaran" extra={periodNote} />
              {paymentMethods.length === 0 ? (
                <Empty>Belum ada pembayaran.</Empty>
              ) : (
                <dl className="mt-1.5 space-y-1 text-[13px]">
                  {paymentMethods.map(pm => (
                    <div key={pm.method} className="flex items-baseline gap-2">
                      <dt className="text-body truncate">{PAYMENT_LABELS[pm.method] ?? pm.method} <span className="text-[11px] text-dim tnum">{pm.transaction_count}x</span></dt>
                      <dd className="ml-auto font-bold text-heading tnum whitespace-nowrap">{rupiah(pm.total_amount)}</dd>
                      <dd className="w-9 shrink-0 text-right text-xs text-dim tnum">{totalPaymentsAmount > 0 ? Math.round((pm.total_amount / totalPaymentsAmount) * 100) : 0}%</dd>
                    </div>
                  ))}
                </dl>
              )}
            </section>
          </div>
        </div>
      </div>

      {selectedSaleId && (
        <SaleDetailModal saleId={selectedSaleId} onClose={() => setSelectedSaleId(null)} />
      )}
    </div>
  );
}
