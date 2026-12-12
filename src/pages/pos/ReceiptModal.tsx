import { Printer, CheckCircle2, AlertTriangle, Loader2 } from 'lucide-react';
import { useEffect, useState, useRef, useCallback } from 'react';
import { getSaleDetail, SaleDetail, getSettings, printRawReceipt } from '../../lib/api';
import { EscPosBuilder } from '../../lib/escpos';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';

function generateReceiptBytes(data: SaleDetail, settings: { key: string; value: string }[]): number[] {
    const pWidth = settings.find(s => s.key === 'printer_width')?.value || '80mm';
    const pChars = settings.find(s => s.key === 'printer_chars_per_line')?.value;
    const rHeader = settings.find(s => s.key === 'receipt_header')?.value || 'KIVO ERP';
    const rAddress = settings.find(s => s.key === 'receipt_address')?.value || '';
    const rFooter = settings.find(s => s.key === 'receipt_footer')?.value || 'Terima kasih atas kunjungan Anda!';
    const pCut = settings.find(s => s.key === 'printer_autocut')?.value !== 'false';
    // Missing setting means "on", matching the default shown in Hardware settings.
    const kickDrawer = settings.find(s => s.key === 'drawer_auto_open')?.value !== 'false';

    let width = pWidth === '58mm' ? 32 : 48;
    if (pChars) {
        const parsed = parseInt(pChars, 10);
        if (!isNaN(parsed) && parsed > 0) width = parsed;
    }
    
    const builder = new EscPosBuilder();
    // The drawer pulse rides along with the receipt, so the "open drawer automatically"
    // switch in Hardware settings has to be honored here or it does nothing.
    if (kickDrawer) builder.kickDrawer();
    builder.align('left');
    builder.bold(true).textLine(rHeader).bold(false);
    if (rAddress) builder.textLine(rAddress);
    builder.feed(1);

    let dateFormatted = '-';
    try {
        if (data.sale?.created_at) {
            const dt = new Date(data.sale.created_at.replace(' ', 'T'));
            dateFormatted = isNaN(dt.getTime()) ? data.sale.created_at : dt.toLocaleString('id-ID');
        }
    } catch {
        dateFormatted = data.sale?.created_at || '-';
    }

    builder.leftRight(`No: ${data.sale?.transaction_no || '-'}`, dateFormatted, width);
    const cashierName = data.cashier_name || 'Kasir';
    const priceTypeLabel = data.sale?.price_type === 'wholesale' ? 'Grosir' : 'Eceran';
    builder.leftRight(`Kasir: ${cashierName}`, `Tipe: ${priceTypeLabel}`, width);
    builder.feed(1);

    builder.drawLine(width, '-');
    if (data.lines && data.lines.length > 0) {
        data.lines.forEach(line => {
            const itemName = line.item_name || 'Produk';
            builder.bold(true).textLine(itemName).bold(false);
            
            const qty = line.qty || 1;
            const unit = line.unit_name || 'Pcs';
            const price = line.price || 0;
            const lineSubtotal = line.subtotal || (qty * price - (line.discount_amount || 0));

            builder.leftRight(`  ${qty} ${unit} x ${price.toLocaleString('id-ID')}`, lineSubtotal.toLocaleString('id-ID'), width);

            if (line.discount_amount && line.discount_amount > 0) {
                builder.leftRight(`  (Diskon Item)`, `-${line.discount_amount.toLocaleString('id-ID')}`, width);
            }
        });
    }
    builder.drawLine(width, '-');

    const totalAmount = Math.round(data.sale?.total_amount ?? 0);
    builder.leftRight('Subtotal:', `Rp ${totalAmount.toLocaleString('id-ID')}`, width);

    if (data.sale?.discount_amount && data.sale.discount_amount > 0) {
        builder.leftRight('Diskon Total:', `-Rp ${Math.round(data.sale.discount_amount).toLocaleString('id-ID')}`, width);
    }

    if (data.sale?.tax_amount && data.sale.tax_amount > 0) {
        builder.leftRight('Pajak:', `Rp ${Math.round(data.sale.tax_amount).toLocaleString('id-ID')}`, width);
    }

    const grandTotal = Math.round(data.sale?.grand_total ?? 0);
    builder.bold(true);
    builder.leftRight('TOTAL:', `Rp ${grandTotal.toLocaleString('id-ID')}`, width);
    builder.bold(false);
    builder.drawLine(width, '-');

    if (data.payments && data.payments.length > 0) {
        data.payments.forEach(p => {
            builder.leftRight(`${(p.method || 'TUNAI').toUpperCase()}:`, `Rp ${Math.round(p.amount ?? 0).toLocaleString('id-ID')}`, width);
        });

        const totalPaid = data.payments.reduce((sum, p) => sum + (p.amount || 0), 0);
        if (totalPaid > grandTotal) {
            builder.bold(true);
            builder.leftRight('KEMBALI:', `Rp ${Math.round(totalPaid - grandTotal).toLocaleString('id-ID')}`, width);
            builder.bold(false);
        }
    } else {
        builder.leftRight('BAYAR (TUNAI):', `Rp ${grandTotal.toLocaleString('id-ID')}`, width);
    }
    builder.drawLine(width, '-');

    builder.feed(1);
    if (rFooter) builder.textLine(rFooter);
    builder.textLine('Kivo POS & Business Platform');
    builder.feed(5);

    if (pCut) builder.cut();
    return builder.build();
}

