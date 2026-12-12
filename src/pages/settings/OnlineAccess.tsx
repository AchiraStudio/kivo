// Settings > Jaringan: reach the main PC from anywhere, or connect this PC to one.
import { useCallback, useEffect, useState } from 'react';
import { QRCodeSVG } from 'qrcode.react';
import { Check, Copy, Database, Globe, KeyRound, Loader2, Link2, Power, RefreshCw, Smartphone } from 'lucide-react';
import Button from '../../components/ui/Button';
import ConfirmModal from '../../components/ui/ConfirmModal';
import Modal from '../../components/ui/Modal';
import { toast } from '../../components/ui/Toast';
import { useAuthStore } from '../../store/AuthStore';
import { listen } from '../../lib/events';
import type { LanStatus } from '../../lib/api';
import {
  connectByLink, copyMainDatabase, getOnlineStatus, newOnlineKey, OnlineStatus, restartApp, saveOnlineSettings,
  startOnline, stopOnline,
} from '../../lib/online';

const inputClass =
  'w-full h-9 bg-input border border-line rounded-lg px-3 text-sm text-heading placeholder:text-dim focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:opacity-50';

function CopyField({ value, label }: { value: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex gap-2">
      <input readOnly value={value} aria-label={label} onFocus={(e) => e.currentTarget.select()} className={`${inputClass} font-mono text-xs`} />
      <Button
        variant="outline"
        size="md"
        onClick={() => {
          navigator.clipboard.writeText(value);
          setCopied(true);
          setTimeout(() => setCopied(false), 1800);
        }}
      >
        {copied ? <Check size={14} /> : <Copy size={14} />} {copied ? 'Tersalin' : 'Salin'}
      </Button>
    </div>
  );
}

const PHASE_TEXT: Record<string, string> = {
  downloading: 'Mengunduh komponen Cloudflare (hanya sekali)...',
  starting: 'Menyambungkan ke internet...',
};

