// How full the conversation is, and when it gets summarized on its own.
import { useEffect, useRef, useState } from 'react';
import { Check } from 'lucide-react';
import { DEFAULT_COMPACT_AT } from '../../lib/agent';

interface Props {
  /** Tokens in the open chat, or null for a chat that has not started. */
  tokens: number | null;
  /** 0 means automatic summarizing is off. */
  compactAt: number;
  onCompactAt: (tokens: number) => void;
  /** Summarize this chat now. Only offered when there is something to summarize. */
  onCompactNow?: () => void;
  busy: boolean;
}

export const short = (n: number) => (n >= 1_000_000 ? `${(n / 1_000_000).toFixed(1)}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));

export default function ContextMeter({ tokens, compactAt, onCompactAt, onCompactNow, busy }: Props) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState(String(Math.round((compactAt || DEFAULT_COMPACT_AT) / 1000)));
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    document.addEventListener('mousedown', away);
    document.addEventListener('keydown', esc);
    return () => {
      document.removeEventListener('mousedown', away);
      document.removeEventListener('keydown', esc);
    };
  }, [open]);

  const enabled = compactAt > 0;
  const share = enabled && tokens ? Math.min(1, tokens / compactAt) : 0;
  const close = share >= 0.8;
  const thousands = Number(text);
  const valid = Number.isInteger(thousands) && thousands >= 20 && thousands <= 2000;

  return (
    <div ref={root} className="relative">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-label={`Konteks ${short(tokens ?? 0)}${enabled ? ` dari ${short(compactAt)} token` : ', ringkas otomatis mati'}`}
        title={enabled ? 'Konteks chat. Diringkas otomatis saat penuh.' : 'Konteks chat. Ringkas otomatis mati.'}
        className="flex items-center gap-2 h-8 px-2.5 rounded-full text-xs text-body hover:text-heading hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
      >
        <span className="w-8 h-1.5 rounded-sm bg-muted-hover overflow-hidden" aria-hidden="true">
          <span className={`block h-full ${close ? 'bg-warning' : 'bg-primary'}`} style={{ width: `${Math.max(share, tokens ? 0.03 : 0) * 100}%` }} />
        </span>
        <span className="tnum whitespace-nowrap">{tokens ? short(tokens) : tokens === null ? '0' : '-'}</span>
      </button>

      {open && (
        <div role="dialog" aria-label="Ringkas otomatis" className="absolute bottom-full right-0 mb-2 w-72 bg-elevated border border-line rounded-xl shadow-lg p-3.5 z-30 space-y-3">
          <p className="text-xs text-body">
            Saat percakapan mencapai batas ini, AI meringkasnya dulu lalu lanjut di percakapan baru. Isi chat di layar tetap utuh.
          </p>
          <label className="flex items-center gap-2 text-sm text-heading cursor-pointer">
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e) => onCompactAt(e.target.checked ? (valid ? thousands * 1000 : DEFAULT_COMPACT_AT) : 0)}
              className="accent-primary w-4 h-4"
            />
            Ringkas otomatis
          </label>
          <div>
            <label htmlFor="compact-at" className="block text-xs font-semibold text-heading mb-1">Batas konteks (ribu token)</label>
            <div className="flex items-center gap-2">
              <input
                id="compact-at"
                inputMode="numeric"
                value={text}
                disabled={!enabled}
                onChange={(e) => setText(e.target.value.replace(/\D/g, '').slice(0, 4))}
                onBlur={() => valid && enabled && onCompactAt(thousands * 1000)}
                onKeyDown={(e) => e.key === 'Enter' && valid && onCompactAt(thousands * 1000)}
                className="w-24 h-8 bg-input border border-line rounded-md px-2 text-sm text-heading tnum outline-none focus:border-primary disabled:opacity-50"
              />
              <span className="text-xs text-dim">k token</span>
              <button
                type="button"
                disabled={!enabled}
                onClick={() => {
                  setText(String(DEFAULT_COMPACT_AT / 1000));
                  onCompactAt(DEFAULT_COMPACT_AT);
                }}
                className="ml-auto text-xs font-semibold text-primary-text hover:underline cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
              >
                Kembali ke 400k
              </button>
            </div>
            {!valid && enabled && <p className="mt-1 text-xs text-danger-text">Isi antara 20 dan 2000.</p>}
          </div>
          {onCompactNow && (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setOpen(false);
                onCompactNow();
              }}
              className="w-full flex items-center justify-center gap-1.5 h-8 rounded-md border border-line text-xs font-semibold text-heading hover:bg-muted cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
            >
              <Check size={13} aria-hidden="true" /> Ringkas chat ini sekarang
            </button>
          )}
        </div>
      )}
    </div>
  );
}