interface ReceiptModalProps {
    saleId: string;
    onClose: () => void;
    /** Send the receipt to the printer on open. Off for "Simpan" without printing. */
    print?: boolean;
    title?: string;
}

const AUTO_CLOSE_SECONDS = 5;
const rp = (n: number) => `Rp ${Math.round(n).toLocaleString('id-ID')}`;
const METHOD_LABEL: Record<string, string> = { cash: 'Tunai', transfer: 'Transfer', debit: 'Debit', credit: 'Kredit', qris: 'QRIS' };

/**
 * The review of a finished sale: the change to hand back in large type, then what was bought and how it was paid.
 * Closes by itself after a few seconds or on Enter, and stays open when something went wrong.
 */
export default function ReceiptModal({ saleId, onClose, print = true, title = 'Struk Transaksi' }: ReceiptModalProps) {
    const [detail, setDetail] = useState<SaleDetail | null>(null);
    const [loadingDetail, setLoadingDetail] = useState(true);
    const [printStatus, setPrintStatus] = useState<'idle' | 'printing' | 'success' | 'error'>('idle');
    const [printMsg, setPrintMsg] = useState<string>('');
    const [timeLeft, setTimeLeft] = useState<number | null>(null);
    const hasPrinted = useRef(false);
    const doneRef = useRef<HTMLButtonElement>(null);
    // The parent passes a new function on every render; the countdown must not restart because of that.
    const closeRef = useRef(onClose);
    closeRef.current = onClose;

    useEffect(() => {
        setLoadingDetail(true);
        getSaleDetail(saleId)
            .then(res => {
                setDetail(res);
                setLoadingDetail(false);
                if (!print) setTimeLeft(AUTO_CLOSE_SECONDS);
            })
            .catch(err => {
                console.error("Failed to load sale details:", err);
                setPrintStatus('error');
                setPrintMsg('Gagal memuat rincian transaksi: ' + (err?.message || String(err)));
                setLoadingDetail(false);
            });
    }, [saleId, print]);

    const printReceipt = useCallback(async (data: SaleDetail) => {
        setTimeLeft(null);
        setPrintStatus('printing');
        setPrintMsg('Menghubungi printer...');
        try {
            const settings = await getSettings();
            // No saved printer is not an error: an empty name makes the backend use the Windows
            // default printer, so a first-time cashier can print without visiting Settings.
            const pName = settings.find(s => s.key === 'printer_name')?.value || '';

            const rawBytes = generateReceiptBytes(data, settings);
            await printRawReceipt(pName, rawBytes);
            setPrintStatus('success');
            setPrintMsg(`Struk dikirim ke ${pName || 'printer default Windows'}`);
            setTimeLeft(AUTO_CLOSE_SECONDS);
        } catch (e: any) {
            console.error("Print receipt failed:", e);
            setPrintStatus('error');
            setPrintMsg(`Gagal mencetak struk: ${e?.message || String(e)}`);
        }
    }, []);

    useEffect(() => {
        if (!print || !detail || hasPrinted.current) return;
        hasPrinted.current = true;
        printReceipt(detail);
    }, [print, detail, printReceipt]);

    useEffect(() => {
        if (timeLeft === null) return;
        if (timeLeft <= 0) {
            closeRef.current();
            return;
        }
        const timer = setTimeout(() => setTimeLeft(timeLeft - 1), 1000);
        return () => clearTimeout(timer);
    }, [timeLeft]);

    useEffect(() => {
        doneRef.current?.focus();
        const onKey = (e: KeyboardEvent) => {
            // A barcode scan ends in Enter too: the scanner handles that one and marks it prevented.
            if (e.key !== 'Enter' || e.defaultPrevented || e.repeat) return;
            e.preventDefault();
            // Closing before the sale is loaded would lose the print that is waiting for it.
            if (doneRef.current && !doneRef.current.disabled) closeRef.current();
        };
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
    }, []);

    useEffect(() => {
        if (!loadingDetail) doneRef.current?.focus();
    }, [loadingDetail]);

    const sale = detail?.sale;
    const payments = detail?.payments ?? [];
    const paid = payments.reduce((sum, p) => sum + (p.amount || 0), 0);
    const change = sale ? Math.max(0, Math.round(paid - sale.grand_total)) : 0;
    const cashOnly = payments.every(p => p.method === 'cash');

    return (
        <Modal
            isOpen={true}
            onClose={onClose}
            size="lg"
            title={title}
            subtitle={sale ? `${sale.transaction_no} · ${detail?.cashier_name || 'Kasir'}` : undefined}
            icon={CheckCircle2}
            footer={
                <div className="flex flex-wrap items-center justify-between w-full gap-2">
                    <span className="text-xs text-dim tnum" aria-live="off">
                        {timeLeft !== null && <>Menutup dalam <strong className="text-heading">{timeLeft} detik</strong></>}
                    </span>
                    <div className="flex gap-2 ml-auto">
                        <Button
                            variant="outline"
                            size="md"
                            type="button"
                            onClick={() => detail && printReceipt(detail)}
                            disabled={!detail || printStatus === 'printing'}
                        >
                            <Printer size={14} aria-hidden="true" />
                            <span>{print || printStatus !== 'idle' ? 'Cetak Ulang' : 'Cetak Struk'}</span>
                        </Button>
                        <Button ref={doneRef} variant="primary" size="md" type="button" onClick={onClose} disabled={loadingDetail}>
                            <span>Selesai</span>
                            <kbd className="hidden sm:inline font-mono text-[11px] opacity-80">(Enter)</kbd>
                        </Button>
                    </div>
                </div>
            }
        >
            <div className="space-y-3.5">
                {loadingDetail && (
                    <div className="py-6 flex flex-col items-center justify-center gap-2">
                        <Loader2 size={22} className="animate-spin text-primary" />
                        <span className="text-xs text-dim">Memuat transaksi...</span>
                    </div>
                )}

                {sale && (
                    <div className="rounded-xl bg-success-soft border-2 border-success/40 px-4 py-5 text-center">
                        <p className="text-sm font-semibold text-success">Kembalian</p>
                        <p className="mt-1 text-5xl sm:text-6xl font-extrabold tracking-tight text-success tnum break-all">{rp(change)}</p>
                        {change === 0 && (
                            <p className="mt-1.5 text-xs font-semibold text-body">
                                {cashOnly ? 'Uang pas, tidak ada kembalian' : `Lunas lewat ${payments.map(p => METHOD_LABEL[p.method] ?? p.method).join(', ')}, tidak ada kembalian`}
                            </p>
                        )}
                    </div>
                )}

                {printStatus !== 'idle' && !loadingDetail && (
                    <div
                        role="status"
                        className={`px-3 py-2 rounded-lg border flex items-center gap-2 text-xs font-semibold ${
                            printStatus === 'error' ? 'bg-danger-soft border-danger/25 text-danger' : 'bg-muted border-line text-body'
                        }`}
                    >
                        {printStatus === 'printing' && <Loader2 size={14} className="animate-spin shrink-0" />}
                        {printStatus === 'success' && <CheckCircle2 size={14} className="shrink-0 text-success" />}
                        {printStatus === 'error' && <AlertTriangle size={14} className="shrink-0" />}
                        <span>{printMsg}</span>
                    </div>
                )}

                {sale && (
                    <div className="bg-muted/60 p-3.5 rounded-xl border border-line space-y-1.5 text-sm">
                        <div className="flex justify-between font-bold text-heading">
                            <span>Total belanja</span>
                            <span className="tnum">{rp(sale.grand_total)}</span>
                        </div>
                        {payments.map((p, i) => (
                            <div key={i} className="flex justify-between text-body">
                                <span>Dibayar ({METHOD_LABEL[p.method] ?? p.method})</span>
                                <span className="tnum">{rp(p.amount)}</span>
                            </div>
                        ))}
                        {sale.discount_amount > 0 && (
                            <div className="flex justify-between text-xs text-dim">
                                <span>Termasuk diskon</span>
                                <span className="tnum">-{rp(sale.discount_amount)}</span>
                            </div>
                        )}
                        {sale.tax_amount > 0 && (
                            <div className="flex justify-between text-xs text-dim">
                                <span>Pajak</span>
                                <span className="tnum">{rp(sale.tax_amount)}</span>
                            </div>
                        )}
                    </div>
                )}

                {detail && detail.lines.length > 0 && (
                    <ul className="max-h-40 overflow-y-auto custom-scrollbar divide-y divide-line border border-line rounded-xl" aria-label="Barang yang dibeli">
                        {detail.lines.map((line, i) => (
                            <li key={i} className="flex justify-between gap-3 px-3 py-2 text-xs">
                                <span className="min-w-0">
                                    <span className="block font-semibold text-heading truncate">{line.item_name || 'Produk'}</span>
                                    <span className="text-dim tnum">{line.qty} {line.unit_name || 'Pcs'} × {rp(line.price)}</span>
                                </span>
                                <span className="shrink-0 font-semibold text-heading tnum">{rp(line.subtotal || line.qty * line.price - (line.discount_amount || 0))}</span>
                            </li>
                        ))}
                    </ul>
                )}
            </div>
        </Modal>
    );
}
