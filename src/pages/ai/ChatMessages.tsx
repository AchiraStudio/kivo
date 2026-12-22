// The conversation: your messages in a bubble on the right, the assistant's as plain text.
// While an answer is coming, a status line says what it is doing; its arrow lists the tools used.
// A report the assistant files for the developers gets its own card.
import { useEffect, useRef, useState } from 'react';
import { AlertCircle, Ban, Check, ChevronDown, Copy, Database, Flag, Globe, ImageOff, Loader2, Paperclip, RotateCcw, Terminal, X } from 'lucide-react';
import Markdown from '../../components/ai/Markdown';
import Modal from '../../components/ui/Modal';
import { toast } from '../../components/ui/Toast';
import { getImage, type Message, type Part } from '../../lib/agent';

type ToolPart = Extract<Part, { type: 'tool' }>;
type ImagePart = Extract<Part, { type: 'image' }>;
type Phase = 'waiting' | 'thinking' | 'analyzing' | 'writing';

const WEB_TOOLS = ['WebSearch', 'web_search', 'search_web'];
const PAGE_TOOLS = ['WebFetch', 'read_url_content'];
const REPORT_TOOL = 'mcp__kivo__report_issue';

const focusRing = 'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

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
export const typedText = (parts: Part[]) =>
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

const Spinner = ({ label }: { label?: string }) => (
  <Loader2 size={12} className="shrink-0 motion-safe:animate-spin text-primary" aria-label={label} aria-hidden={label ? undefined : true} />
);

