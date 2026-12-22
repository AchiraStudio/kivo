// The message box: text, attached files, and the controls under it.
import { useRef, useState, type ClipboardEvent, type DragEvent, type ReactNode, type RefObject } from 'react';
import { Globe, Loader2, Paperclip, SendHorizontal, Square, SquareSlash, X } from 'lucide-react';
import { toast } from '../../components/ui/Toast';
import { fetchImage } from '../../lib/agent';
import { formatSize, isImage, looksLikeImageLink, MAX_FILES, MAX_IMAGES, prepareFile, prepareImage } from '../../lib/images';

/** A picture (sent as a picture) or any other file (kept on disk; the assistant opens it by path). */
export interface Attachment { name: string; image?: { mime: string; data: string }; file?: { data: string; size: number } }

interface Props {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  draft: string;
  onDraft: (text: string) => void;
  attachments: Attachment[];
  onAttachments: (a: Attachment[]) => void;
  ready: boolean;
  canSend: boolean;
  sending: boolean;
  running: boolean;
  onSend: () => void;
  onStop: () => void;
  onCommands: () => void;
  web: boolean;
  onToggleWeb: () => void;
  /** Assistant, model and effort pickers. */
  pickers: ReactNode;
  /** Context size and automatic summarizing. */
  meter: ReactNode;
}

const iconButton =
  'h-8 w-8 shrink-0 flex items-center justify-center rounded-full text-dim hover:text-heading hover:bg-muted cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

