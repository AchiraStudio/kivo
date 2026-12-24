import { useState, useEffect, useRef, useMemo, useCallback } from 'react';
import { getSalesHistory, getSales, SaleDetail, invoke } from '../../lib/api';
import { Loader2, Printer, RotateCcw, Trash2, FileText, Search, Pencil, ChevronDown, ChevronUp, ShoppingBag } from 'lucide-react';
import ReceiptModal from './ReceiptModal';
import SaleReturnModal from './SaleReturnModal';
import SaleDetailModal from '../../components/pos/SaleDetailModal';
import ConfirmModal from '../../components/common/ConfirmModal';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { usePermissions } from '../../lib/permissions';
import { toast } from '../../components/ui/Toast';

interface Props {
  isOpen: boolean;
  onClose: () => void;
}

type RangeDays = 1 | 3 | 7;

const RANGE_OPTIONS: { days: RangeDays; label: string }[] = [
  { days: 1, label: '24 Jam' },
  { days: 3, label: '3 Hari' },
  { days: 7, label: '7 Hari' },
];

const STATUS_META: Record<string, { label: string; className: string }> = {
  completed: { label: 'Selesai', className: 'bg-success-soft text-success' },
  returned: { label: 'Retur', className: 'bg-warning-soft text-warning' },
};

const PAYMENT_LABELS: Record<string, string> = {
  cash: 'Tunai',
  transfer: 'Transfer',
  debit: 'Debit',
  credit: 'Kredit',
  qris: 'QRIS',
};

const formatRp = (n: number) => `Rp ${Math.round(n).toLocaleString('id-ID')}`;

