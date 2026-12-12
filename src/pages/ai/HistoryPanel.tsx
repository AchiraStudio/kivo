// Right column of the AI window: past chats, newest first, laid out like a chat list.
import { useState } from 'react';
import { Loader2, Pencil, Trash2 } from 'lucide-react';
import { PROVIDERS, ProviderId, SessionSummary } from '../../lib/agent';

interface Props {
  sessions: SessionSummary[];
  activeId: string | null;
  searching: boolean;
  /** The list has not come back from the backend yet. */
  loading: boolean;
  onOpen: (id: string) => void;
  onRename: (id: string, title: string) => void;
  onDelete: (s: SessionSummary) => void;
}

// Initials stand in for a logo: the real marks belong to Anthropic, OpenAI and Google.
const INITIALS: Record<ProviderId, string> = { claude: 'CC', codex: 'CX', agy: 'AG' };

function when(iso: string) {
  const date = new Date(iso);
  const days = Math.floor((new Date().setHours(0, 0, 0, 0) - new Date(iso).setHours(0, 0, 0, 0)) / 86400000);
  if (days <= 0) return date.toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' });
  if (days === 1) return 'Kemarin';
  return date.toLocaleDateString('id-ID', { day: 'numeric', month: 'short' });
}

export default function HistoryPanel(props: Props) {
  const [renaming, setRenaming] = useState<{ id: string; title: string } | null>(null);

  const finishRename = () => {
    if (renaming?.title.trim()) props.onRename(renaming.id, renaming.title);
    setRenaming(null);
  };

  return (
    <aside className="w-72 shrink-0 flex flex-col min-h-0 border-l border-line bg-card" aria-label="Riwayat chat">
      <h2 className="px-4 pt-3 pb-2 text-xs font-semibold text-dim">
        Riwayat{!props.loading && ` (${props.sessions.length})`}
      </h2>

      <div className="flex-1 min-h-0 overflow-y-auto custom-scrollbar pb-2">
        {props.loading && (
          <p className="flex items-center gap-2 px-4 py-2 text-xs text-dim" role="status">
            <Loader2 size={13} className="motion-safe:animate-spin" aria-hidden="true" /> Memuat riwayat...
          </p>
        )}
        {!props.loading && props.sessions.length === 0 && (
          <p className="px-4 py-2 text-xs text-dim">
            {props.searching ? 'Tidak ada chat yang cocok.' : 'Chat Anda akan tersimpan di sini.'}
          </p>
        )}

        {props.sessions.map((s) => (
          <div key={s.id} className={`group relative ${props.activeId === s.id ? 'bg-primary-soft' : 'hover:bg-muted'}`}>
            {renaming?.id === s.id ? (
              <input
                autoFocus
                value={renaming.title}
                aria-label="Nama chat"
                onChange={(e) => setRenaming({ id: s.id, title: e.target.value })}
                onBlur={finishRename}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') finishRename();
                  if (e.key === 'Escape') setRenaming(null);
                }}
                className="w-[calc(100%-1.5rem)] mx-3 my-2.5 h-9 bg-input border border-primary rounded-md px-2.5 text-sm text-heading outline-none"
              />
            ) : (
              <>
                <button
                  type="button"
                  onClick={() => props.onOpen(s.id)}
                  aria-current={props.activeId === s.id ? 'true' : undefined}
                  className="w-full flex items-center gap-3 text-left px-4 py-2.5 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary"
                >
                  <span
                    className="w-10 h-10 shrink-0 rounded-full bg-muted-hover text-heading text-xs font-bold flex items-center justify-center"
                    title={PROVIDERS[s.provider].name}
                  >
                    {INITIALS[s.provider]}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="flex items-baseline gap-2">
                      <span className="flex-1 min-w-0 truncate text-sm font-semibold text-heading">{s.title}</span>
                      <span className="shrink-0 text-[11px] text-dim tnum">{when(s.updated_at)}</span>
                    </span>
                    <span className="flex items-center gap-1.5 mt-0.5 text-xs text-dim">
                      {s.running && <Loader2 size={11} className="shrink-0 motion-safe:animate-spin text-primary" aria-label="Sedang bekerja" />}
                      <span className="truncate">{s.running ? 'Sedang menjawab' : s.preview || 'Belum ada jawaban'}</span>
                    </span>
                  </span>
                </button>
                <div className="absolute right-2 top-2 hidden group-hover:flex group-focus-within:flex gap-0.5 bg-card border border-line rounded-md p-0.5 shadow-sm">
                  <button type="button" className="p-1 rounded text-dim hover:text-heading cursor-pointer" aria-label={`Ganti nama ${s.title}`} onClick={() => setRenaming({ id: s.id, title: s.title })}>
                    <Pencil size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="p-1 rounded text-dim hover:text-danger cursor-pointer" aria-label={`Hapus ${s.title}`} onClick={() => props.onDelete(s)}>
                    <Trash2 size={13} aria-hidden="true" />
                  </button>
                </div>
              </>
            )}
          </div>
        ))}
      </div>
    </aside>
  );
}
