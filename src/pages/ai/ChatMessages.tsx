// The conversation: your messages on the right, the assistant's on the left, like a chat app.
// While an answer is coming, a status line says what it is doing; its arrow lists the tools used.
import { useEffect, useRef, useState } from 'react';
import { AlertCircle, Ban, Check, ChevronDown, Copy, Database, Globe, ImageOff, Loader2, Paperclip, Terminal, X } from 'lucide-react';
import Markdown from '../../components/ai/Markdown';
import Modal from '../../components/ui/Modal';
import { toast } from '../../components/ui/Toast';
import { getImage, type Message, type Part } from '../../lib/agent';

type ToolPart = Extract<Part, { type: 'tool' }>;
type ImagePart = Extract<Part, { type: 'image' }>;
type Phase = 'waiting' | 'thinking' | 'analyzing' | 'writing';

const WEB_TOOLS = ['WebSearch', 'web_search', 'search_web'];
const PAGE_TOOLS = ['WebFetch', 'read_url_content'];

// Database = store data, Globe = the internet, Terminal = everything else the assistant runs.
function describeTool(name: string) {
  if (name.startsWith('mcp__kivo__')) {
    return { icon: Database, label: `Data toko: ${name.slice('mcp__kivo__'.length).replace(/_/g, ' ')}` };
  }
  if (WEB_TOOLS.includes(name)) return { icon: Globe, label: 'Mencari di internet' };
  if (PAGE_TOOLS.includes(name)) return { icon: Globe, label: 'Membuka halaman web' };
  return { icon: Terminal, label: name.replace(/^mcp__/, '').replace(/_+/g, ' ') };
}

const PHASE_LABEL: Record<Phase, string> = {
  waiting: 'Menunggu',
  thinking: 'Berpikir',
  analyzing: 'Menganalisis',
  writing: 'Menulis jawaban',
};

/** What the user typed. Chats saved before 1.9.7 also stored the note Kivo adds for the assistant. */
const typedText = (parts: Part[]) =>
  parts.map((p) => (p.type === 'text' ? p.text : '')).join('').split('\n\n(The user attached files from their PC.')[0];

/** What the assistant is doing right now, from what it has produced so far. */
export function phaseOf(parts: Part[]): Phase {
  if (parts.length === 0) return 'waiting';
  if (parts.some((p) => p.type === 'tool' && p.status === 'running')) return 'analyzing';
  return parts.some((p) => p.type === 'text' && p.text.trim()) ? 'writing' : 'thinking';
}

const clock = (iso?: string) => {
  const t = iso ? new Date(iso) : null;
  return t && !isNaN(t.getTime()) ? t.toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' }) : '';
};

function dayLabel(iso?: string): string {
  const t = iso ? new Date(iso) : null;
  if (!t || isNaN(t.getTime())) return '';
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(t).setHours(0, 0, 0, 0)) / 86400000);
  if (days <= 0) return 'Hari ini';
  if (days === 1) return 'Kemarin';
  return t.toLocaleDateString('id-ID', { day: 'numeric', month: 'long', year: 'numeric' });
}

function useElapsed(since: string | undefined, active: boolean): number | null {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [active]);
  const start = since ? Date.parse(since) : NaN;
  return active && !isNaN(start) ? Math.max(0, Math.round((now - start) / 1000)) : null;
}

// Three dots that pulse one after the other. They only mean "still working", so they stop for reduced motion.
function Dots() {
  return (
    <span className="inline-flex items-center gap-0.5" aria-hidden="true">
      {[0, 1, 2].map((i) => (
        <span key={i} className="w-1 h-1 rounded-full bg-primary motion-safe:animate-pulse" style={{ animationDelay: `${i * 200}ms` }} />
      ))}
    </span>
  );
}

function ToolRow({ part }: { part: ToolPart }) {
  const { icon: Icon, label } = describeTool(part.name);
  return (
    <li className="flex items-center gap-2 text-xs min-w-0 py-1">
      <Icon size={13} strokeWidth={1.75} className="shrink-0 text-dim" aria-hidden="true" />
      <span className="shrink-0 font-medium text-body">{label}</span>
      <span className="truncate min-w-0 text-dim" title={part.detail}>{part.detail}</span>
      <span className="ml-auto shrink-0 pl-2">
        {part.status === 'running' ? (
          <Loader2 size={12} className="motion-safe:animate-spin text-primary" aria-label="Berjalan" />
        ) : part.status === 'done' ? (
          <Check size={12} className="text-success" aria-label="Selesai" />
        ) : part.status === 'denied' ? (
          <Ban size={12} className="text-dim" aria-label="Ditolak" />
        ) : (
          <X size={12} className="text-danger" aria-label="Gagal" />
        )}
      </span>
    </li>
  );
}

