// Owner only: the assistants' own CLIs running for real inside Kivo (no console window). Everything the CLI can do
// works here, including its slash commands and Remote Control. A missing CLI is installed and signed in from here.
import { useEffect, useRef, useState } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { Download, LogIn, Play, X } from 'lucide-react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { toast } from '../../components/ui/Toast';
import { listen } from '../../lib/events';
import {
  PROVIDER_IDS, PROVIDERS, ProviderId, ProviderInfo, TermInfo, termAttach, termClose, termList, termOpen, termResize, termWrite,
} from '../../lib/agent';

const fromBase64 = (b64: string) => Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));

function Screen({ token, term, onKey }: { token: string; term: TermInfo; onKey?: () => void }) {
  const host = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const screen = new Terminal({
      fontFamily: 'Consolas, "Cascadia Mono", monospace',
      fontSize: 13,
      cursorBlink: true,
      scrollback: 5000,
      theme: { background: '#0d1117', foreground: '#e6edf3' },
    });
    const fit = new FitAddon();
    screen.loadAddon(fit);
    screen.open(el);
    fit.fit();
    let gone = false;

    // What the terminal printed before this screen existed, then everything new.
    const early: { bytes: Uint8Array; end: number }[] = [];
    let replayed = false;
    const un = listen<{ id: string; data: string; end: number }>('kivo:term', ({ payload }) => {
      if (payload.id !== term.id) return;
      const bytes = fromBase64(payload.data);
      if (replayed) screen.write(bytes);
      else early.push({ bytes, end: payload.end });
    });
    termAttach(token, term.id)
      .then((all) => {
        if (gone) return;
        if (all.data) screen.write(fromBase64(all.data));
        replayed = true;
        // Of what arrived while the replay was loading, write only what the replay did not hold yet.
        early.filter((c) => c.end > all.end).forEach((c) => screen.write(c.bytes));
        early.length = 0;
        void termResize(token, term.id, screen.cols, screen.rows).catch(() => undefined);
      })
      .catch((e) => screen.write(`\r\n${String(e)}\r\n`));

    const typing = screen.onData((data) => {
      onKey?.();
      void termWrite(token, term.id, data).catch(() => undefined);
    });
    const observer = new ResizeObserver(() => {
      try {
        fit.fit();
        void termResize(token, term.id, screen.cols, screen.rows).catch(() => undefined);
      } catch {
        /* the window is closing */
      }
    });
    observer.observe(el);
    screen.focus();

    return () => {
      gone = true;
      observer.disconnect();
      typing.dispose();
      void un.then((f) => f());
      screen.dispose();
    };
  }, [token, term.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // The padding sits outside the measured box, or the terminal is sized taller than the room it has.
  return (
    <div className="h-full w-full bg-[#0d1117] rounded-md p-2" aria-label={`Terminal ${term.title}`}>
      <div ref={host} className="h-full w-full overflow-hidden" />
    </div>
  );
}

