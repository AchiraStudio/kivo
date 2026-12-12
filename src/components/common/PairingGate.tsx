// A phone or browser the main PC does not know yet (first use, after an update, or after its key
// was withdrawn) types the code shown on that PC. This is also the way back in after "cabut semua".
import { useCallback, useEffect, useState } from 'react';
import { Link2 } from 'lucide-react';
import {
  getHostUrl,
  hasConfiguredHost,
  hostHeaders,
  isMobileTauri,
  isRemoteClient,
  NEEDS_PAIRING_EVENT,
  pairWithHost,
  setHostUrl,
} from '../../lib/runtime';
import Button from '../ui/Button';

export default function PairingGate() {
  const [needed, setNeeded] = useState(false);
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  const probe = useCallback(async () => {
    // The Android app has nothing to pair with until a cashier PC is chosen.
    if (!isRemoteClient() || (isMobileTauri() && !hasConfiguredHost())) return;
    try {
      const res = await fetch(`${getHostUrl()}/api/lan/version`, { headers: hostHeaders(), signal: AbortSignal.timeout(4000) });
      if (res.status === 401) setNeeded(true);
    } catch {
      // Unreachable is a different problem; the app shows its own offline notice.
    }
  }, []);

  useEffect(() => {
    probe();
    const ask = () => setNeeded(true);
    window.addEventListener(NEEDS_PAIRING_EVENT, ask);
    return () => window.removeEventListener(NEEDS_PAIRING_EVENT, ask);
  }, [probe]);

  if (!needed) return null;

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError('');
    try {
      await pairWithHost(code);
      window.location.reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <div role="dialog" aria-modal="true" aria-labelledby="pairing-title" className="fixed inset-0 z-[200] bg-background overflow-y-auto flex items-center justify-center p-4">
      <form onSubmit={submit} className="w-full max-w-[360px] bg-card border border-line rounded-2xl p-6 space-y-4">
        <div className="flex items-start gap-3">
          <div className="w-10 h-10 rounded-lg bg-primary-soft text-primary flex items-center justify-center shrink-0">
            <Link2 size={18} />
          </div>
          <div>
            <h1 id="pairing-title" className="text-base font-bold text-heading">Sambungkan perangkat ini</h1>
            <p className="text-xs text-dim mt-1">
              Di PC utama buka <span className="font-semibold text-heading">Pengaturan, Jaringan &amp; Online</span>, lalu ketik kode 8 karakter yang tampil di sana.
            </p>
          </div>
        </div>
        <div className="space-y-1.5">
          <label htmlFor="pairing-code" className="text-xs font-semibold text-heading block">Kode dari PC utama</label>
          <input
            id="pairing-code"
            autoFocus
            autoComplete="off"
            autoCapitalize="characters"
            spellCheck={false}
            maxLength={9}
            value={code}
            onChange={(e) => setCode(e.target.value.toUpperCase())}
            className="w-full h-14 text-center font-mono text-2xl font-bold tracking-[0.25em] bg-input border border-line rounded-lg text-heading focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
          />
        </div>
        {error && <p role="alert" className="text-xs font-medium text-danger bg-danger-soft rounded-lg px-3 py-2">{error}</p>}
        <Button type="submit" variant="primary" size="lg" fullWidth loading={busy} disabled={code.replace(/[^A-Z0-9]/g, '').length < 8}>
          Sambungkan
        </Button>
        {isMobileTauri() && (
          <button
            type="button"
            onClick={() => {
              setHostUrl(null);
              window.location.reload();
            }}
            className="w-full min-h-11 text-xs font-semibold text-primary rounded-lg cursor-pointer active:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
          >
            Ganti komputer kasir
          </button>
        )}
      </form>
    </div>
  );
}
