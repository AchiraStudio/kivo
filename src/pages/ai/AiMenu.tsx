// Everything about the AI window that is not the chat itself, behind one button.
import { useEffect, useRef, useState } from 'react';
import { CalendarClock, DownloadCloud, Gauge, Lock, Moon, MoreHorizontal, RefreshCw, SquareSlash, SquareTerminal, Sun, Wrench, type LucideIcon } from 'lucide-react';
import { useTheme } from '../../components/ThemeProvider';

interface Props {
  buttonClass: string;
  onCommands: () => void;
  onTools: () => void;
  onUsage: () => void;
  onRecheck: () => void;
  /** These are only for the owner. */
  onTasks?: () => void;
  onImport?: () => void;
  onTerminal?: () => void;
  onLocks?: () => void;
}

const row =
  'w-full flex items-center gap-2.5 h-9 px-2.5 rounded-lg text-[13px] text-body text-left cursor-pointer hover:bg-muted hover:text-heading focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

export default function AiMenu(props: Props) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const { theme, setTheme } = useTheme();
  const dark = theme === 'dark' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);

  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    document.addEventListener('mousedown', away);
    document.addEventListener('keydown', esc);
    return () => {
      document.removeEventListener('mousedown', away);
      document.removeEventListener('keydown', esc);
    };
  }, [open]);

  const entries: [LucideIcon, string, (() => void) | undefined][] = [
    [SquareSlash, 'Perintah', props.onCommands],
    [Wrench, 'Alat toko', props.onTools],
    [Gauge, 'Pemakaian & limit', props.onUsage],
    [CalendarClock, 'Tugas harian', props.onTasks],
    [DownloadCloud, 'Impor riwayat', props.onImport],
    [SquareTerminal, 'Terminal CLI', props.onTerminal],
    [Lock, 'Bawaan & kunci', props.onLocks],
    [RefreshCw, 'Cek koneksi', props.onRecheck],
    [dark ? Sun : Moon, dark ? 'Mode terang' : 'Mode gelap', () => setTheme(dark ? 'light' : 'dark')],
  ];

  return (
    <div ref={root} className="relative">
      <button type="button" className={props.buttonClass} onClick={() => setOpen((v) => !v)} aria-expanded={open} aria-label="Menu Kivo AI" title="Menu">
        <MoreHorizontal size={16} strokeWidth={1.75} aria-hidden="true" />
      </button>
      {open && (
        <div className="absolute right-1 top-full mt-1 w-56 bg-elevated border border-line rounded-xl shadow-lg shadow-black/15 dark:shadow-black/45 p-1 z-50">
          {entries.map(([Icon, label, action]) =>
            action ? (
              <button
                key={label}
                type="button"
                className={row}
                onClick={() => {
                  setOpen(false);
                  action();
                }}
              >
                <Icon size={14} strokeWidth={1.75} aria-hidden="true" /> {label}
              </button>
            ) : null,
          )}
        </div>
      )}
    </div>
  );
}