export default function Composer(props: Props) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(0);
  const [dragging, setDragging] = useState(false);
  const pictures = props.attachments.filter((a) => a.image).length;

  /** Pictures and files of any kind from the picker, a paste or a drop. */
  const addFiles = async (files: File[]) => {
    const added: Attachment[] = [];
    setBusy((n) => n + 1);
    try {
      for (const file of files) {
        try {
          if (isImage(file)) {
            if (pictures + added.filter((a) => a.image).length >= MAX_IMAGES) {
              toast.error(`Maksimal ${MAX_IMAGES} gambar per pesan`);
              continue;
            }
            const name = !file.name || /^image\.\w+$/i.test(file.name) ? `gambar-${Date.now() % 100000}.${file.type.split('/')[1] === 'jpeg' ? 'jpg' : file.type.split('/')[1]}` : file.name;
            const { mime, data } = await prepareImage(file, name);
            added.push({ name, image: { mime, data } });
            continue;
          }
          if (props.attachments.length + added.length - pictures - added.filter((a) => a.image).length >= MAX_FILES) {
            toast.error(`Maksimal ${MAX_FILES} file per pesan`);
            continue;
          }
          const { name, data } = await prepareFile(file);
          added.push({ name, file: { data, size: file.size } });
        } catch (e) {
          toast.error(e instanceof Error ? e.message : String(e));
        }
      }
    } finally {
      setBusy((n) => n - 1);
    }
    if (added.length) props.onAttachments([...props.attachments, ...added]);
    if (fileRef.current) fileRef.current.value = '';
  };

  const addLink = async (url: string, fallback: () => void) => {
    setBusy((n) => n + 1);
    try {
      const image = await fetchImage(url);
      if (pictures >= MAX_IMAGES) {
        toast.error(`Maksimal ${MAX_IMAGES} gambar per pesan`);
        return;
      }
      props.onAttachments([...props.attachments, { name: image.name, image: { mime: image.mime, data: image.data } }]);
    } catch {
      fallback(); // not a picture after all: it stays an ordinary link in the message
    } finally {
      setBusy((n) => n - 1);
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const files = Array.from(e.clipboardData.files);
    if (files.length > 0) {
      e.preventDefault();
      void addFiles(files);
      return;
    }
    const text = e.clipboardData.getData('text/plain').trim();
    if (looksLikeImageLink(text)) {
      e.preventDefault();
      const area = e.currentTarget;
      const [from, to] = [area.selectionStart, area.selectionEnd];
      void addLink(text, () => props.onDraft(props.draft.slice(0, from) + text + props.draft.slice(to)));
    }
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setDragging(false);
    if (e.dataTransfer.files.length > 0) void addFiles(Array.from(e.dataTransfer.files));
  };

  return (
    <div
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes('Files')) {
          e.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={onDrop}
      className={`rounded-[22px] border bg-input shadow-[0_10px_30px_-22px_rgb(0_0_0/0.45)] focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20 ${dragging ? 'border-primary bg-primary-soft' : 'border-line'}`}
    >
      {(props.attachments.length > 0 || busy > 0) && (
        <div className="flex flex-wrap gap-1.5 px-4 pt-3">
          {props.attachments.map((a, i) => (
            <span key={`${a.name}-${i}`} className="flex items-center gap-1.5 h-9 pl-1.5 pr-1 rounded-lg bg-muted text-xs font-medium text-heading">
              {a.image ? (
                <img src={`data:${a.image.mime};base64,${a.image.data}`} alt={`Pratinjau ${a.name}`} width={28} height={28} className="w-7 h-7 rounded object-cover" />
              ) : (
                <Paperclip size={12} aria-hidden="true" className="ml-1" />
              )}
              <span className="max-w-48 truncate">{a.name}</span>
              {a.file && <span className="text-dim tnum">{formatSize(a.file.size)}</span>}
              <button
                type="button"
                aria-label={`Buang ${a.name}`}
                onClick={() => props.onAttachments(props.attachments.filter((_, n) => n !== i))}
                className="p-1 rounded text-dim hover:text-danger cursor-pointer"
              >
                <X size={12} aria-hidden="true" />
              </button>
            </span>
          ))}
          {busy > 0 && (
            <span className="flex items-center gap-1.5 h-9 px-2.5 rounded-lg bg-muted text-xs text-dim" role="status">
              <Loader2 size={12} className="motion-safe:animate-spin" aria-hidden="true" /> Menyiapkan lampiran...
            </span>
          )}
        </div>
      )}

      <textarea
        ref={props.inputRef}
        value={props.draft}
        onChange={(e) => props.onDraft(e.target.value)}
        onPaste={onPaste}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            props.onSend();
          }
        }}
        rows={Math.min(8, Math.max(1, props.draft.split('\n').length))}
        placeholder={props.ready ? 'Tulis pesan, tempel gambar, atau ketik / untuk perintah' : 'Hubungkan asisten untuk mulai'}
        aria-label="Pesan"
        className="block w-full resize-none bg-transparent px-4 pt-3.5 pb-1.5 text-[15px] text-heading placeholder:text-dim outline-none custom-scrollbar"
      />

      <div className="flex flex-wrap items-center gap-1.5 px-2 pb-2">
        <input ref={fileRef} type="file" multiple hidden onChange={(e) => void addFiles(Array.from(e.target.files ?? []))} />
        <button
          type="button"
          aria-label="Lampirkan gambar atau file"
          title="Lampirkan file apa saja: gambar, PDF, Excel, Word, teks, dan lainnya. Bisa juga ditempel (Ctrl+V) atau diseret ke sini."
          disabled={!props.ready}
          onClick={() => fileRef.current?.click()}
          className={iconButton}
        >
          <Paperclip size={16} aria-hidden="true" />
        </button>
        <button type="button" className={iconButton} onClick={props.onCommands} aria-label="Perintah" title="Perintah">
          <SquareSlash size={16} aria-hidden="true" />
        </button>
        <button
          type="button"
          onClick={props.onToggleWeb}
          aria-pressed={props.web}
          title={props.web ? 'AI boleh mencari di internet. Klik untuk mematikan.' : 'AI tidak memakai internet. Klik untuk menyalakan.'}
          className={`h-8 flex items-center gap-1.5 px-3 rounded-full text-xs font-semibold cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${
            props.web ? 'text-primary-text bg-primary-soft' : 'text-dim hover:text-heading hover:bg-muted'
          }`}
        >
          <Globe size={14} aria-hidden="true" /> {props.web ? 'Web' : 'Web mati'}
        </button>
        {props.pickers}
        {/* Kept together so they stay at the right edge when the pickers wrap. */}
        <div className="ml-auto flex items-center gap-1.5">
        {props.meter}
        {props.running ? (
          <button type="button" onClick={props.onStop} className="flex items-center gap-1.5 h-9 px-4 rounded-full bg-muted text-xs font-bold text-heading cursor-pointer hover:bg-muted-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary">
            <Square size={11} fill="currentColor" aria-hidden="true" /> Hentikan
          </button>
        ) : (
          <button
            type="button"
            onClick={props.onSend}
            disabled={!props.canSend}
            aria-label="Kirim pesan"
            title="Kirim (Enter)"
            className="w-9 h-9 shrink-0 flex items-center justify-center rounded-full bg-primary text-white hover:bg-primary-hover cursor-pointer disabled:bg-muted disabled:text-dim disabled:cursor-not-allowed focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary focus-visible:ring-offset-2 focus-visible:ring-offset-card"
          >
            {props.sending ? <Loader2 size={15} className="motion-safe:animate-spin" aria-hidden="true" /> : <SendHorizontal size={15} aria-hidden="true" />}
          </button>
        )}
        </div>
      </div>
    </div>
  );
}
