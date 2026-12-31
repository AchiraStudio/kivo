// Setup of an extra cashier PC: find the main PC on this Wi-Fi, prove who you are, copy its data.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { AlertCircle, CheckCircle2, Loader2, Monitor, RefreshCw, Wifi } from 'lucide-react';
import Button from '../../components/ui/Button';
import { discoverHosts, FoundHost, hostAddress } from '../../lib/discovery';
import { restartApp } from '../../lib/online';

const INPUT_CLASS =
  'w-full h-9 px-3 bg-input border border-line rounded-lg text-heading placeholder:text-dim text-sm focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 transition-colors';

interface Props {
  onBack: () => void;
  /** This PC was already set up, so it has data of its own that will be replaced. */
  replacesData: boolean;
}

export default function LanJoinSetup({ onBack, replacesData }: Props) {
  const [hosts, setHosts] = useState<FoundHost[]>([]);
  const [searching, setSearching] = useState(true);
  const [address, setAddress] = useState('');
  const [code, setCode] = useState('');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [copied, setCopied] = useState<{ items: number; sales: number } | null>(null);

  const search = useCallback(async () => {
    setSearching(true);
    const found = await discoverHosts();
    setHosts(found);
    // Only one to choose from: choose it.
    if (found.length === 1) setAddress((typed) => typed || hostAddress(found[0]));
    setSearching(false);
  }, []);

  useEffect(() => {
    search();
  }, [search]);

  const ready = address.trim() && code.replace(/[^a-zA-Z0-9]/g, '').length === 8 && username.trim() && password;

  const connect = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready || busy) return;
    setBusy(true);
    setError('');
    try {
      setCopied(await invoke('setup_join_lan', { address, code, username: username.trim(), password }));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  if (copied) {
    return (
      <div className="space-y-5">
        <div className="flex items-center gap-3">
          <div className="w-9 h-9 rounded-lg bg-success-soft text-success flex items-center justify-center shrink-0">
            <CheckCircle2 size={20} />
          </div>
          <div>
            <h2 className="text-base font-bold text-heading">Perangkat Terhubung</h2>
            <p className="text-xs text-dim">
              {copied.items.toLocaleString('id-ID')} barang dan {copied.sales.toLocaleString('id-ID')} penjualan tersalin. Mulai ulang Kivo, lalu
              masuk dengan akun dari PC utama.
            </p>
          </div>
        </div>
        <div className="flex justify-end pt-3 border-t border-line">
          <Button type="button" variant="primary" size="md" onClick={() => restartApp().catch((err) => setError(String(err)))}>
            Mulai ulang sekarang
          </Button>
        </div>
        {error && <p role="alert" className="text-xs text-danger">{error}</p>}
      </div>
    );
  }

  return (
    <form onSubmit={connect} className="space-y-4">
      <div>
        <h2 className="text-base font-bold text-heading">Hubungkan ke PC Utama</h2>
        <p className="text-xs text-dim mt-0.5">Kedua PC harus di Wi-Fi atau jaringan kabel yang sama, dan Kivo di PC utama menyala.</p>
      </div>

      <div className="space-y-2">
        <div className="flex items-center justify-between">
          <span className="text-xs font-semibold text-heading">PC utama di jaringan ini</span>
          <Button type="button" variant="outline" size="sm" onClick={search} disabled={searching || busy}>
            <RefreshCw size={13} className={searching ? 'animate-spin' : ''} /> Cari lagi
          </Button>
        </div>
        {hosts.map((h) => {
          const selected = address === hostAddress(h);
          return (
            <button
              type="button"
              key={hostAddress(h)}
              onClick={() => setAddress(hostAddress(h))}
              aria-pressed={selected}
              className={`w-full flex items-center gap-3 p-3 rounded-lg border text-left cursor-pointer transition-colors ${
                selected ? 'border-primary bg-primary-soft' : 'border-line bg-card hover:bg-muted/60'
              }`}
            >
              <Monitor size={18} className={selected ? 'text-primary' : 'text-dim'} />
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-semibold text-heading truncate">{h.device_name}</span>
                <span className="block text-[11px] font-mono text-dim">{h.ip_address}</span>
              </span>
            </button>
          );
        })}
        {hosts.length === 0 && (
          <p role="status" className="flex items-center gap-2 text-xs text-dim p-3 rounded-lg border border-dashed border-line">
            {searching ? <Loader2 size={14} className="animate-spin shrink-0" /> : <Wifi size={14} className="shrink-0" />}
            {searching ? 'Mencari PC utama...' : 'Belum ditemukan. Ketik alamat IP PC utama di bawah.'}
          </p>
        )}
        <input
          value={address}
          onChange={(e) => setAddress(e.target.value)}
          placeholder="Atau ketik alamat IP, mis. 192.168.1.8"
          aria-label="Alamat PC utama"
          className={`${INPUT_CLASS} font-mono text-xs`}
        />
      </div>

      <div className="space-y-1">
        <label htmlFor="lan-code" className="text-xs font-semibold text-heading block">Kode dari PC utama *</label>
        <input
          id="lan-code"
          value={code}
          onChange={(e) => setCode(e.target.value.toUpperCase())}
          maxLength={9}
          autoComplete="off"
          spellCheck={false}
          placeholder="ABCD 2345"
          className={`${INPUT_CLASS} font-mono font-bold tracking-[0.2em]`}
        />
        <p className="text-[11px] text-dim">Di PC utama: Pengaturan, Jaringan &amp; Online.</p>
      </div>

      <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <div className="space-y-1">
          <label htmlFor="lan-user" className="text-xs font-semibold text-heading block">Username pemilik/admin *</label>
          <input
            id="lan-user"
            value={username}
            onChange={(e) => setUsername(e.target.value.toLowerCase().replace(/\s/g, ''))}
            placeholder="owner"
            className={INPUT_CLASS}
          />
        </div>
        <div className="space-y-1">
          <label htmlFor="lan-pass" className="text-xs font-semibold text-heading block">Password *</label>
          <input id="lan-pass" type="password" value={password} onChange={(e) => setPassword(e.target.value)} className={INPUT_CLASS} />
        </div>
      </div>

      {replacesData && (
        <p className="text-xs text-warning">
          Data di PC ini akan diganti dengan data PC utama. Database yang sekarang disimpan sebagai file cadangan.
        </p>
      )}
      {error && (
        <p role="alert" className="flex items-center gap-2 text-xs text-danger bg-danger-soft rounded-lg px-3 py-2">
          <AlertCircle size={14} className="shrink-0" /> {error}
        </p>
      )}

      <div className="flex justify-between pt-3 border-t border-line">
        <Button type="button" variant="outline" size="md" onClick={onBack} disabled={busy}>
          Kembali
        </Button>
        <Button type="submit" variant="primary" size="md" loading={busy} disabled={!ready}>
          {busy ? 'Menyalin data...' : 'Hubungkan & Salin Data'}
        </Button>
      </div>
    </form>
  );
}
