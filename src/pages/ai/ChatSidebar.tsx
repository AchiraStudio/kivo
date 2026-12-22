// The one side column of the AI window: new chat, search and past chats.
import { useState, type RefObject } from 'react';
import { Loader2, Pencil, Plus, Search, Trash2 } from 'lucide-react';
import { PROVIDERS, ProviderId, SessionSummary } from '../../lib/agent';

interface Props {
  sessions: SessionSummary[];
  activeId: string | null;
  /** The list has not come back from the backend yet. */
  loading: boolean;
  search: string;
  onSearch: (s: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  onNewChat: () => void;
  onOpen: (id: string) => void;
  onRename: (id: string, title: string) => void;
  onDelete: (s: SessionSummary) => void;
}

// Initials stand in for a logo: the real marks belong to Anthropic, OpenAI and Google.
const INITIALS: Record<ProviderId, string> = { claude: 'CC', codex: 'CX', agy: 'AG' };

function groupOf(iso: string): string {
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(iso).setHours(0, 0, 0, 0)) / 86400000);
  if (days <= 0) return 'Hari ini';
  if (days === 1) return 'Kemarin';
  return days < 7 ? '7 hari terakhir' : 'Lebih lama';
}

const when = (iso: string) => new Date(iso).toLocaleString('id-ID', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

export default function ChatSidebar(props: Props) {
  const [renaming, setRenaming] = useState<{ id: string; title: string } | null>(null);

  const finishRename = () => {
    if (renaming?.title.trim()) props.onRename(renaming.id, renaming.title);
    setRenaming(null);
  };

  let shownGroup = '';

  return (
    <aside className="w-60 lg:w-64 shrink-0 flex flex-col min-h-0 border-r border-line" aria-label="Riwayat chat">
      <div className="p-2.5 space-y-2">
        <button
          type="button"
          onClick={props.onNewChat}
          className="w-full flex items-center justify-center gap-1.5 h-10 rounded-full bg-primary text-white text-[13px] font-bold cursor-pointer hover:bg-primary-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary focus-visible:ring-offset-2 focus-visible:ring-offset-card"
        >
          <Plus size={15} strokeWidth={2.5} aria-hidden="true" /> Chat baru
        </button>
        <label className="flex items-center gap-2 h-9 px-3 rounded-full border border-transparent bg-muted focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20">
          <Search size={13} className="text-dim shrink-0" aria-hidden="true" />
          <input
            ref={props.searchRef}
            value={props.search}
            onChange={(e) => props.onSearch(e.target.value)}
            placeholder="Cari chat"
            aria-label="Cari chat"
            className="flex-1 min-w-0 bg-transparent text-[13px] text-heading placeholder:text-dim outline-none"
          />
          <kbd className="text-[10px] font-semibold text-dim">Ctrl K</kbd>
        </label>
      </div>

      <div className="flex-1 min-h-0 overflow-y-auto custom-scrollbar px-2.5 pb-2.5 border-t border-line pt-1">
        {props.loading && (
          <p className="flex items-center gap-2 px-2 py-2 text-xs text-dim" role="status">
            <Loader2 size={13} className="motion-safe:animate-spin" aria-hidden="true" /> Memuat riwayat...
          </p>
        )}
        {!props.loading && props.sessions.length === 0 && (
          <p className="px-2 py-2 text-xs text-dim">{props.search ? 'Tidak ada chat yang cocok.' : 'Chat Anda akan tersimpan di sini.'}</p>
        )}

        {props.sessions.map((s) => {
          const group = groupOf(s.updated_at);
          const heading = group !== shownGroup ? group : '';
          shownGroup = group;
          const active = props.activeId === s.id;
          return (
            <div key={s.id}>
              {heading && <h2 className="px-2 pt-2 pb-1 text-[11px] font-semibold text-dim">{heading}</h2>}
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
                  className="w-full h-9 bg-input border border-primary rounded-lg px-2.5 text-[13px] text-heading outline-none"
                />
              ) : (
                <div className={`group relative rounded-lg ${active ? 'bg-primary-soft' : 'hover:bg-muted'}`}>
                  <button
                    type="button"
                    onClick={() => props.onOpen(s.id)}
                    aria-current={active ? 'true' : undefined}
                    title={`${s.title}\n${PROVIDERS[s.provider].name}, ${when(s.updated_at)}${s.preview ? `\n${s.preview}` : ''}`}
                    className="w-full flex items-center gap-2 h-9 px-2.5 text-left rounded-lg cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary"
                  >
                    {s.running && <Loader2 size={12} className="shrink-0 motion-safe:animate-spin text-primary" aria-label="Sedang menjawab" />}
                    <span className={`flex-1 min-w-0 truncate text-[13px] text-heading ${active ? 'font-bold' : 'font-medium'}`}>{s.title}</span>
                    <span className="shrink-0 text-[10px] font-semibold text-dim group-hover:invisible group-focus-within:invisible" aria-hidden="true">
                      {INITIALS[s.provider]}
                    </span>
                  </button>
                  <div className="absolute right-1 top-1/2 -translate-y-1/2 hidden group-hover:flex group-focus-within:flex bg-card border border-line rounded-md p-0.5">
                    <button type="button" className="p-1 rounded text-dim hover:text-heading cursor-pointer" aria-label={`Ganti nama ${s.title}`} onClick={() => setRenaming({ id: s.id, title: s.title })}>
                      <Pencil size={12} aria-hidden="true" />
                    </button>
                    <button type="button" className="p-1 rounded text-dim hover:text-danger cursor-pointer" aria-label={`Hapus ${s.title}`} onClick={() => props.onDelete(s)}>
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </aside>
  );
}
