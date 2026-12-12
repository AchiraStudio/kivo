// "Akses Kasir": a QR that opens this cashier from any phone or tablet through the Cloudflare link,
// logged in as the person who is signed in here. The Wi-Fi address stays as a plain fallback.
import { useCallback, useEffect, useState } from 'react';
import { QRCodeSVG } from 'qrcode.react';
import { Copy, Check, Globe, Loader2, Power, RefreshCw, Wifi } from 'lucide-react';
import { getLanStatus, LanStatus } from '../../lib/api';
import { getOnlineStatus, OnlineStatus, startOnline } from '../../lib/online';
import { listen } from '../../lib/events';
import Modal from '../ui/Modal';
import Button from '../ui/Button';
import { toast } from '../ui/Toast';
import { useAuthStore, encodeSessionPayload } from '../../store/AuthStore';

interface HostQrModalProps {
  isOpen: boolean;
  onClose: () => void;
}

/** Adds the signed-in session to a link so the phone opens straight into the cashier. */
export function withSession(link: string, token: string | null, user: unknown): string {
  if (!link || !token || !user) return link;
  const session = encodeSessionPayload(token, user as Parameters<typeof encodeSessionPayload>[1]);
  return `${link}${link.includes('?') ? '&' : '?'}session=${encodeURIComponent(session)}`;
}

export default function HostQrModal({ isOpen, onClose }: HostQrModalProps) {
  const { token, user } = useAuthStore();
  const [online, setOnline] = useState<OnlineStatus | null>(null);
  const [lan, setLan] = useState<LanStatus | null>(null);
  const [error, setError] = useState('');
  const [starting, setStarting] = useState(false);
  const [copied, setCopied] = useState(false);

  const load = useCallback(async () => {
    if (!token) return;
    setError('');
    try {
      setLan(await getLanStatus());
    } catch {
      // The Wi-Fi address is only a fallback.
    }
    try {
      setOnline(await getOnlineStatus(token));
    } catch (e) {
      setError(String(e));
    }
  }, [token]);

  useEffect(() => {
    if (!isOpen) return;
    load();
    let off: (() => void) | undefined;
    let gone = false;
    listen('kivo:online', load).then((fn) => (gone ? fn() : (off = fn)));
    return () => {
      gone = true;
      off?.();
    };
  }, [isOpen, load]);

  const turnOn = async () => {
    if (!token) return;
    setStarting(true);
    try {
      await startOnline(token);
    } catch (e) {
      toast.error('Gagal menyalakan akses online', String(e));
    } finally {
      setStarting(false);
      load();
    }
  };

  const on = online?.phase === 'on' && !!online.link;
  const working = online?.phase === 'downloading' || online?.phase === 'starting';
  const qrValue = on ? withSession(online!.link, token, user) : '';
  const wifiUrl = lan ? `http://${lan.local_ip}:${lan.http_port}` : '';

  const copy = (text: string) => {
    navigator.clipboard.writeText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };

  return (
    <Modal
      isOpen={isOpen}
      onClose={onClose}
      title="Akses Kasir dari HP"
      subtitle="Scan dengan aplikasi Kivo di Android, dari mana saja"
      size="sm"
      headerRight={
        <button
          type="button"
          onClick={load}
          aria-label="Muat ulang status"
          className="w-8 h-8 flex items-center justify-center text-dim hover:text-heading hover:bg-muted rounded-lg transition-colors cursor-pointer"
          title="Muat ulang"
        >
          <RefreshCw size={14} />
        </button>
      }
      footer={
        <Button variant="primary" size="sm" onClick={onClose}>
          Tutup
        </Button>
      }
    >
      <div className="space-y-4">
        {on ? (
          <div className="flex flex-col items-center p-5 bg-card border border-line rounded-xl">
            <div className="flex items-center gap-1.5 text-xs font-semibold text-success mb-3">
              <Globe size={14} /> Online lewat Cloudflare
            </div>
            <div className="p-3 bg-white rounded-lg border border-line">
              <QRCodeSVG value={qrValue} size={188} level="L" includeMargin={false} />
            </div>
            <div className="mt-3.5 w-full flex items-center justify-between gap-2 bg-muted/60 px-3 py-2 rounded-lg border border-line">
              <span className="font-mono text-xs font-semibold text-heading truncate">{online!.link.replace(/\?key=.*/, '')}</span>
              <button
                type="button"
                onClick={() => copy(online!.link)}
                aria-label="Salin link online"
                className="p-1 text-dim hover:text-heading cursor-pointer shrink-0"
                title="Salin link (tanpa login otomatis)"
              >
                {copied ? <Check size={14} className="text-success" /> : <Copy size={14} />}
              </button>
            </div>
            {user && (
              <p className="text-[11px] text-dim mt-2 text-center">
                HP yang scan otomatis masuk sebagai <span className="font-semibold text-heading">{user.name}</span>.
                Siapa pun yang memegang QR ini bisa membuka data toko.
              </p>
            )}
          </div>
        ) : (
          <div className="flex flex-col items-center text-center gap-3 p-5 bg-card border border-line rounded-xl">
            <div className="w-11 h-11 rounded-xl bg-primary-soft text-primary flex items-center justify-center">
              {working ? <Loader2 size={20} className="animate-spin" /> : <Globe size={20} />}
            </div>
            <p className="text-sm font-bold text-heading">{working ? 'Menyambungkan ke Cloudflare...' : 'Akses online belum menyala'}</p>
            <p className="text-xs text-dim">
              {working
                ? online?.phase === 'downloading'
                  ? 'Mengunduh komponen Cloudflare (hanya sekali).'
                  : 'Sebentar, link dan QR akan muncul di sini.'
                : 'Nyalakan agar HP bisa terhubung dari Wi-Fi mana pun. Gratis, tanpa akun Cloudflare.'}
            </p>
            {online?.error && !working && <p className="text-xs text-danger break-words">{online.error}</p>}
            {error && <p className="text-xs text-danger break-words">{error}</p>}
            {!working && (
              <Button size="sm" onClick={turnOn} loading={starting}>
                <Power size={13} /> Nyalakan akses online
              </Button>
            )}
          </div>
        )}

        {wifiUrl && (
          <div className="flex items-center gap-2 px-3 py-2.5 bg-muted/60 border border-line rounded-lg text-xs">
            <Wifi size={14} className="text-dim shrink-0" />
            <div className="min-w-0">
              <p className="font-semibold text-heading">Satu Wi-Fi? Tidak perlu QR.</p>
              <p className="text-dim">
                Buka aplikasi Kivo di HP, kasir <span className="font-mono">{lan?.device_name}</span> muncul otomatis ({wifiUrl.replace('http://', '')}).
              </p>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}