/** The main PC side: switch the online link on and off. */
function Host({ token }: { token: string }) {
  const [status, setStatus] = useState<OnlineStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmKey, setConfirmKey] = useState(false);
  const [fixedUrl, setFixedUrl] = useState('');
  const [tunnelToken, setTunnelToken] = useState('');

  const load = useCallback(async () => {
    try {
      const s = await getOnlineStatus(token);
      setStatus(s);
      setFixedUrl((v) => v || s.fixedUrl);
    } catch (e) {
      toast.error(String(e));
    }
  }, [token]);

  useEffect(() => {
    load();
    let off: (() => void) | undefined;
    let gone = false;
    listen('kivo:online', load).then((fn) => (gone ? fn() : (off = fn)));
    return () => {
      gone = true;
      off?.();
    };
  }, [load]);

  const run = async (action: () => Promise<unknown>, failure: string) => {
    setBusy(true);
    try {
      await action();
    } catch (e) {
      toast.error(failure, String(e));
    } finally {
      setBusy(false);
      load();
    }
  };

  if (!status) return null;
  const working = status.phase === 'downloading' || status.phase === 'starting';
  const on = status.phase === 'on';

  return (
    <section className="bg-card rounded-xl border border-line p-5 space-y-4">
      <div className="flex items-start gap-3">
        <div className={`w-9 h-9 rounded-lg flex items-center justify-center shrink-0 ${on ? 'bg-success-soft text-success' : 'bg-primary-soft text-primary'}`}>
          <Globe size={18} />
        </div>
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-bold text-heading">Akses online (Cloudflare)</h2>
          <p className="text-xs text-dim mt-0.5">
            Satu link dan satu QR untuk HP Android, laptop, atau cabang lain, dari Wi-Fi mana pun. Gratis lewat Cloudflare, tanpa akun.
          </p>
        </div>
        {on ? (
          <Button variant="outline" size="sm" onClick={() => run(() => stopOnline(token), 'Gagal mematikan')} loading={busy}>
            <Power size={13} /> Matikan
          </Button>
        ) : (
          <Button size="sm" onClick={() => run(() => startOnline(token), 'Gagal menyalakan')} loading={busy || working} disabled={working}>
            <Power size={13} /> Aktifkan
          </Button>
        )}
      </div>

      {working && (
        <p className="flex items-center gap-2 text-xs text-dim" role="status">
          <Loader2 size={13} className="animate-spin" /> {PHASE_TEXT[status.phase]}
        </p>
      )}
      {status.error && !working && !on && (
        <p className="text-xs text-danger bg-danger-soft rounded-lg px-3 py-2 break-words" role="alert">{status.error}</p>
      )}

      {on && (
        <div className="space-y-3">
          <div className="space-y-1.5">
            <label className="text-xs font-semibold text-heading">Link untuk HP dan browser</label>
            <CopyField value={status.phoneLink} label="Link HP" />
            <div className="flex items-center gap-4 p-3 rounded-lg border border-line bg-muted/40">
              <div className="p-2 bg-white rounded-md border border-line shrink-0">
                <QRCodeSVG value={status.phoneLink} size={104} level="M" />
              </div>
              <div className="text-xs text-dim space-y-1 min-w-0">
                <p className="flex items-center gap-1.5 font-semibold text-heading"><Smartphone size={13} /> Scan dari aplikasi Kivo Android</p>
                <p>Buka Kivo di HP, ketuk <span className="font-semibold text-heading">Scan QR online</span>, lalu masuk dengan akun. Untuk masuk otomatis sebagai Anda, pakai ikon QR di bilah atas.</p>
              </div>
            </div>
          </div>
          <div className="space-y-1.5">
            <label className="text-xs font-semibold text-heading">Link untuk PC kasir lain (dari mana saja)</label>
            <CopyField value={status.link} label="Link PC kasir" />
            <p className="text-xs text-warning">
              Link PC kasir bisa menyalin seluruh data toko. Bagikan hanya untuk PC milik toko.
            </p>
          </div>
          <Button variant="outline" size="sm" onClick={() => setConfirmKey(true)}>
            <KeyRound size={13} /> Ganti kunci (link lama berhenti berlaku)
          </Button>
        </div>
      )}

      <div className="space-y-1.5">
        <label className="text-xs font-semibold text-heading">Link untuk PC kasir di Wi-Fi yang sama</label>
        <CopyField value={status.wifiLink} label="Link Wi-Fi" />
        <p className="text-xs text-dim">Tempel di PC itu pada bagian "Hubungkan dengan link PC utama". Link ini bisa menyalin seluruh data toko.</p>
      </div>

      <div className="space-y-3 pt-1 border-t border-line">
        <label className="flex items-center gap-2 text-xs font-semibold text-heading cursor-pointer pt-3">
          <input
            type="checkbox"
            className="accent-primary"
            checked={status.autoStart}
            onChange={(e) => run(() => saveOnlineSettings(token, e.target.checked, status.fixedUrl), 'Gagal menyimpan')}
          />
          Nyalakan otomatis saat Kivo dibuka
        </label>
        <details className="text-xs">
          <summary className="cursor-pointer font-semibold text-heading">Link tetap (opsional)</summary>
          <div className="space-y-2 mt-2">
            <p className="text-dim">
              Tanpa ini, link berubah setiap akses online dimatikan lalu dinyalakan. Untuk link yang tidak berubah, buat Cloudflare Tunnel di akun Cloudflare Anda
              dengan tujuan <code className="font-mono">http://localhost:3701</code>, lalu isi dua kolom ini.
            </p>
            <input value={fixedUrl} onChange={(e) => setFixedUrl(e.target.value)} placeholder="https://kasir.tokoanda.com" aria-label="Alamat tetap" className={inputClass} />
            <input
              type="password"
              value={tunnelToken}
              onChange={(e) => setTunnelToken(e.target.value)}
              placeholder={status.hasTunnelToken ? 'Token tersimpan (kosongkan untuk tidak mengubah)' : 'Token Cloudflare Tunnel'}
              aria-label="Token tunnel"
              className={`${inputClass} font-mono`}
            />
            <div className="flex gap-2">
              <Button
                size="sm"
                variant="outline"
                loading={busy}
                onClick={() => run(async () => {
                  await saveOnlineSettings(token, status.autoStart, fixedUrl, tunnelToken || undefined);
                  setTunnelToken('');
                  toast.success('Tersimpan', on ? 'Matikan lalu aktifkan lagi agar berlaku.' : undefined);
                }, 'Gagal menyimpan')}
              >
                Simpan
              </Button>
              {status.hasTunnelToken && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => run(async () => {
                    await saveOnlineSettings(token, status.autoStart, '', '');
                    setFixedUrl('');
                  }, 'Gagal menghapus')}
                >
                  Hapus link tetap
                </Button>
              )}
            </div>
          </div>
        </details>
      </div>

      {confirmKey && (
        <ConfirmModal
          title="Ganti kunci?"
          message="Semua perangkat yang memakai link lama akan terputus sampai Anda membagikan link yang baru."
          confirmLabel="Ganti kunci"
          variant="warning"
          onConfirm={() => {
            setConfirmKey(false);
            run(() => newOnlineKey(token), 'Gagal mengganti kunci');
          }}
          onCancel={() => setConfirmKey(false)}
        />
      )}
    </section>
  );
}

