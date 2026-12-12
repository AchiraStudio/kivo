// Left column of the AI window: search, main actions, which CLI is in use, theme and account.
import type { ReactNode, RefObject } from 'react';
import { CalendarClock, DownloadCloud, SquareTerminal, Flag, Gauge, History, Lock, Moon, Plus, RefreshCw, Search, SquareSlash, Sun, Wrench } from 'lucide-react';
import { useTheme } from '../../components/ThemeProvider';
import { PROVIDER_IDS, PROVIDERS, ProviderId, ProviderInfo, Usage } from '../../lib/agent';
import { UsageSummary } from './Usage';

interface Props {
  providers: ProviderInfo[] | null;
  provider: ProviderId;
  isLocked: (p: ProviderInfo) => boolean;
  onPickProvider: (p: ProviderId) => void;
  search: string;
  onSearch: (s: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  onNewChat: () => void;
  onHistory: () => void;
  onCommands: () => void;
  onTools: () => void;
  onUsage: () => void;
  onReports: () => void;
  /** Only the owner gets this. */
  onTasks?: () => void;
  /** Only the owner gets this. */
  onImport?: () => void;
  /** Only the owner gets this. */
  onTerminal?: () => void;
  usage: Partial<Record<ProviderId, Usage>>;
  /** Only the owner gets this. */
  onLocks?: () => void;
  onRecheck: () => void;
  checking: boolean;
  userName: string;
  userRole: string;
}

const item =
  'w-full flex items-center gap-3 h-9 px-3 rounded-md text-sm font-medium text-body hover:text-heading hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary';

function NavItem({ icon, children, onClick }: { icon: ReactNode; children: ReactNode; onClick: () => void }) {
  return (
    <button type="button" className={item} onClick={onClick}>
      {icon}
      <span className="truncate">{children}</span>
    </button>
  );
}

export default function NavSidebar(props: Props) {
  const { theme, setTheme } = useTheme();
  const dark = theme === 'dark' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);

  return (
    <aside className="w-60 shrink-0 flex flex-col min-h-0 border-r border-line bg-background">
      <div className="px-3 pt-3 pb-2">
        <label className="flex items-center gap-2 h-9 px-3 rounded-md border border-line bg-card focus-within:border-primary focus-within:ring-2 focus-within:ring-primary/20">
          <Search size={15} className="text-dim shrink-0" />
          <input
            ref={props.searchRef}
            value={props.search}
            onChange={(e) => props.onSearch(e.target.value)}
            placeholder="Cari chat"
            aria-label="Cari chat"
            className="flex-1 min-w-0 bg-transparent text-sm text-heading outline-none"
          />
          <kbd className="text-[10px] font-semibold text-dim">Ctrl K</kbd>
        </label>
      </div>

      <nav className="flex-1 min-h-0 overflow-y-auto custom-scrollbar px-3 pb-3 space-y-1">
        <button
          type="button"
          onClick={props.onNewChat}
          className="w-full flex items-center justify-center gap-2 h-10 mb-1 rounded-md bg-primary text-white text-sm font-bold cursor-pointer hover:bg-primary-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary focus-visible:ring-offset-2 focus-visible:ring-offset-background"
        >
          <Plus size={16} strokeWidth={2.5} aria-hidden="true" /> Chat baru
        </button>
        <NavItem icon={<History size={17} />} onClick={props.onHistory}>Riwayat</NavItem>
        <NavItem icon={<SquareSlash size={17} />} onClick={props.onCommands}>Perintah</NavItem>
        <NavItem icon={<Wrench size={17} />} onClick={props.onTools}>Alat toko</NavItem>
        <NavItem icon={<Gauge size={17} />} onClick={props.onUsage}>Pemakaian & limit</NavItem>
        <NavItem icon={<Flag size={17} />} onClick={props.onReports}>Laporan</NavItem>
        {props.onTasks && <NavItem icon={<CalendarClock size={17} />} onClick={props.onTasks}>Tugas harian</NavItem>}
        {props.onImport && <NavItem icon={<DownloadCloud size={17} />} onClick={props.onImport}>Impor riwayat</NavItem>}
        {props.onTerminal && <NavItem icon={<SquareTerminal size={17} />} onClick={props.onTerminal}>Terminal CLI</NavItem>}

        <p className="px-3 pt-4 pb-1 text-xs font-semibold text-dim">Asisten</p>
        {PROVIDER_IDS.map((id) => {
          const p = props.providers?.find((x) => x.id === id);
          const locked = !!p && p.installed && p.signed_in && props.isLocked(p);
          const connected = !!p?.installed && p.signed_in;
          const status = !p ? 'Memeriksa...' : locked ? 'Dikunci pemilik' : !p.installed ? 'Belum terpasang' : !p.signed_in ? 'Belum masuk' : p.account ?? 'Tersambung';
          const active = props.provider === id;
          return (
            <button
              key={id}
              type="button"
              disabled={locked}
              aria-pressed={active}
              onClick={() => props.onPickProvider(id)}
              className={`w-full flex items-center gap-3 px-3 py-2 rounded-md text-left cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${
                active ? 'bg-primary-soft' : 'hover:bg-muted'
              }`}
            >
              <span className={`w-2 h-2 rounded-full shrink-0 ${connected ? 'bg-success' : 'bg-line-strong'}`} />
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-semibold text-heading">{PROVIDERS[id].name}</span>
                <span className="block text-[11px] text-dim truncate" title={status}>{status}</span>
                {connected && <UsageSummary usage={props.usage[id]} />}
              </span>
            </button>
          );
        })}

        <p className="px-3 pt-4 pb-1 text-xs font-semibold text-dim">Pengaturan</p>
        {props.onLocks && <NavItem icon={<Lock size={17} />} onClick={props.onLocks}>Bawaan & kunci</NavItem>}
        <NavItem icon={<RefreshCw size={17} className={props.checking ? 'animate-spin' : ''} />} onClick={props.onRecheck}>
          Cek koneksi
        </NavItem>
      </nav>

      <div className="px-3 pb-3">
        <div className="flex gap-1 p-1 rounded-md bg-muted" role="group" aria-label="Tema">
          {([['light', 'Terang', Sun], ['dark', 'Gelap', Moon]] as const).map(([value, label, Icon]) => (
            <button
              key={value}
              type="button"
              aria-pressed={dark === (value === 'dark')}
              onClick={() => setTheme(value)}
              className={`flex-1 flex items-center justify-center gap-1.5 h-8 rounded text-xs font-semibold cursor-pointer ${
                dark === (value === 'dark') ? 'bg-card text-heading shadow-sm' : 'text-dim hover:text-heading'
              }`}
            >
              <Icon size={14} aria-hidden="true" /> {label}
            </button>
          ))}
        </div>
      </div>

      <div className="flex items-center gap-3 px-4 py-3 border-t border-line">
        <span className="w-9 h-9 rounded-full bg-primary-soft text-primary font-bold text-sm flex items-center justify-center shrink-0">
          {props.userName.slice(0, 1).toUpperCase()}
        </span>
        <span className="min-w-0">
          <span className="block text-sm font-bold text-heading truncate">{props.userName}</span>
          <span className="block text-[11px] text-dim capitalize truncate">{props.userRole}</span>
        </span>
      </div>
    </aside>
  );
}
