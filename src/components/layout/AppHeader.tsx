// The top bar of the desktop layout: brand, current page, status, account and window controls.
// Pages are in the BottomIsland. Phones use MobileAppBar and MobileNav instead.
import { useEffect, useRef, useState } from 'react';
import {
  LogOut, Sun, Moon, Cloud, CloudOff, RefreshCw, ZoomIn, ZoomOut, Radio, QrCode, ArrowUpCircle, MessageSquare,
  AppWindow, LayoutGrid, Bug, AlertTriangle, Server, ChevronDown, Minus, Square, Copy, X,
} from 'lucide-react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useTheme } from '../ThemeProvider';
import { useSyncStore } from '../../store/SyncStore';
import { useZoomStore } from '../../store/ZoomStore';
import { useUpdaterStore } from '../../store/UpdaterStore';
import { useAuthStore } from '../../store/AuthStore';
import {
  getLanPeers, getLanStatus, getSettings, getSyncStatus, logoutUser,
  type LanPeer, type LanSyncProgress, type SyncStatus,
} from '../../lib/api';
import { listen } from '../../lib/events';
import { isDesktopTauri } from '../../lib/runtime';
import { openPageWindow, arrangeKivoWindows } from '../../lib/windowManager';
import KivoLogo from '../common/KivoLogo';
import ConfirmModal from '../ui/ConfirmModal';
import { NAV_PAGES } from './navPages';

interface Props {
  activeMenu: string;
  onOpenAIChat?: () => void;
  onOpenHostQr: () => void;
  onOpenReports: () => void;
  /** Reports still open, shown to the owner. */
  openReports: number;
}

const iconButton =
  'relative h-8 w-8 flex items-center justify-center rounded-lg text-dim hover:text-heading hover:bg-muted transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';
const menuRow =
  'w-full flex items-center gap-2 px-2.5 h-8 rounded-md text-xs text-body hover:bg-muted hover:text-heading transition-colors cursor-pointer text-left';
const windowButton = 'h-full w-10 flex items-center justify-center text-dim transition-colors cursor-pointer';

/** Cloud and LAN transfers in progress, and which main PC this one is connected to. */
function useShellStatus() {
  const [workspace, setWorkspace] = useState<SyncStatus | null>(null);
  const [lanParent, setLanParent] = useState<string | null>(null);
  const [cloud, setCloud] = useState<{ type: 'push' | 'pull'; percent: number } | null>(null);
  const [lan, setLan] = useState<LanSyncProgress | null>(null);

  useEffect(() => {
    getSyncStatus().then(setWorkspace).catch(() => {});

    const checkLan = () => {
      getLanStatus()
        .then((s) => setLanParent(s.role === 'child' && s.paired_parent_ip ? s.paired_parent_name || s.paired_parent_ip : null))
        .catch(() => {});
    };
    checkLan();
    const timer = setInterval(checkLan, 5000);

    let gone = false;
    const unlisten: (() => void)[] = [];
    const keep = (fn: () => void) => (gone ? fn() : unlisten.push(fn));

    const cloudProgress = (type: 'push' | 'pull') => (e: { payload: { percent: number } }) => {
      const percent = Math.round(e.payload.percent);
      setCloud(percent < 100 ? { type, percent } : null);
    };
    listen('kivo:lan_status_updated', checkLan).then(keep);
    listen<{ percent: number }>('sync-push-progress', cloudProgress('push')).then(keep);
    listen<{ percent: number }>('sync-pull-progress', cloudProgress('pull')).then(keep);
    listen<LanSyncProgress>('kivo:lan_sync_progress', ({ payload }) => {
      setLan(payload);
      if (!payload.active && (payload.stage === 'complete' || payload.percent >= 100)) {
        setTimeout(() => setLan((current) => (current?.stage === 'complete' ? null : current)), 4000);
      }
    }).then(keep);

    return () => {
      gone = true;
      clearInterval(timer);
      unlisten.forEach((fn) => fn());
    };
  }, []);

  const lanVisible = lan && (lan.active || lan.stage === 'complete' || lan.stage === 'error') ? lan : null;
  return { workspace, lanParent, cloud, lan: lanVisible };
}