/** The other PC's side: connect with a link, then copy the whole database if wanted. */
function Branch({ token, status, onChanged }: { token: string; status: LanStatus | null; onChanged: () => void }) {
  const [link, setLink] = useState('');
  const [connecting, setConnecting] = useState(false);
  const [confirmCopy, setConfirmCopy] = useState(false);
  const [copying, setCopying] = useState(false);
  const [copied, setCopied] = useState<{ items: number; sales: number } | null>(null);

  const linked = !!status?.paired_parent_key;

  const connect = async () => {
    setConnecting(true);
    try {
      const res = await connectByLink(token, link);
      toast.success('Terhubung', `PC utama: ${res.device_name}`);
      setLink('');
      onChanged();
    } catch (e) {
      toast.error('Gagal terhubung', String(e));
    } finally {
      setConnecting(false);
    }
  };

  const copy = async () => {
    setConfirmCopy(false);
    setCopying(true);
    try {
      setCopied(await copyMainDatabase(token));
    } catch (e) {
      toast.error('Gagal menyalin database', String(e));
    } finally {
      setCopying(false);
    }
  };

  return (
    <section className="bg-card rounded-xl border border-line p-5 space-y-4">
      <div className="flex items-start gap-3">
        <div className="w-9 h-9 rounded-lg bg-primary-soft text-primary flex items-center justify-center shrink-0">
          <Link2 size={18} />
        </div>
        <div className="min-w-0">
          <h2 className="text-sm font-bold text-heading">Hubungkan dengan link PC utama</h2>
          <p className="text-xs text-dim mt-0.5">
            Tempel link yang dibagikan PC utama. Bisa dari mana saja, tidak harus satu Wi-Fi. Setelah terhubung, data selalu sinkron.
          </p>
        </div>
      </div>
      <div className="flex gap-2">
        <input
          value={link}
          onChange={(e) => setLink(e.target.value)}
          onKeyDown={(e) => e.key === 'Enter' && link.trim() && connect()}
          placeholder="https://....trycloudflare.com/?key=..."
          aria-label="Link PC utama"
          className={`${inputClass} font-mono text-xs`}
        />
        <Button onClick={connect} loading={connecting} disabled={!link.trim()}>
          Hubungkan
        </Button>
      </div>

      <div className="pt-4 border-t border-line space-y-2">
        <div className="flex items-center gap-2 text-sm font-bold text-heading">
          <Database size={15} /> Salin seluruh database dari PC utama
        </div>
        <p className="text-xs text-dim">
          Menyalin semua data (barang, harga bertingkat, penjualan, pelanggan, akun, jurnal, semua tabel) ke PC ini. Database lama di PC ini disimpan sebagai
          file cadangan. Pengaturan koneksi dan printer PC ini tidak berubah.
        </p>
        <Button variant="outline" onClick={() => setConfirmCopy(true)} loading={copying} disabled={!linked}>
          <RefreshCw size={14} /> Salin database sekarang
        </Button>
        {!linked && <p className="text-xs text-dim">Hubungkan dulu dengan link lengkap (yang memuat ?key=) dari PC utama.</p>}
      </div>

      {confirmCopy && (
        <ConfirmModal
          title="Ganti database PC ini?"
          message="Semua data di PC ini akan diganti dengan salinan dari PC utama. Database yang sekarang disimpan sebagai cadangan di folder data Kivo. Setelah selesai, Kivo perlu dimulai ulang."
          confirmLabel="Salin"
          variant="warning"
          onConfirm={copy}
          onCancel={() => setConfirmCopy(false)}
        />
      )}
      {copied && (
        <Modal
          title="Database berhasil disalin"
          size="sm"
          closeOnBackdropClick={false}
          showCloseButton={false}
          closeOnEsc={false}
          footer={
            <Button onClick={() => restartApp().catch((e) => toast.error(String(e)))}>Mulai ulang sekarang</Button>
          }
        >
          <p className="text-sm text-body">
            {copied.items.toLocaleString('id-ID')} barang dan {copied.sales.toLocaleString('id-ID')} penjualan siap dipakai. Mulai ulang Kivo untuk
            beralih ke database baru, lalu masuk dengan akun dari PC utama.
          </p>
        </Modal>
      )}
    </section>
  );
}

export default function OnlineAccess({ status, onChanged }: { status: LanStatus | null; onChanged: () => void }) {
  const token = useAuthStore((s) => s.token);
  if (!token) return null;
  return status?.role === 'parent' ? <Host token={token} /> : <Branch token={token} status={status} onChanged={onChanged} />;
}