/** Local SQLite datetime string (`YYYY-MM-DD HH:MM:SS`) for `days` ago. */
function sinceLocalTimestamp(days: number): string {
  const d = new Date(Date.now() - days * 24 * 60 * 60 * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function formatTime(createdAt: string, showDate: boolean): string {
  const dt = new Date(createdAt.replace(' ', 'T'));
  if (isNaN(dt.getTime())) return createdAt;
  const time = dt.toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' });
  if (!showDate) return time;
  const date = dt.toLocaleDateString('id-ID', { day: '2-digit', month: 'short' });
  return `${date} · ${time}`;
}

function formatFullDateTime(createdAt: string): string {
  const dt = new Date(createdAt.replace(' ', 'T'));
  if (isNaN(dt.getTime())) return createdAt;
  return dt.toLocaleString('id-ID', {
    day: '2-digit',
    month: 'short',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function formatItemPreview(detail: SaleDetail): string {
  if (!detail.lines.length) return 'Tanpa item';
  const shown = detail.lines.slice(0, 2).map(l => `${l.item_name || l.item_id} ×${l.qty}`);
  const rest = detail.lines.length - shown.length;
  return rest > 0 ? `${shown.join(', ')} (+${rest} lainnya)` : shown.join(', ');
}

export default function SalesHistoryModal({ isOpen, onClose }: Props) {
  const { can } = usePermissions();
  const canSeeHpp = can('reports.view') || can('accounting.manage') || can('sales.delete');
  const canEditHpp = can('accounting.manage') || can('sales.delete');

  const [rangeDays, setRangeDays] = useState<RangeDays>(1);
  const [search, setSearch] = useState('');
  const [history, setHistory] = useState<SaleDetail[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [selectedIdx, setSelectedIdx] = useState(0);
  const [expandedMobileId, setExpandedMobileId] = useState<string | null>(null);
  const [receiptSaleId, setReceiptSaleId] = useState<string | null>(null);
  const [returnSaleId, setReturnSaleId] = useState<string | null>(null);
  const [detailSale, setDetailSale] = useState<SaleDetail | null>(null);
  const [deleteConfirmId, setDeleteConfirmId] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);
  const rowRefs = useRef<(HTMLButtonElement | null)[]>([]);

  const fetchSales = useCallback(async (days: RangeDays) => {
    setLoading(true);
    setError(null);
    const since = sinceLocalTimestamp(days);
    try {
      const data = await getSalesHistory('branch_001', since);
      setHistory(data);
    } catch {
      // Fallback for older LAN host PCs that do not expose get_sales_history yet.
      try {
        const rows = await getSales('branch_001', undefined, since);
        setHistory(rows.map(sale => ({ sale, lines: [], payments: [], cashier_name: undefined })));
      } catch (e) {
        console.error(e);
        setError('Gagal memuat riwayat transaksi.');
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (isOpen) {
      setSearch('');
      setSelectedIdx(0);
      setExpandedMobileId(null);
      fetchSales(rangeDays);
    }
  }, [isOpen, rangeDays, fetchSales]);

  useEffect(() => {
    if (!isOpen) return;
    const handleSync = () => fetchSales(rangeDays);
    window.addEventListener('kivo:sync', handleSync);
    return () => window.removeEventListener('kivo:sync', handleSync);
  }, [isOpen, rangeDays, fetchSales]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return history;
    return history.filter(d => {
      if (d.sale.transaction_no.toLowerCase().includes(q)) return true;
      if (d.cashier_name?.toLowerCase().includes(q)) return true;
      return d.lines.some(l => (l.item_name || '').toLowerCase().includes(q));
    });
  }, [history, search]);

  useEffect(() => {
    setSelectedIdx(prev => (filtered.length === 0 ? 0 : Math.min(prev, filtered.length - 1)));
  }, [filtered.length]);

  const activeDetail = filtered[selectedIdx] ?? null;

  const handleDelete = async (saleId: string) => {
    setDeleting(true);
    try {
      await invoke('delete_sale', { id: saleId });
      setDeleteConfirmId(null);
      setDetailSale(null);
      await fetchSales(rangeDays);
    } catch (e: any) {
      toast.error('Gagal menghapus transaksi: ' + (e?.message || String(e)));
    } finally {
      setDeleting(false);
    }
  };

  useEffect(() => {
    if (!isOpen) return;
    const handler = (e: KeyboardEvent) => {
      if (deleteConfirmId || receiptSaleId || returnSaleId || detailSale) return;
      const inInput = (e.target as HTMLElement | null)?.tagName === 'INPUT';
      switch (e.key) {
        case 'ArrowDown':
          e.preventDefault();
          setSelectedIdx(prev => {
            const next = Math.min(prev + 1, Math.max(0, filtered.length - 1));
            rowRefs.current[next]?.scrollIntoView({ block: 'nearest' });
            return next;
          });
          break;
        case 'ArrowUp':
          e.preventDefault();
          setSelectedIdx(prev => {
            const p = Math.max(prev - 1, 0);
            rowRefs.current[p]?.scrollIntoView({ block: 'nearest' });
            return p;
          });
          break;
        case 'Enter':
          if (inInput) return;
          e.preventDefault();
          if (filtered[selectedIdx]) setDetailSale(filtered[selectedIdx]);
          break;
        case 'Escape':
          onClose();
          break;
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [isOpen, filtered, selectedIdx, deleteConfirmId, receiptSaleId, returnSaleId, detailSale, onClose]);

  if (!isOpen) return null;

  const totalRangeLabel = RANGE_OPTIONS.find(r => r.days === rangeDays)?.label ?? '24 Jam';

  const renderDetailContent = (detail: SaleDetail, compact = false) => {
    const status = STATUS_META[detail.sale.status] || {
      label: detail.sale.status,
      className: 'bg-danger-soft text-danger',
    };
    const totalCogs = detail.sale.total_cogs ?? detail.lines.reduce((sum, l) => sum + l.qty * (l.hpp_value || 0), 0);
    const grossProfit = detail.sale.grand_total - totalCogs;

    return (
      <div className={compact ? 'space-y-3 pt-2.5 border-t border-line' : 'flex flex-col h-full'}>
        {!compact && (
          <div className="px-4 py-3 border-b border-line flex flex-wrap items-start justify-between gap-2 bg-surface/50">
            <div className="min-w-0">
              <div className="flex items-center gap-2 flex-wrap">
                <span className="font-mono text-sm font-bold text-heading">{detail.sale.transaction_no}</span>
                <span className={`px-2 py-0.5 rounded-md text-[11px] font-semibold ${status.className}`}>
                  {status.label}
                </span>
              </div>
              <p className="text-xs text-dim mt-0.5">
                {formatFullDateTime(detail.sale.created_at)}
                {detail.cashier_name ? ` · Kasir: ${detail.cashier_name}` : ''}
              </p>
            </div>
            <div className="flex items-center gap-1.5 flex-wrap">
              <Button variant="outline" size="sm" onClick={() => setReceiptSaleId(detail.sale.id)}>
                <Printer size={13} aria-hidden="true" />
                <span>Cetak</span>
              </Button>
              {canEditHpp && (
                <Button variant="outline" size="sm" onClick={() => setDetailSale(detail)}>
                  <Pencil size={13} aria-hidden="true" />
                  <span>HPP</span>
                </Button>
              )}
              {can('sales.return') && (
                <Button variant="outline" size="sm" onClick={() => setReturnSaleId(detail.sale.id)}>
                  <RotateCcw size={13} aria-hidden="true" />
                  <span>Retur</span>
                </Button>
              )}
              {can('sales.delete') && (
                <button
                  type="button"
                  onClick={() => setDeleteConfirmId(detail.sale.id)}
                  title="Hapus Transaksi"
                  aria-label="Hapus transaksi"
                  className="p-2 rounded-lg border border-line hover:bg-danger-soft hover:border-danger/30 text-danger transition-colors cursor-pointer"
                >
                  <Trash2 size={14} />
                </button>
              )}
            </div>
          </div>
        )}

        <div className={compact ? 'space-y-1.5' : 'flex-1 overflow-y-auto custom-scrollbar divide-y divide-line'}>
          {detail.lines.length === 0 ? (
            <div className="py-6 text-center text-xs text-dim">
              Rincian item belum dimuat.{' '}
              <button
                type="button"
                onClick={() => setDetailSale(detail)}
                className="text-primary font-semibold hover:underline cursor-pointer"
              >
                Buka detail
              </button>
            </div>
          ) : (
            detail.lines.map(line => (
              <div
                key={line.id}
                className={compact
                  ? 'flex items-start justify-between gap-2 text-xs py-1'
                  : 'px-4 py-2.5 flex items-start justify-between gap-3 text-sm hover:bg-muted/30 transition-colors'}
              >
                <div className="min-w-0">
                  <p className="font-medium text-heading break-words">{line.item_name || line.item_id}</p>
                  <p className="text-xs text-dim tnum">
                    {line.qty} {line.unit_name || 'Pcs'} × {formatRp(line.price)}
                    {line.discount_amount > 0 && (
                      <span className="text-warning ml-1.5">(-{formatRp(line.discount_amount)})</span>
                    )}
                    {canSeeHpp && (
                      <span className="ml-1.5 opacity-80">· HPP {formatRp(line.hpp_value || 0)}</span>
                    )}
                  </p>
                </div>
                <span className="font-semibold text-heading tnum shrink-0">{formatRp(line.subtotal)}</span>
              </div>
            ))
          )}
        </div>

        <div className={compact ? 'pt-2 border-t border-line space-y-2' : 'px-4 py-3 border-t border-line bg-muted/40 space-y-2'}>
          <div className="space-y-1 text-xs">
            {detail.sale.discount_amount > 0 && (
              <div className="flex justify-between text-warning">
                <span>Diskon Total</span>
                <span className="tnum">-{formatRp(detail.sale.discount_amount)}</span>
              </div>
            )}
            {detail.sale.tax_amount > 0 && (
              <div className="flex justify-between text-dim">
                <span>Pajak</span>
                <span className="tnum">{formatRp(detail.sale.tax_amount)}</span>
              </div>
            )}
            <div className="flex justify-between text-sm font-bold text-heading">
              <span>Total</span>
              <span className="tnum">{formatRp(detail.sale.grand_total)}</span>
            </div>
            {canSeeHpp && detail.lines.length > 0 && (
              <div className="flex justify-between text-xs text-dim pt-0.5">
                <span>HPP: <span className="tnum">{formatRp(totalCogs)}</span></span>
                <span>
                  Laba:{' '}
                  <strong className={`tnum ${grossProfit >= 0 ? 'text-success' : 'text-danger'}`}>
                    {formatRp(grossProfit)}
                  </strong>
                </span>
              </div>
            )}
          </div>

          {detail.payments.length > 0 && (
            <div className="flex flex-wrap gap-1.5 pt-1">
              {detail.payments.map(p => (
                <span
                  key={p.id}
                  className="inline-flex items-center gap-1.5 text-[11px] bg-card border border-line px-2 py-0.5 rounded-md text-body tnum"
                >
                  <span className="font-semibold">{PAYMENT_LABELS[p.method?.toLowerCase()] || p.method}</span>
                  <span>{formatRp(p.amount)}</span>
                </span>
              ))}
            </div>
          )}

          {compact && (
            <div className="flex flex-wrap items-center gap-1.5 pt-1">
              <Button variant="outline" size="sm" onClick={() => setReceiptSaleId(detail.sale.id)}>
                <Printer size={13} aria-hidden="true" />
                <span>Cetak</span>
              </Button>
              {canEditHpp && (
                <Button variant="outline" size="sm" onClick={() => setDetailSale(detail)}>
                  <Pencil size={13} aria-hidden="true" />
                  <span>Koreksi HPP</span>
                </Button>
              )}
              {can('sales.return') && (
                <Button variant="outline" size="sm" onClick={() => setReturnSaleId(detail.sale.id)}>
                  <RotateCcw size={13} aria-hidden="true" />
                  <span>Retur</span>
                </Button>
              )}
              {can('sales.delete') && (
                <Button variant="outline" size="sm" onClick={() => setDeleteConfirmId(detail.sale.id)}>
                  <Trash2 size={13} className="text-danger" aria-hidden="true" />
                  <span className="text-danger">Hapus</span>
                </Button>
              )}
            </div>
          )}
        </div>
      </div>
    );
  };

  return (
    <>
      <Modal
        isOpen={isOpen}
        onClose={onClose}
        size="5xl"
        title="Riwayat Transaksi"
        subtitle={loading ? 'Memuat...' : `${filtered.length} transaksi · ${totalRangeLabel} terakhir`}
        icon={FileText}
        noPadding={true}
        scrollable={false}
      >
        <div className="flex flex-col h-[76vh] max-h-[680px]">
          {/* Compact toolbar: search + range pills */}
          <div className="px-4 py-2.5 border-b border-line flex flex-col sm:flex-row sm:items-center gap-2 bg-surface">
            <div className="relative flex-1">
              <Search size={14} className="absolute left-3 top-1/2 -translate-y-1/2 text-dim pointer-events-none" />
              <input
                type="text"
                value={search}
                onChange={e => setSearch(e.target.value)}
                placeholder="Cari no. transaksi atau nama item..."
                className="w-full pl-8 pr-3 py-1.5 text-sm rounded-lg border border-line bg-card text-heading placeholder:text-dim focus:outline-none focus:ring-2 focus:ring-primary"
              />
            </div>
            <div className="flex items-center gap-1 bg-muted p-0.5 rounded-lg self-start sm:self-auto shrink-0">
              {RANGE_OPTIONS.map(opt => (
                <button
                  key={opt.days}
                  type="button"
                  onClick={() => setRangeDays(opt.days)}
                  className={`px-2.5 py-1 rounded-md text-xs font-semibold transition-colors cursor-pointer ${
                    rangeDays === opt.days
                      ? 'bg-card text-heading shadow-xs'
                      : 'text-dim hover:text-heading'
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {loading ? (
            <div className="flex-1 flex flex-col items-center justify-center gap-2">
              <Loader2 className="animate-spin text-primary" size={24} />
              <span className="text-xs text-dim">Memuat riwayat {totalRangeLabel.toLowerCase()} terakhir...</span>
            </div>
          ) : error ? (
            <div className="flex-1 flex flex-col items-center justify-center gap-3 text-center px-4">
              <p className="text-sm text-danger">{error}</p>
              <Button variant="outline" size="sm" onClick={() => fetchSales(rangeDays)}>
                Coba Lagi
              </Button>
            </div>
          ) : filtered.length === 0 ? (
            <div className="flex-1 flex flex-col items-center justify-center gap-1.5 text-center px-4">
              <ShoppingBag size={24} className="text-dim opacity-60" />
              <p className="text-sm text-dim">
                {search.trim()
                  ? 'Tidak ada transaksi yang cocok dengan pencarian.'
                  : `Belum ada transaksi dalam ${totalRangeLabel.toLowerCase()} terakhir.`}
              </p>
            </div>
          ) : (
            <div className="flex-1 min-h-0 flex flex-col md:flex-row">
              {/* Left pane: transaction list (full width on mobile with inline expandable details) */}
              <div className="w-full md:w-[46%] md:border-r border-line overflow-y-auto custom-scrollbar divide-y divide-line">
                {filtered.map((d, idx) => {
                  const s = d.sale;
                  const status = STATUS_META[s.status] || {
                    label: s.status,
                    className: 'bg-danger-soft text-danger',
                  };
                  const isSelected = idx === selectedIdx;
                  const isExpandedMobile = expandedMobileId === s.id;

                  return (
                    <div
                      key={s.id}
                      className={`transition-colors ${isSelected ? 'md:bg-primary-soft/50' : 'hover:bg-muted/40'}`}
                    >
                      <button
                        ref={el => { rowRefs.current[idx] = el; }}
                        type="button"
                        onClick={() => {
                          setSelectedIdx(idx);
                          setExpandedMobileId(prev => (prev === s.id ? null : s.id));
                        }}
                        onDoubleClick={() => setDetailSale(d)}
                        className="w-full text-left px-4 py-3 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-2 min-w-0">
                            <span className="font-mono text-xs sm:text-sm font-semibold text-heading truncate">
                              {s.transaction_no}
                            </span>
                            <span className={`px-1.5 py-0.5 rounded text-[10px] font-semibold shrink-0 ${status.className}`}>
                              {status.label}
                            </span>
                          </div>
                          <span className="font-bold text-sm text-heading tnum shrink-0">
                            {formatRp(s.grand_total)}
                          </span>
                        </div>
                        <div className="mt-1 flex items-center justify-between gap-2 text-xs text-dim">
                          <span className="truncate">{formatItemPreview(d)}</span>
                          <span className="tnum shrink-0 flex items-center gap-1">
                            <span>{formatTime(s.created_at, rangeDays > 1)}</span>
                            <span className="md:hidden">
                              {isExpandedMobile ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
                            </span>
                          </span>
                        </div>
                      </button>

                      {/* Inline expandable item details on mobile/narrow viewports */}
                      {isExpandedMobile && (
                        <div className="md:hidden px-4 pb-3">
                          {renderDetailContent(d, true)}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>

              {/* Right pane: instant live item details on desktop/tablet */}
              <div className="hidden md:flex md:w-[54%] flex-col min-h-0 bg-card">
                {activeDetail ? (
                  renderDetailContent(activeDetail, false)
                ) : (
                  <div className="flex-1 flex items-center justify-center text-xs text-dim">
                    Pilih transaksi untuk melihat rincian item.
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      </Modal>

      {detailSale && (
        <SaleDetailModal
          saleId={detailSale.sale.id}
          initialDetail={detailSale}
          onClose={() => {
            setDetailSale(null);
            fetchSales(rangeDays);
          }}
        />
      )}

      <ConfirmModal
        isOpen={Boolean(deleteConfirmId)}
        onClose={() => setDeleteConfirmId(null)}
        onConfirm={() => deleteConfirmId && handleDelete(deleteConfirmId)}
        title="Hapus Transaksi?"
        message={
          <p>
            Transaksi{' '}
            <strong className="font-mono">
              {history.find(d => d.sale.id === deleteConfirmId)?.sale.transaction_no}
            </strong>{' '}
            akan dihapus permanen.
          </p>
        }
        loading={deleting}
      />

      {receiptSaleId && <ReceiptModal saleId={receiptSaleId} onClose={() => setReceiptSaleId(null)} />}
      {returnSaleId && (
        <SaleReturnModal
          saleId={returnSaleId}
          onClose={() => {
            setReturnSaleId(null);
            fetchSales(rangeDays);
          }}
        />
      )}
    </>
  );
}
