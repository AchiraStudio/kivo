import { useEffect, useRef, useState, type ReactNode } from 'react';
import { getCurrentWebviewWindow, WebviewWindow } from '@tauri-apps/api/webviewWindow';
import { PhysicalPosition } from '@tauri-apps/api/window';
import { Pin, PinOff, Lock, Unlock, PanelLeft, PanelRight, Layers, Minus, Square, Copy, X } from 'lucide-react';
import {
  listKivoWindows,
  focusWindow,
  snapCurrentWindow,
  setWindowLockedFlag,
} from '../../lib/windowManager';
import KivoLogo from '../common/KivoLogo';

interface PopoutBarProps {
  title: string;
  /** Replaces the plain title, so a page can put its own header in this one bar. */
  children?: ReactNode;
  /** Page buttons placed just before the window controls. */
  actions?: ReactNode;
}

const btn =
  'h-full w-8 flex items-center justify-center text-dim hover:text-heading hover:bg-muted transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

/**
 * Window bar for a page that lives in its own window. Drag region is dropped while locked,
 * so the window can't be moved by its title bar.
 */
export default function PopoutBar({ title, children, actions }: PopoutBarProps) {
  const [floating, setFloating] = useState(false);
  const [locked, setLocked] = useState(false);
  const [isMaximized, setIsMaximized] = useState(false);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [windows, setWindows] = useState<{ label: string; title: string }[]>([]);
  const switcherRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const win = getCurrentWebviewWindow();
    win.isMaximized().then(setIsMaximized).catch(() => {});
    let unlistenResize: (() => void) | undefined;
    win.onResized(async () => setIsMaximized(await win.isMaximized()))
      .then((fn) => { unlistenResize = fn; })
      .catch(() => {});
    return () => {
      unlistenResize?.();
      setWindowLockedFlag(win.label, false);
    };
  }, []);

  // Lock: pin the window to its current spot and stop it from being resized.
  // If something still moves it (e.g. Windows snap), it is moved back to the anchor.
  useEffect(() => {
    if (!locked) return;
    const win = getCurrentWebviewWindow();
    const state: { anchor: PhysicalPosition | null; unlisten?: () => void; cancelled: boolean } = {
      anchor: null,
      cancelled: false,
    };

    (async () => {
      state.anchor = await win.outerPosition();
      await win.setResizable(false);
      const un = await win.onMoved(async ({ payload }) => {
        const a = state.anchor;
        if (!a) return;
        if (payload.x !== a.x || payload.y !== a.y) {
          await win.setPosition(a);
        }
      });
      if (state.cancelled) un();
      else state.unlisten = un;
    })().catch(() => {});

    return () => {
      state.cancelled = true;
      state.unlisten?.();
      win.setResizable(true).catch(() => {});
    };
  }, [locked]);

  useEffect(() => {
    setWindowLockedFlag(getCurrentWebviewWindow().label, locked);
  }, [locked]);

  // Switcher list: refresh each time it opens.
  useEffect(() => {
    if (!switcherOpen) return;
    listKivoWindows()
      .then(async (wins) => {
        const rows = await Promise.all(
          wins.map(async (w: WebviewWindow) => ({ label: w.label, title: (await w.title()) || w.label })),
        );
        setWindows(rows);
      })
      .catch(() => setWindows([]));
    const onDown = (e: MouseEvent) => {
      if (switcherRef.current && !switcherRef.current.contains(e.target as Node)) setSwitcherOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [switcherOpen]);

  const toggleFloat = async () => {
    const next = !floating;
    await getCurrentWebviewWindow().setAlwaysOnTop(next);
    setFloating(next);
  };

  const close = () => getCurrentWebviewWindow().close();
  const minimize = () => getCurrentWebviewWindow().minimize();
  const toggleMax = () => {
    const win = getCurrentWebviewWindow();
    isMaximized ? win.unmaximize() : win.maximize();
  };

  return (
    <div
      data-tauri-drag-region={locked ? undefined : ''}
      className="h-9 shrink-0 w-full bg-sidebar border-b border-sidebar-line text-body select-none flex items-center justify-between z-30"
    >
      <div data-tauri-drag-region={locked ? undefined : ''} className="flex items-center gap-2 h-full pl-3 min-w-0 flex-1">
        <KivoLogo size={16} />
        {children ?? <span className="text-xs font-semibold text-heading truncate">{title}</span>}
        {locked && <Lock size={11} strokeWidth={1.75} className="text-dim shrink-0" aria-label="Terkunci" />}
      </div>

      <div className="flex items-center h-full shrink-0">
        {actions}
        {actions && <div className="h-4 w-px bg-line mx-1" />}
        <button type="button" className={btn} onClick={toggleFloat} title={floating ? 'Lepas dari atas' : 'Selalu di atas'} aria-label="Selalu di atas" aria-pressed={floating}>
          {floating ? <PinOff size={13} strokeWidth={1.75} /> : <Pin size={13} strokeWidth={1.75} />}
        </button>
        <button type="button" className={btn} onClick={() => setLocked((v) => !v)} title={locked ? 'Buka kunci posisi' : 'Kunci posisi & ukuran'} aria-label="Kunci posisi" aria-pressed={locked}>
          {locked ? <Lock size={13} strokeWidth={1.75} /> : <Unlock size={13} strokeWidth={1.75} />}
        </button>
        <button type="button" className={btn} disabled={locked} onClick={() => snapCurrentWindow('left')} title="Sisi kiri layar" aria-label="Sisi kiri layar">
          <PanelLeft size={13} strokeWidth={1.75} />
        </button>
        <button type="button" className={btn} disabled={locked} onClick={() => snapCurrentWindow('right')} title="Sisi kanan layar" aria-label="Sisi kanan layar">
          <PanelRight size={13} strokeWidth={1.75} />
        </button>

        <div ref={switcherRef} className="relative h-full">
          <button type="button" className={btn} onClick={() => setSwitcherOpen((o) => !o)} title="Pindah jendela" aria-label="Pindah jendela" aria-expanded={switcherOpen}>
            <Layers size={13} strokeWidth={1.75} />
          </button>
          {switcherOpen && (
            <div className="absolute right-0 top-full mt-1 w-56 bg-card border border-line rounded-lg shadow-lg p-1 z-50">
              {windows.length === 0 && <p className="px-2.5 py-2 text-xs text-dim">Tidak ada jendela</p>}
              {windows.map((w) => (
                <button
                  key={w.label}
                  type="button"
                  onClick={() => { setSwitcherOpen(false); focusWindow(w.label); }}
                  className="w-full text-left px-2.5 h-8 rounded-md text-xs text-body hover:bg-muted hover:text-heading truncate cursor-pointer"
                >
                  {w.title}
                </button>
              ))}
            </div>
          )}
        </div>

        <div className="h-4 w-px bg-line mx-1" />

        <button type="button" className={btn} onClick={minimize} title="Perkecil" aria-label="Perkecil jendela">
          <Minus size={13} strokeWidth={1.75} />
        </button>
        <button type="button" className={btn} onClick={toggleMax} title={isMaximized ? 'Pulihkan' : 'Perbesar'} aria-label={isMaximized ? 'Pulihkan jendela' : 'Perbesar jendela'}>
          {isMaximized ? <Copy size={11} strokeWidth={1.75} /> : <Square size={11} strokeWidth={1.75} />}
        </button>
        <button type="button" className={`${btn} hover:bg-danger hover:text-white`} onClick={close} title="Tutup jendela ini" aria-label="Tutup jendela ini">
          <X size={13} strokeWidth={1.75} />
        </button>
      </div>
    </div>
  );
}