/** One line of status. Its arrow opens the list of tools and commands the assistant used. */
function Activity({ message, running }: { message: Message; running: boolean }) {
  const [open, setOpen] = useState(false);
  // Chats saved before 1.9.6 also hold Antigravity reading its own tool descriptions: not worth showing.
  const tools = message.parts.filter(
    (p): p is ToolPart => p.type === 'tool' && !(p.name === 'read_file' && p.status !== 'error' && /antigravity-cli[\\/]+mcp[\\/]/.test(p.detail)),
  );
  const seconds = useElapsed(message.at, running);
  if (!running && tools.length === 0) return null;

  const phase = phaseOf(message.parts);
  const current = tools.filter((t) => t.status === 'running').pop();
  const failed = tools.filter((t) => t.status === 'error').length;
  const denied = tools.filter((t) => t.status === 'denied').length;
  const label = running
    ? PHASE_LABEL[phase]
    : failed
      ? `${failed} langkah gagal`
      : denied ? `Selesai, ${denied} ditolak` : 'Selesai';
  const count = tools.length ? `${tools.length} langkah` : '';

  return (
    <div className={tools.length || running ? 'mb-2' : ''}>
      <button
        type="button"
        onClick={() => tools.length > 0 && setOpen((v) => !v)}
        aria-expanded={tools.length > 0 ? open : undefined}
        aria-label={tools.length > 0 ? `${label}. ${open ? 'Sembunyikan' : 'Lihat'} langkah yang dikerjakan` : undefined}
        disabled={tools.length === 0}
        className="w-full flex items-center gap-2 min-h-7 text-left text-xs rounded-md px-1 -mx-1 hover:bg-muted disabled:hover:bg-transparent cursor-pointer disabled:cursor-default focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
      >
        {running ? <Dots /> : <Check size={12} className={failed ? 'text-warning' : 'text-success'} aria-hidden="true" />}
        <span role="status" aria-live="polite" className="font-semibold text-heading">{label}</span>
        {running && current && (
          <span className="truncate min-w-0 text-dim">{describeTool(current.name).label}</span>
        )}
        <span className="ml-auto shrink-0 flex items-center gap-2 text-dim tnum">
          {seconds !== null && seconds > 0 && <span aria-hidden="true">{seconds} dtk</span>}
          {count && <span>{count}</span>}
          {tools.length > 0 && (
            <ChevronDown size={14} aria-hidden="true" className={`transition-transform motion-reduce:transition-none ${open ? 'rotate-180' : ''}`} />
          )}
        </span>
      </button>
      {open && tools.length > 0 && (
        <ul className="mt-1 pl-1 border-t border-line pt-1" aria-label="Langkah yang dikerjakan">
          {tools.map((t) => (
            <ToolRow key={t.id} part={t} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** A picture you attached. Click to see it large. */
function Picture({ sessionId, part }: { sessionId: string; part: ImagePart }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [large, setLarge] = useState(false);

  useEffect(() => {
    let current = true;
    getImage(sessionId, part.file)
      .then((url) => current && setSrc(url))
      .catch(() => current && setFailed(true));
    return () => {
      current = false;
    };
  }, [sessionId, part.file]);

  if (failed) {
    return (
      <span className="flex items-center gap-1.5 h-16 w-28 justify-center rounded-md bg-muted text-[11px] text-dim">
        <ImageOff size={14} aria-hidden="true" /> Gambar hilang
      </span>
    );
  }
  if (!src) return <span className="block h-24 w-32 rounded-md bg-muted motion-safe:animate-pulse" aria-label="Memuat gambar" role="img" />;
  return (
    <>
      <button
        type="button"
        onClick={() => setLarge(true)}
        aria-label={`Perbesar gambar ${part.name}`}
        className="block rounded-md overflow-hidden cursor-zoom-in focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
      >
        <img src={src} alt={part.name} className="max-h-48 max-w-full object-cover" />
      </button>
      {large && (
        <Modal title={part.name} onClose={() => setLarge(false)} size="3xl">
          <img src={src} alt={part.name} className="max-w-full max-h-[70dvh] mx-auto" />
        </Modal>
      )}
    </>
  );
}

function Notice({ children, tone = 'plain' }: { children: React.ReactNode; tone?: 'plain' | 'error' }) {
  return (
    <div className="flex justify-center">
      <p
        className={`max-w-[80%] text-center text-xs rounded-md px-3 py-1.5 border select-text ${
          tone === 'error' ? 'bg-danger-soft text-danger-text border-transparent' : 'bg-card text-dim border-line'
        }`}
      >
        {children}
      </p>
    </div>
  );
}

function AssistantBubble({ message, running }: { message: Message; running: boolean }) {
  const text = message.parts.flatMap((p) => (p.type === 'text' ? [p.text] : [])).join('\n\n');
  const errors = message.parts.filter((p): p is Extract<Part, { type: 'error' }> => p.type === 'error');
  const time = running ? '' : clock(message.at);

  return (
    <div className="flex justify-start group">
      <div className="max-w-[85%] min-w-0 bg-card border border-line rounded-lg rounded-tl-sm px-3 py-2 text-sm text-heading select-text">
        <Activity message={message} running={running} />
        {message.parts.map((p, n) =>
          p.type === 'text' ? <Markdown key={n} text={p.text} /> : null,
        )}
        {errors.map((p, n) => (
          <div key={n} className="flex gap-2 items-start text-xs bg-danger-soft text-danger-text rounded-md px-2.5 py-2 mt-1.5">
            <AlertCircle size={14} className="shrink-0 mt-px" aria-hidden="true" />
            <span className="whitespace-pre-wrap break-words min-w-0">{p.text}</span>
          </div>
        ))}
        {(time || text) && !running && (
          <div className="mt-1 flex items-center justify-end gap-1.5 text-[11px] text-dim tnum">
            {text && (
              <button
                type="button"
                aria-label="Salin jawaban"
                title="Salin jawaban"
                onClick={() => {
                  navigator.clipboard.writeText(text);
                  toast.success('Jawaban disalin');
                }}
                className="p-1 rounded text-dim hover:text-heading hover:bg-muted cursor-pointer opacity-0 group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
              >
                <Copy size={12} aria-hidden="true" />
              </button>
            )}
            {time}
          </div>
        )}
      </div>
    </div>
  );
}

export default function ChatMessages({ sessionId, messages, running }: { sessionId: string; messages: Message[]; running: boolean }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [away, setAway] = useState(false);

  // Follow the answer as it grows, unless the user scrolled up to read something.
  useEffect(() => {
    const el = scrollRef.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [messages]);

  const lastIndex = messages.length - 1;
  let shownDay = '';

  return (
    <div className="flex-1 min-h-0 relative flex flex-col">
      <div
        ref={scrollRef}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          setAway((was) => (was === !stick.current ? was : !stick.current));
        }}
        className="flex-1 min-h-0 overflow-y-auto custom-scrollbar"
      >
        <div className="max-w-3xl mx-auto px-5 py-4 space-y-1.5 text-sm">
          {messages.map((m, i) => {
            const day = dayLabel(m.at);
            const separator = day && day !== shownDay ? day : '';
            if (day) shownDay = day;
            const live = running && i === lastIndex;
            const previous = messages[i - 1];
            const gap = previous && previous.role !== m.role ? 'pt-2' : '';
            return (
              <div key={i} className={gap}>
                {separator && (
                  <div className="flex justify-center py-2">
                    <span className="text-[11px] font-semibold text-dim bg-card border border-line rounded-md px-2.5 py-1">{separator}</span>
                  </div>
                )}
                {m.compact ? (
                  live ? (
                    <Notice>
                      <span className="inline-flex items-center gap-2"><Dots /> Meringkas percakapan agar konteks muat kembali</span>
                    </Notice>
                  ) : (
                    m.parts.map((p, n) =>
                      p.type === 'notice' ? <Notice key={n}>{p.text}</Notice> : p.type === 'error' ? <Notice key={n} tone="error">{p.text}</Notice> : null,
                    )
                  )
                ) : m.role === 'user' ? (
                  <div className="flex justify-end">
                    <div className="max-w-[80%] min-w-0 bg-primary-soft text-heading rounded-lg rounded-tr-sm px-3 py-2 select-text">
                      {m.parts.some((p) => p.type === 'image') && (
                        <div className="flex flex-wrap gap-1.5 mb-1.5">
                          {m.parts.map((p, n) => (p.type === 'image' ? <Picture key={n} sessionId={sessionId} part={p} /> : null))}
                        </div>
                      )}
                      {m.parts.some((p) => p.type === 'file') && (
                        <div className="flex flex-wrap gap-1.5 mb-1.5">
                          {m.parts.map((p, n) =>
                            p.type === 'file' ? (
                              <span key={n} className="flex items-center gap-1.5 h-8 px-2 rounded-md bg-card/70 border border-line text-xs font-medium text-heading">
                                <Paperclip size={12} aria-hidden="true" /> <span className="max-w-48 truncate">{p.name}</span>
                              </span>
                            ) : null,
                          )}
                        </div>
                      )}
                      <p className="whitespace-pre-wrap break-words">{typedText(m.parts)}</p>
                      {clock(m.at) && <p className="mt-0.5 text-right text-[11px] text-dim tnum">{clock(m.at)}</p>}
                    </div>
                  </div>
                ) : (
                  <AssistantBubble message={m} running={live} />
                )}
              </div>
            );
          })}
        </div>
      </div>
      {away && (
        <button
          type="button"
          onClick={() => {
            const el = scrollRef.current;
            if (el) el.scrollTo({ top: el.scrollHeight });
            stick.current = true;
            setAway(false);
          }}
          className="absolute bottom-3 left-1/2 -translate-x-1/2 flex items-center gap-1.5 h-8 px-3 rounded-md bg-card border border-line shadow-md text-xs font-semibold text-heading cursor-pointer hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
        >
          <ChevronDown size={14} aria-hidden="true" /> {running ? 'Lihat jawaban terbaru' : 'Ke pesan terbaru'}
        </button>
      )}
    </div>
  );
}