export default function TerminalModal({ token, providers, startFor, onClose, onRefreshProviders, startWith }: {
  token: string;
  providers: ProviderInfo[];
  /** The model and effort a terminal of this assistant starts on. */
  startFor: (provider: ProviderId) => { model: string; effort: string };
  onClose: () => void;
  onRefreshProviders: () => void;
  startWith?: { provider: ProviderId; mode: TermInfo['mode'] };
}) {
  const [terms, setTerms] = useState<TermInfo[]>([]);
  const [active, setActive] = useState('');
  const [remote, setRemote] = useState(false);
  const [busy, setBusy] = useState(false);
  const started = useRef(false);

  const reload = () =>
    termList(token)
      .then((list) => {
        setTerms(list);
        setActive((cur) => (list.some((t) => t.id === cur) ? cur : list[0]?.id ?? ''));
      })
      .catch((e) => toast.error(String(e)));

  const open = async (provider: ProviderId, mode: TermInfo['mode']) => {
    setBusy(true);
    try {
      const t = await termOpen(token, provider, mode, 100, 30, remote && provider === 'claude', startFor(provider));
      setTerms((l) => [...l, t]);
      setActive(t.id);
    } catch (e) {
      toast.error('Terminal gagal dibuka', String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void reload().then(() => {
      if (startWith && !started.current) {
        started.current = true;
        void open(startWith.provider, startWith.mode);
      }
    });
    const un = listen('kivo:term-exit', () => {
      void reload();
      onRefreshProviders();
    });
    // While a setup terminal is open the sign-in finishes in the browser: pick it up without asking.
    const timer = setInterval(onRefreshProviders, 5000);
    return () => {
      void un.then((f) => f());
      clearInterval(timer);
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const close = async (id: string) => {
    await termClose(token, id).catch(() => undefined);
    void reload();
    onRefreshProviders();
  };

  const current = terms.find((t) => t.id === active);

  return (
    <Modal
      title="Terminal CLI"
      subtitle="CLI asli berjalan di sini tanpa jendela terpisah. Semua perintahnya tersedia, termasuk /remote-control"
      onClose={onClose}
      size="6xl"
      footer={<Button size="sm" onClick={onClose}>Tutup jendela (terminal tetap berjalan)</Button>}
    >
      <div className="space-y-3">
        <div className="grid gap-2 sm:grid-cols-3">
          {PROVIDER_IDS.map((id) => {
            const p = providers.find((x) => x.id === id);
            const ready = !!p?.installed && p.signed_in;
            return (
              <div key={id} className="rounded-lg border border-line p-3 space-y-2">
                <p className="text-sm font-semibold text-heading">{PROVIDERS[id].name}</p>
                <p className="text-xs text-dim">{!p ? 'Memeriksa...' : !p.installed ? 'Belum terpasang' : !p.signed_in ? 'Belum masuk' : p.account ?? 'Tersambung'}</p>
                <div className="flex flex-wrap gap-1.5">
                  {ready && (
                    <Button size="sm" disabled={busy} onClick={() => open(id, 'cli')}>
                      <Play size={13} aria-hidden="true" /> Buka
                    </Button>
                  )}
                  {p && !p.installed && (
                    <Button size="sm" disabled={busy} onClick={() => open(id, 'setup')}>
                      <Download size={13} aria-hidden="true" /> Pasang dan masuk
                    </Button>
                  )}
                  {p?.installed && !p.signed_in && (
                    <Button size="sm" disabled={busy} onClick={() => open(id, 'login')}>
                      <LogIn size={13} aria-hidden="true" /> Masuk
                    </Button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
        <label className="flex items-center gap-2 text-xs text-body cursor-pointer w-fit">
          <input type="checkbox" className="accent-primary" checked={remote} onChange={(e) => setRemote(e.target.checked)} />
          Claude Code dengan Remote Control (bisa dikendalikan dari ponsel atau claude.ai)
        </label>

        {terms.length > 0 && (
          <div className="flex flex-wrap gap-1" role="tablist" aria-label="Terminal yang berjalan">
            {terms.map((t) => (
              <span key={t.id} className={`inline-flex items-center rounded-md border ${t.id === active ? 'border-primary bg-primary-soft' : 'border-line'}`}>
                <button
                  type="button"
                  role="tab"
                  aria-selected={t.id === active}
                  onClick={() => setActive(t.id)}
                  className="h-8 px-3 text-xs font-semibold text-heading cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary rounded-l-md"
                >
                  {t.title}{t.alive ? '' : ' (selesai)'}
                </button>
                <button
                  type="button"
                  aria-label={`Hentikan ${t.title}`}
                  onClick={() => close(t.id)}
                  className="h-8 px-2 text-dim hover:text-danger cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary rounded-r-md"
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </span>
            ))}
          </div>
        )}

        <div className="h-[max(14rem,calc(100dvh-30rem))]">
          {current ? (
            <Screen key={current.id} token={token} term={current} />
          ) : (
            <div className="h-full flex items-center justify-center rounded-md border border-dashed border-line text-xs text-dim text-center px-6">
              Belum ada terminal. Tekan Buka pada asisten yang sudah masuk, atau Pasang dan masuk untuk yang belum terpasang.
            </div>
          )}
        </div>
        <p className="text-[11px] text-dim">
          Ini CLI penuh tanpa batasan chat biasa: ia bisa menjalankan perintah di PC ini sesuai izin yang Anda berikan di dalamnya. Hanya pemilik yang melihat menu ini.
          Perubahan lewat alat toko Kivo tetap meminta persetujuan, tetapi perintah di terminal ini bisa mengubah data langsung.
        </p>
      </div>
    </Modal>
  );
}