export default function AppHeader({ activeMenu, onOpenAIChat, onOpenHostQr, onOpenReports, openReports }: Props) {
  const { user, token, clearAuth } = useAuthStore();
  const { theme, setTheme } = useTheme();
  const { status, lastSyncTime } = useSyncStore();
  const { zoom, zoomIn, zoomOut, reset } = useZoomStore();
  const { updateInfo, openModal } = useUpdaterStore();
  const { workspace, lanParent, cloud, lan } = useShellStatus();
  const [companyName, setCompanyName] = useState('Kivo');
  const [peers, setPeers] = useState(0);
  const [isMaximized, setIsMaximized] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [confirmLogout, setConfirmLogout] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    getSettings()
      .then((settings) => {
        const name = settings.find((s) => s.key === 'company_name')?.value;
        if (name) setCompanyName(name);
      })
      .catch(() => {});
    getLanPeers().then((p) => setPeers(p.length)).catch(() => {});

    let gone = false;
    const unlisten: (() => void)[] = [];
    const keep = (fn: () => void) => (gone ? fn() : unlisten.push(fn));
    listen<LanPeer[]>('kivo:lan_peers_updated', (e) => setPeers(e.payload.length)).then(keep);
    if (isDesktopTauri()) {
      const win = getCurrentWindow();
      win.isMaximized().then(setIsMaximized).catch(() => {});
      win.onResized(async () => setIsMaximized(await win.isMaximized())).then(keep).catch(() => {});
    }
    return () => {
      gone = true;
      unlisten.forEach((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) setMenuOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setMenuOpen(false);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [menuOpen]);

  const pageTitle = NAV_PAGES.find((p) => p.id === activeMenu)?.label ?? 'Kivo';

  const version = updateInfo?.has_update ? `v${updateInfo.latest_version.replace(/^v/, '')}` : null;
  const syncTitle =
    status === 'connected'
      ? lastSyncTime ? `Online (${lastSyncTime.toLocaleTimeString('id-ID')})` : 'Online'
      : status === 'connecting' ? 'Menyinkronkan...' : 'Mode lokal';
  const role = user?.role?.toLowerCase() === 'owner' ? 'Owner' : user?.role?.toLowerCase() === 'admin' ? 'Admin' : 'Staff';

  const choose = (action: () => void) => () => {
    setMenuOpen(false);
    action();
  };

  return (
    <header
      data-tauri-drag-region
      className="hidden md:flex h-11 items-center gap-2 shrink-0 select-none z-30"
    >
      <div data-tauri-drag-region className="flex items-center gap-2 pl-3.5 min-w-0">
        <KivoLogo size={22} />
        <span data-tauri-drag-region className="text-[13px] font-bold text-heading truncate max-w-[220px]">{companyName}</span>
        <span data-tauri-drag-region className="w-px h-4 bg-line shrink-0" aria-hidden="true" />
        <span data-tauri-drag-region className="text-[13px] font-semibold text-dim truncate">{pageTitle}</span>
      </div>

      <div data-tauri-drag-region className="flex-1 self-stretch min-w-2" />

      <div className="flex items-center gap-1 shrink-0 pr-2">
        {cloud && (
          <span className="flex items-center gap-1 text-[11px] font-semibold text-success tnum" role="status">
            <RefreshCw size={12} className="animate-spin" />
            {cloud.type === 'push' ? 'Sync keluar' : 'Sync masuk'} {cloud.percent}%
          </span>
        )}
        {lan && (
          <span
            role="status"
            title={lan.message}
            className={`flex items-center gap-1 text-[11px] font-semibold tnum ${lan.stage === 'error' ? 'text-danger' : 'text-info'}`}
          >
            {lan.stage === 'error' ? <AlertTriangle size={12} /> : <RefreshCw size={12} className={lan.active ? 'animate-spin' : ''} />}
            LAN {lan.percent}%
          </span>
        )}
        {lanParent && (
          <span title={`Terhubung ke host: ${lanParent}`} className="hidden lg:flex items-center gap-1 h-7 px-2 rounded-lg bg-success-soft text-[11px] font-semibold text-success">
            <Server size={12} />
            <span className="max-w-[90px] truncate">{lanParent}</span>
          </span>
        )}
        {version && (
          <button
            type="button"
            onClick={openModal}
            title={`Update ${version}`}
            className="inline-flex items-center gap-1 h-7 px-2 bg-primary-soft text-primary border border-primary/25 rounded-lg text-[11px] font-semibold cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
          >
            <ArrowUpCircle size={13} strokeWidth={1.75} />
            {version}
          </button>
        )}
        <span className="w-7 h-8 flex items-center justify-center" title={syncTitle} role="img" aria-label={syncTitle}>
          {status === 'connected' ? (
            <Cloud size={15} strokeWidth={1.75} className="text-success" />
          ) : status === 'connecting' ? (
            <RefreshCw size={15} strokeWidth={1.75} className="text-warning animate-spin" />
          ) : (
            <CloudOff size={15} strokeWidth={1.75} className="text-dim" />
          )}
        </span>
        {onOpenAIChat && (
          <button type="button" onClick={onOpenAIChat} aria-label="Buka Kivo AI" title="Kivo AI" className={iconButton}>
            <MessageSquare size={16} strokeWidth={1.75} />
          </button>
        )}
        <button
          type="button"
          onClick={onOpenReports}
          aria-label="Lapor masalah"
          title={openReports ? `Lapor masalah (${openReports} laporan terbuka)` : 'Lapor masalah'}
          className={iconButton}
        >
          <Bug size={16} strokeWidth={1.75} />
          {openReports > 0 && (
            <span className="absolute -top-0.5 -right-0.5 min-w-3.5 h-3.5 px-1 rounded-full bg-primary text-white text-[9px] font-bold leading-[14px] tnum">
              {openReports > 99 ? '99+' : openReports}
            </span>
          )}
        </button>

        <div ref={menuRef} className="relative">
          <button
            type="button"
            onClick={() => setMenuOpen((open) => !open)}
            aria-label="Menu akun"
            aria-expanded={menuOpen}
            className="h-8 flex items-center gap-1 pl-1 pr-1.5 rounded-lg hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
          >
            <span
              className="w-6 h-6 rounded-full flex items-center justify-center text-white font-bold text-[10px]"
              style={{ backgroundColor: user?.avatar_color || '#3f434c' }}
            >
              {user?.name?.slice(0, 2).toUpperCase() || 'U'}
            </span>
            <ChevronDown size={13} className="text-dim" aria-hidden="true" />
          </button>

          {menuOpen && (
            <div className="absolute right-0 top-full mt-1.5 w-60 bg-elevated border border-line rounded-lg shadow-lg shadow-black/15 dark:shadow-black/45 p-1.5 z-50">
              <div className="px-2.5 pt-1 pb-2">
                <p className="text-xs font-bold text-heading truncate">{user?.name}</p>
                <p className="text-[11px] text-dim truncate">
                  {role}
                  {workspace?.workspace_name ? ` · ${workspace.workspace_name} (${workspace.workspace_code})` : ''}
                </p>
              </div>
              <div className="h-px bg-line my-1" />
              {isDesktopTauri() && (
                <>
                  <button
                    type="button"
                    className={menuRow}
                    onClick={choose(() => void openPageWindow(activeMenu, pageTitle).catch((e) => console.error('Gagal membuka jendela:', e)))}
                  >
                    <AppWindow size={14} strokeWidth={1.75} /> Buka halaman ini di jendela baru
                  </button>
                  <button
                    type="button"
                    className={menuRow}
                    onClick={choose(() => void arrangeKivoWindows().catch((e) => console.error('Gagal menyusun jendela:', e)))}
                  >
                    <LayoutGrid size={14} strokeWidth={1.75} /> Susun semua jendela
                  </button>
                </>
              )}
              <button type="button" className={menuRow} onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}>
                {theme === 'dark' ? <Sun size={14} strokeWidth={1.75} /> : <Moon size={14} strokeWidth={1.75} />}
                {theme === 'dark' ? 'Mode terang' : 'Mode gelap'}
              </button>
              <div className="flex items-center justify-between px-2.5 h-8">
                <span className="text-xs text-body">Zoom</span>
                <div className="flex items-center bg-muted border border-line rounded-md p-0.5">
                  <button type="button" onClick={zoomOut} aria-label="Perkecil tampilan" className="text-dim hover:text-heading p-0.5 rounded hover:bg-card cursor-pointer">
                    <ZoomOut size={13} strokeWidth={1.75} />
                  </button>
                  <button type="button" onClick={reset} aria-label="Reset zoom" className="text-[11px] font-semibold text-dim hover:text-heading px-1.5 rounded hover:bg-card tnum cursor-pointer">
                    {zoom}%
                  </button>
                  <button type="button" onClick={zoomIn} aria-label="Perbesar tampilan" className="text-dim hover:text-heading p-0.5 rounded hover:bg-card cursor-pointer">
                    <ZoomIn size={13} strokeWidth={1.75} />
                  </button>
                </div>
              </div>
              <div className="h-px bg-line my-1" />
              <div className="flex items-center gap-2 px-2.5 h-8 text-xs text-body">
                <Radio size={14} strokeWidth={1.75} className={peers > 1 ? 'text-success' : 'text-dim'} />
                <span className="tnum">{peers} perangkat LAN</span>
              </div>
              <button type="button" className={menuRow} onClick={choose(onOpenHostQr)}>
                <QrCode size={14} strokeWidth={1.75} /> QR akses HP (online)
              </button>
              <div className="h-px bg-line my-1" />
              <button type="button" className={`${menuRow} !text-danger`} onClick={choose(() => setConfirmLogout(true))}>
                <LogOut size={14} strokeWidth={1.75} /> Keluar akun
              </button>
            </div>
          )}
        </div>
      </div>

      {isDesktopTauri() && (
        <div className="flex items-center self-stretch shrink-0">
          <button type="button" onClick={() => getCurrentWindow().minimize()} aria-label="Perkecil jendela" title="Perkecil" className={`${windowButton} hover:text-heading hover:bg-muted`}>
            <Minus size={13} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => void (isMaximized ? getCurrentWindow().unmaximize() : getCurrentWindow().maximize())}
            aria-label={isMaximized ? 'Pulihkan jendela' : 'Perbesar jendela'}
            title={isMaximized ? 'Pulihkan' : 'Perbesar'}
            className={`${windowButton} hover:text-heading hover:bg-muted`}
          >
            {isMaximized ? <Copy size={11} strokeWidth={1.75} /> : <Square size={11} strokeWidth={1.75} />}
          </button>
          <button type="button" onClick={() => getCurrentWindow().close()} aria-label="Tutup aplikasi" title="Tutup" className={`${windowButton} hover:bg-danger hover:text-white`}>
            <X size={13} strokeWidth={1.75} />
          </button>
        </div>
      )}

      {confirmLogout && (
        <ConfirmModal
          title="Keluar Akun"
          message={`Keluar dari akun ${user?.name}?`}
          confirmLabel="Keluar"
          cancelLabel="Batal"
          variant="logout"
          onConfirm={async () => {
            if (token) await logoutUser(token);
            clearAuth();
          }}
          onCancel={() => setConfirmLogout(false)}
        />
      )}
    </header>
  );
}
