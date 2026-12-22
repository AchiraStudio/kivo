// Multi-window support (desktop only). Each page can be popped out into its own Tauri webview
// window that loads the same app with `?page=<menu id>`. Windows share the same backend and
// localStorage (login), so a pop-out is just another view of the app.
import {
  WebviewWindow,
  getAllWebviewWindows,
  getCurrentWebviewWindow,
} from '@tauri-apps/api/webviewWindow';
import { currentMonitor, PhysicalPosition, PhysicalSize } from '@tauri-apps/api/window';
import { isDesktopTauri } from './runtime';

export const MAIN_WINDOW_LABEL = 'main';
export const PAGE_WINDOW_PREFIX = 'page-';
const LOCK_KEY_PREFIX = 'kivo-window-lock:';

/** The page a pop-out window shows, or null for the main window. */
export function getPopoutPage(): string | null {
  return new URLSearchParams(window.location.search).get('page');
}

export function pageWindowLabel(page: string): string {
  return `${PAGE_WINDOW_PREFIX}${page}`;
}

export function isKivoWindowLabel(label: string): boolean {
  return label === MAIN_WINDOW_LABEL || label.startsWith(PAGE_WINDOW_PREFIX);
}

// Lock state lives in localStorage so the main window can skip locked windows when arranging.
export function setWindowLockedFlag(label: string, locked: boolean): void {
  const key = LOCK_KEY_PREFIX + label;
  if (locked) localStorage.setItem(key, '1');
  else localStorage.removeItem(key);
}

export function isWindowLockedFlag(label: string): boolean {
  return localStorage.getItem(LOCK_KEY_PREFIX + label) === '1';
}

/**
 * Opens `page` in its own window. If that page already has a window, that window is focused
 * instead, so one page never runs twice (the POS cart, for example, is per-window state).
 */
export async function openPageWindow(page: string, title: string): Promise<void> {
  if (!isDesktopTauri()) return;
  const label = pageWindowLabel(page);
  const existing = await WebviewWindow.getByLabel(label);
  if (existing) {
    await existing.unminimize();
    await existing.setFocus();
    return;
  }

  const win = new WebviewWindow(label, {
    url: `index.html?page=${encodeURIComponent(page)}`,
    title: `Kivo: ${title}`,
    // The chat accepts dropped pictures and files; the window would otherwise swallow the drop.
    dragDropEnabled: page !== 'ai',
    // The AI window has a chat list beside the conversation, so it starts wider.
    width: page === 'ai' ? 1280 : 1100,
    height: page === 'ai' ? 820 : 720,
    minWidth: 640,
    minHeight: 420,
    decorations: false,
    center: true,
  });

  await new Promise<void>((resolve, reject) => {
    win.once('tauri://created', () => resolve());
    win.once('tauri://error', (e) => reject(e.payload));
  });
}

/** All open Kivo windows: the main window plus every pop-out. */
export async function listKivoWindows(): Promise<WebviewWindow[]> {
  if (!isDesktopTauri()) return [];
  const all = await getAllWebviewWindows();
  return all.filter((w) => isKivoWindowLabel(w.label));
}

/**
 * Tiles every unlocked Kivo window in a grid on the monitor the caller is on.
 * Locked windows are left where they are.
 */
export async function arrangeKivoWindows(): Promise<{ arranged: number; skippedLocked: number }> {
  if (!isDesktopTauri()) return { arranged: 0, skippedLocked: 0 };
  const monitor = await currentMonitor();
  if (!monitor) return { arranged: 0, skippedLocked: 0 };

  const windows = await listKivoWindows();
  const movable = windows.filter((w) => !isWindowLockedFlag(w.label));
  const skippedLocked = windows.length - movable.length;
  const n = movable.length;
  if (n === 0) return { arranged: 0, skippedLocked };

  const cols = Math.ceil(Math.sqrt(n));
  const rows = Math.ceil(n / cols);
  const { x, y } = monitor.workArea.position;
  const { width, height } = monitor.workArea.size;
  const cellW = Math.floor(width / cols);
  const cellH = Math.floor(height / rows);

  for (let i = 0; i < n; i++) {
    const w = movable[i];
    const row = Math.floor(i / cols);
    const col = i % cols;
    await w.unminimize();
    await w.unmaximize();
    await w.setSize(new PhysicalSize(cellW, cellH));
    await w.setPosition(new PhysicalPosition(x + col * cellW, y + row * cellH));
  }
  return { arranged: n, skippedLocked };
}

/** Snaps the calling window to the left or right half of its monitor, or maximizes it. */
export async function snapCurrentWindow(side: 'left' | 'right' | 'full'): Promise<void> {
  if (!isDesktopTauri()) return;
  const win = getCurrentWebviewWindow();
  await win.unmaximize();
  if (side === 'full') {
    await win.maximize();
    return;
  }
  const monitor = await currentMonitor();
  if (!monitor) return;
  const { x, y } = monitor.workArea.position;
  const { width, height } = monitor.workArea.size;
  const half = Math.floor(width / 2);
  const isLeft = side === 'left';
  await win.setSize(new PhysicalSize(isLeft ? half : width - half, height));
  await win.setPosition(new PhysicalPosition(isLeft ? x : x + half, y));
}

export async function focusWindow(label: string): Promise<void> {
  const win = await WebviewWindow.getByLabel(label);
  if (!win) return;
  await win.unminimize();
  await win.setFocus();
}
