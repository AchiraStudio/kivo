import { useState, useEffect, useRef } from 'react';
import {
  Sun,
  Moon,
  Cloud,
  CloudOff,
  RefreshCw,
  ZoomIn,
  ZoomOut,
  Radio,
  QrCode,
  ArrowUpCircle,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  MoreHorizontal,
  AppWindow,
  LayoutGrid,
  Minus,
  Square,
  Copy,
  X,
} from 'lucide-react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useTheme } from '../ThemeProvider';
import { useSyncStore } from '../../store/SyncStore';
import { useZoomStore } from '../../store/ZoomStore';
import { useUpdaterStore } from '../../store/UpdaterStore';
import { getLanPeers, getSettings, LanPeer } from '../../lib/api';
import { listen } from '../../lib/events';
import { isDesktopTauri } from '../../lib/runtime';
import { openPageWindow, arrangeKivoWindows } from '../../lib/windowManager';
import KivoLogo from '../common/KivoLogo';

interface TopbarProps {
  activeMenu: string;
  setActiveMenu?: (menu: string) => void;
  onOpenAIChat?: () => void;
  onOpenHostQr?: () => void;
  isSidebarCollapsed?: boolean;
  onToggleSidebar?: () => void;
}

const PAGE_TITLES: Record<string, string> = {
  dashboard: 'Ringkasan',
  pos: 'Kasir',
  inventory: 'Inventaris',
  purchasing: 'Pembelian',
  customers: 'Pelanggan',
  reports: 'Laporan',
  settings: 'Pengaturan',
};

const iconBtn =
  'w-7 h-7 flex items-center justify-center rounded-md text-dim hover:text-heading hover:bg-muted transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