function ToolRow({ part }: { part: ToolPart }) {
  const { icon: Icon, label } = describeTool(part.name);
  return (
    <li className="flex items-center gap-2 text-xs min-w-0 py-1.5">
      <Icon size={13} strokeWidth={1.75} className="shrink-0 text-dim" aria-hidden="true" />
      <span className="shrink-0 font-medium text-body">{label}</span>
      <span className="truncate min-w-0 text-dim" title={part.detail}>{part.detail}</span>
      <span className="ml-auto shrink-0 pl-2">
        {part.status === 'running' ? (
          <Spinner label="Berjalan" />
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
    (p): p is ToolPart =>
      p.type === 'tool' && p.name !== REPORT_TOOL && !(p.name === 'read_file' && p.status !== 'error' && /antigravity-cli[\\/]+mcp[\\/]/.test(p.detail)),
  );
  const seconds = useElapsed(message.at, running);
  if (!running && tools.length === 0) return null;

  const current = tools.filter((t) => t.status === 'running').pop();
  const failed = tools.filter((t) => t.status === 'error').length;
  const denied = tools.filter((t) => t.status === 'denied').length;
  const extra = [failed ? `${failed} gagal` : '', denied ? `${denied} ditolak` : ''].filter(Boolean).join(', ');
  const count = tools.length ? `${tools.length} langkah` : '';

  return (
    <div>
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={tools.length > 0 ? open : undefined}
        disabled={tools.length === 0}
        className={`inline-flex max-w-full items-center gap-2 h-7 px-3 rounded-full bg-muted text-xs text-dim cursor-pointer disabled:cursor-default enabled:hover:bg-muted-hover ${focusRing}`}
      >
        {running ? <Spinner /> : <Check size={12} className={failed ? 'text-warning' : 'text-success'} aria-hidden="true" />}
        <span role="status" aria-live="polite" className="font-semibold text-heading whitespace-nowrap">
          {running ? PHASE_LABEL[phaseOf(message.parts)] : count}
        </span>
        {running && current && <span className="truncate min-w-0">{describeTool(current.name).label}</span>}
        {running && seconds !== null && seconds > 0 && <span className="tnum whitespace-nowrap" aria-hidden="true">{seconds} dtk</span>}
        {running && count && <span className="whitespace-nowrap">{count}</span>}
        {!running && extra && <span className="whitespace-nowrap">{extra}</span>}
        {tools.length > 0 && (
          <ChevronDown size={13} aria-hidden="true" className={`shrink-0 transition-transform motion-reduce:transition-none ${open ? 'rotate-180' : ''}`} />
        )}
      </button>
      {open && tools.length > 0 && (
        <ul className="mt-1.5 divide-y divide-line border-y border-line px-1" aria-label="Langkah yang dikerjakan">
          {tools.map((t) => (
            <ToolRow key={t.id} part={t} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** The report's title. Chats saved before 2.0 kept the whole call as JSON, possibly cut short. */
function reportTitle(detail: string): string {
  if (!detail.startsWith('{')) return detail;
  return /"title"\s*:\s*"((?:[^"\\]|\\.)*)/.exec(detail)?.[1] ?? '';
}

/** A report the assistant filed for the people who make Kivo. */
function ReportCard({ part, onOpen }: { part: ToolPart; onOpen?: () => void }) {
  const failed = part.status === 'error' || part.status === 'denied';
  return (
    <div className="flex items-center gap-3 max-w-md rounded-xl bg-muted px-3 py-2.5">
      <span className={`w-8 h-8 shrink-0 flex items-center justify-center rounded-full ${failed ? 'bg-danger-soft text-danger' : 'bg-card text-primary'}`}>
        {part.status === 'running' ? <Spinner /> : <Flag size={14} strokeWidth={1.75} aria-hidden="true" />}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[11px] text-dim" role="status">
          {part.status === 'running' ? 'Mencatat laporan...' : failed ? 'Laporan gagal dicatat' : 'Dilaporkan untuk pengembang'}
        </span>
        <span className="block text-xs font-semibold text-heading truncate" title={reportTitle(part.detail)}>
          {reportTitle(part.detail) || 'Laporan'}
        </span>
      </span>
      {onOpen && part.status === 'done' && (
        <button type="button" onClick={onOpen} className={`shrink-0 h-8 px-3 rounded-full text-xs font-bold text-primary-text hover:bg-card cursor-pointer ${focusRing}`}>
          Lihat
        </button>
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
  if (!src) return <span className="block h-24 w-32 rounded-md bg-muted" aria-label="Memuat gambar" role="img" />;
  return (
    <>
      <button
        type="button"
        onClick={() => setLarge(true)}
        aria-label={`Perbesar gambar ${part.name}`}
        className={`block rounded-md overflow-hidden cursor-zoom-in ${focusRing}`}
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
        className={`max-w-[80%] text-center text-xs rounded-xl px-3.5 py-1.5 select-text ${
          tone === 'error' ? 'bg-danger-soft text-danger-text' : 'bg-muted text-dim'
        }`}
      >
        {children}
      </p>
    </div>
  );
}

interface AnswerProps {
  message: Message;
  running: boolean;
  onReport: () => void;
  onOpenReports?: () => void;
  /** Only on the newest answer: put your message back in the box to send it again. */
  onRetry?: () => void;
}

const action = `flex items-center gap-1 h-7 px-2.5 rounded-full text-xs font-semibold text-dim hover:text-heading hover:bg-muted cursor-pointer ${focusRing}`;

function Answer({ message, running, onReport, onOpenReports, onRetry }: AnswerProps) {
  const text = message.parts.flatMap((p) => (p.type === 'text' ? [p.text] : [])).join('\n\n');
  const errors = message.parts.filter((p): p is Extract<Part, { type: 'error' }> => p.type === 'error');
  const reports = message.parts.filter((p): p is ToolPart => p.type === 'tool' && p.name === REPORT_TOOL);

  return (
    <div className="min-w-0 space-y-2.5 text-heading select-text">
      <Activity message={message} running={running} />
      {message.parts.map((p, n) => (p.type === 'text' && p.text.trim() ? <Markdown key={n} text={p.text} /> : null))}
      {reports.map((p) => (
        <ReportCard key={p.id} part={p} onOpen={onOpenReports} />
      ))}
      {errors.map((p, n) => (
        <div key={n} className="flex gap-2 items-start text-[13px] bg-danger-soft text-danger-text rounded-xl px-3.5 py-2.5">
          <AlertCircle size={14} className="shrink-0 mt-px" aria-hidden="true" />
          <span className="whitespace-pre-wrap break-words min-w-0">{p.text}</span>
        </div>
      ))}
      {!running && (
        <div className="flex flex-wrap items-center gap-0.5 -ml-2.5 select-none">
          {text && (
            <button
              type="button"
              className={action}
              onClick={() => {
                navigator.clipboard.writeText(text);
                toast.success('Jawaban disalin');
              }}
            >
              <Copy size={12} aria-hidden="true" /> Salin
            </button>
          )}
          {onRetry && errors.length > 0 && (
            <button type="button" className={action} onClick={onRetry} title="Taruh pesan tadi di kotak pesan lagi">
              <RotateCcw size={12} aria-hidden="true" /> Coba lagi
            </button>
          )}
          <button type="button" className={action} onClick={onReport} title="Laporkan jawaban ini ke pengembang Kivo">
            <Flag size={12} aria-hidden="true" /> Laporkan
          </button>
          <span className="ml-1 text-[11px] text-dim tnum">{clock(message.at)}</span>
        </div>
      )}
    </div>
  );
}

interface Props {
  sessionId: string;
  messages: Message[];
  running: boolean;
  /** The answer at this position is wrong or broken. */
  onReport: (index: number) => void;
  /** Only when this user may read reports. */
  onOpenReports?: () => void;
  onRetry: (text: string) => void;
}

export default function ChatMessages({ sessionId, messages, running, onReport, onOpenReports, onRetry }: Props) {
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
        <div className="max-w-3xl mx-auto px-4 py-5 space-y-4 text-[15px]">
          {messages.map((m, i) => {
            const day = dayLabel(m.at);
            const separator = day && day !== shownDay ? day : '';
            if (day) shownDay = day;
            const live = running && i === lastIndex;
            // Retrying only brings the text back, so it is not offered for a message that had attachments.
            const before = messages[i - 1];
            const asked = before?.role === 'user' && !before.parts.some((p) => p.type === 'image' || p.type === 'file') ? typedText(before.parts) : '';
            return (
              <div key={i}>
                {separator && (
                  <p className="flex items-center gap-3 pb-4 text-[11px] font-semibold text-dim before:flex-1 before:border-t before:border-line after:flex-1 after:border-t after:border-line">
                    {separator}
                  </p>
                )}
                {m.compact ? (
                  live ? (
                    <Notice>
                      <span className="inline-flex items-center gap-2"><Spinner /> Meringkas percakapan agar konteks muat kembali</span>
                    </Notice>
                  ) : (
                    m.parts.map((p, n) =>
                      p.type === 'notice' ? <Notice key={n}>{p.text}</Notice> : p.type === 'error' ? <Notice key={n} tone="error">{p.text}</Notice> : null,
                    )
                  )
                ) : m.role === 'user' ? (
                  <div className="flex justify-end">
                    <div className="max-w-[80%] min-w-0 bg-primary-soft text-heading rounded-[20px] rounded-br-md px-4 py-2.5 leading-relaxed select-text" title={clock(m.at)}>
                      {m.parts.some((p) => p.type === 'image') && (
                        <div className="flex flex-wrap gap-1.5 mb-1.5">
                          {m.parts.map((p, n) => (p.type === 'image' ? <Picture key={n} sessionId={sessionId} part={p} /> : null))}
                        </div>
                      )}
                      {m.parts.some((p) => p.type === 'file') && (
                        <div className="flex flex-wrap gap-1.5 mb-1.5">
                          {m.parts.map((p, n) =>
                            p.type === 'file' ? (
                              <span key={n} className="flex items-center gap-1.5 h-8 px-2.5 rounded-lg bg-card text-xs font-medium text-heading">
                                <Paperclip size={12} aria-hidden="true" /> <span className="max-w-48 truncate">{p.name}</span>
                              </span>
                            ) : null,
                          )}
                        </div>
                      )}
                      <p className="whitespace-pre-wrap break-words text-heading">{typedText(m.parts)}</p>
                    </div>
                  </div>
                ) : (
                  <Answer
                    message={m}
                    running={live}
                    onReport={() => onReport(i)}
                    onOpenReports={onOpenReports}
                    onRetry={i === lastIndex && asked ? () => onRetry(asked) : undefined}
                  />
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
          className={`absolute bottom-3 left-1/2 -translate-x-1/2 flex items-center gap-1.5 h-9 px-4 rounded-full bg-elevated border border-line shadow-md text-xs font-semibold text-heading cursor-pointer hover:bg-muted ${focusRing}`}
        >
          <ChevronDown size={14} aria-hidden="true" /> {running ? 'Lihat jawaban terbaru' : 'Ke pesan terbaru'}
        </button>
      )}
    </div>
  );
}