export default function Topbar({
  activeMenu,
  onOpenAIChat,
  onOpenHostQr,
  isSidebarCollapsed = false,
  onToggleSidebar,
}: TopbarProps) {
  const { theme, setTheme } = useTheme();
  const { status, lastSyncTime } = useSyncStore();
  const { zoom, zoomIn, zoomOut, reset } = useZoomStore();
  const { updateInfo, openModal } = useUpdaterStore();
  const [lanPeerCount, setLanPeerCount] = useState(0);
  const [companyName, setCompanyName] = useState('Kivo');
  const [isMaximized, setIsMaximized] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    getSettings()
      .then((settings) => {
        const co = settings.find((s) => s.key === 'company_name');
        if (co?.value) setCompanyName(co.value);
      })
      .catch(() => {});

    getLanPeers().then((p) => setLanPeerCount(p.length)).catch(() => {});
    let unlistenLan: (() => void) | undefined;
    listen<LanPeer[]>('kivo:lan_peers_updated', (e) => {
      setLanPeerCount(e.payload.length);
    }).then((u) => {
      unlistenLan = u;
    });

    let unlistenResize: (() => void) | undefined;
    if (isDesktopTauri()) {
      try {
        const win = getCurrentWindow();
        win.isMaximized().then(setIsMaximized).catch(() => {});
        win
          .onResized(async () => {
            const max = await win.isMaximized();
            setIsMaximized(max);
          })
          .then((fn) => {
            unlistenResize = fn;
          })
          .catch(() => {});
      } catch {}
    }

    return () => {
      if (unlistenLan) unlistenLan();
      if (unlistenResize) unlistenResize();
    };
  }, []);

  // Close the more-menu on outside click or Escape.
  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) setMenuOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMenuOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [menuOpen]);

  const title = PAGE_TITLES[activeMenu] ?? activeMenu.replace(/-/g, ' ');

  const minimize = () => {
    if (isDesktopTauri()) getCurrentWindow().minimize();
  };
  const toggleMax = () => {
    if (isDesktopTauri()) (isMaximized ? getCurrentWindow().unmaximize() : getCurrentWindow().maximize());
  };
  const close = () => {
    if (isDesktopTauri()) getCurrentWindow().close();
  };

  const verLabel = updateInfo?.has_update
    ? updateInfo.latest_version.startsWith('v')
      ? updateInfo.latest_version
      : `v${updateInfo.latest_version}`
    : null;

  const syncIcon =
    status === 'connected' ? (
      <Cloud size={14} strokeWidth={1.75} className="text-success" />
    ) : status === 'connecting' ? (
      <RefreshCw size={14} strokeWidth={1.75} className="text-warning animate-spin" />
    ) : (
      <CloudOff size={14} strokeWidth={1.75} className="text-dim" />
    );
  const syncTitle =
    status === 'connected'
      ? lastSyncTime
        ? `Online (${lastSyncTime.toLocaleTimeString('id-ID')})`
        : 'Online'
      : status === 'connecting'
      ? 'Menyinkronkan...'
      : 'Mode lokal';

  const menuItem =
    'w-full flex items-center gap-2 px-2.5 h-8 rounded-md text-xs text-body hover:bg-muted hover:text-heading transition-colors cursor-pointer text-left';

  return (
    <header
      data-tauri-drag-region
      className="hidden md:flex h-11 bg-sidebar border-b border-sidebar-line items-center justify-between shrink-0 select-none z-30"
    >
      {/* Left: brand, sidebar toggle, page title */}
      <div data-tauri-drag-region className="flex items-center h-full min-w-0 pl-3 gap-2">
        <KivoLogo size={20} />
        <span className="text-xs font-bold text-heading truncate max-w-[160px]">{companyName}</span>

        {onToggleSidebar && (
          <button
            type="button"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={onToggleSidebar}
            title={isSidebarCollapsed ? 'Buka sidebar (Ctrl+B)' : 'Kecilkan sidebar (Ctrl+B)'}
            aria-label={isSidebarCollapsed ? 'Buka sidebar' : 'Kecilkan sidebar'}
            className={`${iconBtn} ml-1`}
          >
            {isSidebarCollapsed ? (
              <PanelLeftOpen size={15} strokeWidth={1.75} />
            ) : (
              <PanelLeftClose size={15} strokeWidth={1.75} />
            )}
          </button>
        )}

        <h2 data-tauri-drag-region className="text-xs font-semibold text-body truncate">
          {title}
        </h2>
      </div>

      {/* Draggable spacer */}
      <div data-tauri-drag-region className="flex-1 h-full min-w-4" />

      {/* Right: a few primary actions, a menu for the rest, then window controls */}
      <div className="flex items-center h-full shrink-0">
        <div onMouseDown={(e) => e.stopPropagation()} className="flex items-center gap-1.5 pr-2.5">
          {verLabel && (
            <button
              type="button"
              onClick={openModal}
              className="inline-flex items-center gap-1 h-7 px-2 bg-primary-soft hover:bg-primary/15 text-primary border border-primary/25 rounded-md text-[11px] font-semibold transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
              title={`Update ${verLabel}`}
            >
              <ArrowUpCircle size={13} strokeWidth={1.75} />
              <span>{verLabel}</span>
            </button>
          )}

          <span className="w-7 h-7 flex items-center justify-center" title={syncTitle} aria-label={syncTitle}>
            {syncIcon}
          </span>

          {onOpenAIChat && (
            <button
              type="button"
              onClick={onOpenAIChat}
              aria-label="Buka Kivo AI"
              title="Kivo AI"
              className="inline-flex items-center gap-1.5 h-7 px-2 bg-card hover:bg-muted text-heading border border-line hover:border-line-strong rounded-md font-semibold text-xs transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
            >
              <MessageSquare size={13} strokeWidth={1.75} className="text-primary" aria-hidden="true" />
              <span>AI</span>
            </button>
          )}

          {/* More: view, window and network actions */}
          <div ref={menuRef} className="relative">
            <button
              type="button"
              onClick={() => setMenuOpen((o) => !o)}
              aria-label="Menu lainnya"
              aria-expanded={menuOpen}
              title="Lainnya"
              className={iconBtn}
            >
              <MoreHorizontal size={16} strokeWidth={1.75} />
            </button>

            {menuOpen && (
              <div
                role="menu"
                className="absolute right-0 top-full mt-1.5 w-60 bg-card border border-line rounded-lg shadow-lg p-1.5 z-50"
              >
                {isDesktopTauri() && (
                  <>
                    <p className="px-2.5 pt-1 pb-1 text-[10px] font-semibold uppercase tracking-wide text-dim">Jendela</p>
                    <button
                      type="button"
                      role="menuitem"
                      className={menuItem}
                      onClick={() => {
                        setMenuOpen(false);
                        openPageWindow(activeMenu, title).catch((e) => console.error('Gagal membuka jendela:', e));
                      }}
                    >
                      <AppWindow size={14} strokeWidth={1.75} /> Buka halaman ini di jendela baru
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      className={menuItem}
                      onClick={() => {
                        setMenuOpen(false);
                        arrangeKivoWindows().catch((e) => console.error('Gagal menyusun jendela:', e));
                      }}
                    >
                      <LayoutGrid size={14} strokeWidth={1.75} /> Susun semua jendela
                    </button>
                    <div className="h-px bg-line my-1.5" />
                  </>
                )}

                <p className="px-2.5 pt-1 pb-1 text-[10px] font-semibold uppercase tracking-wide text-dim">Tampilan</p>
                <div className="flex items-center justify-between px-2 h-8">
                  <span className="text-xs text-body">Zoom</span>
                  <div className="flex items-center bg-muted/60 border border-line rounded-md p-0.5">
                    <button type="button" onClick={zoomOut} aria-label="Perkecil tampilan" className="text-dim hover:text-heading p-0.5 rounded hover:bg-card cursor-pointer">
                      <ZoomOut size={13} strokeWidth={1.75} />
                    </button>
                    <button type="button" onClick={reset} aria-label="Reset zoom" className="text-[11px] font-semibold text-dim hover:text-heading px-1.5 rounded hover:bg-card font-mono tnum cursor-pointer">
                      {zoom}%
                    </button>
                    <button type="button" onClick={zoomIn} aria-label="Perbesar tampilan" className="text-dim hover:text-heading p-0.5 rounded hover:bg-card cursor-pointer">
                      <ZoomIn size={13} strokeWidth={1.75} />
                    </button>
                  </div>
                </div>
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
                >
                  {theme === 'dark' ? <Sun size={14} strokeWidth={1.75} /> : <Moon size={14} strokeWidth={1.75} />}
                  {theme === 'dark' ? 'Mode terang' : 'Mode gelap'}
                </button>

                <div className="h-px bg-line my-1.5" />
                <p className="px-2.5 pt-1 pb-1 text-[10px] font-semibold uppercase tracking-wide text-dim">Jaringan</p>
                <div className="flex items-center gap-2 px-2.5 h-8 text-xs text-body">
                  <Radio size={14} strokeWidth={1.75} className={lanPeerCount > 1 ? 'text-success' : 'text-dim'} />
                  <span className="tnum">{lanPeerCount} perangkat LAN</span>
                </div>
                {onOpenHostQr && (
                  <button
                    type="button"
                    role="menuitem"
                    className={menuItem}
                    onClick={() => {
                      setMenuOpen(false);
                      onOpenHostQr();
                    }}
                  >
                    <QrCode size={14} strokeWidth={1.75} /> QR akses HP (online)
                  </button>
                )}
              </div>
            )}
          </div>
        </div>

        {/* Native Window Controls (Desktop Tauri only) */}
        {isDesktopTauri() && (
          <div className="flex items-center h-full border-l border-line">
            <button
              type="button"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={minimize}
              aria-label="Perkecil jendela"
              className="h-full w-10 flex items-center justify-center text-dim hover:text-heading hover:bg-muted transition-colors cursor-pointer"
              title="Perkecil"
            >
              <Minus size={13} strokeWidth={1.75} />
            </button>
            <button
              type="button"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={toggleMax}
              aria-label={isMaximized ? 'Pulihkan jendela' : 'Perbesar jendela'}
              className="h-full w-10 flex items-center justify-center text-dim hover:text-heading hover:bg-muted transition-colors cursor-pointer"
              title={isMaximized ? 'Pulihkan' : 'Perbesar'}
            >
              {isMaximized ? <Copy size={11} strokeWidth={1.75} /> : <Square size={11} strokeWidth={1.75} />}
            </button>
            <button
              type="button"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={close}
              aria-label="Tutup aplikasi"
              className="h-full w-10 flex items-center justify-center text-dim hover:bg-danger hover:text-white transition-colors cursor-pointer"
              title="Tutup"
            >
              <X size={13} strokeWidth={1.75} />
            </button>
          </div>
        )}
      </div>
    </header>
  );
}
