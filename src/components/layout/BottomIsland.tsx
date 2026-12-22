// The desktop navigation: a floating island at the bottom edge. It rests as a small handle, grows into
// large page buttons on hover, tap or keyboard focus, and shrinks again 5 seconds after it is left alone.
// Phones use MobileNav instead.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { MessageSquare, type LucideIcon } from 'lucide-react';
import { getLowStockAlerts } from '../../lib/api';
import { usePermissions } from '../../lib/permissions';
import { openPageWindow } from '../../lib/windowManager';
import { NAV_PAGES } from './navPages';

const HIDE_AFTER = 5000;
const HANDLE = { width: 132, height: 10 };
// Grows with a little overshoot, leaves without one.
const GROW = 'cubic-bezier(0.34, 1.28, 0.64, 1)';
const SHRINK = 'cubic-bezier(0.4, 0, 0.2, 1)';

interface Props {
  activeMenu: string;
  setActiveMenu: (menu: string) => void;
  onOpenAIChat?: () => void;
}

interface ItemProps {
  id: string;
  label: string;
  icon: LucideIcon;
  active: boolean;
  badge?: number;
  onClick: () => void;
  onContextMenu?: (e: React.MouseEvent) => void;
}

function Item({ id, label, icon: Icon, active, badge, onClick, onContextMenu }: ItemProps) {
  return (
    <button
      type="button"
      data-page={id}
      onClick={onClick}
      onContextMenu={onContextMenu}
      aria-current={active ? 'page' : undefined}
      aria-label={badge ? `${label}, ${badge} stok menipis` : label}
      title={badge ? `${label}: ${badge} stok menipis` : undefined}
      className={`group relative z-10 flex flex-col items-center justify-center gap-1.5 w-[76px] lg:w-[88px] h-[68px] rounded-[20px] cursor-pointer transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white ${
        active ? 'text-white' : 'text-[#c3c8d4] hover:text-white hover:bg-white/10'
      }`}
    >
      <Icon
        size={25}
        strokeWidth={active ? 2.1 : 1.75}
        className="transition-transform duration-200 motion-safe:group-hover:-translate-y-0.5 motion-safe:group-hover:scale-110 motion-safe:group-active:scale-95"
        aria-hidden="true"
      />
      <span className="text-[13px] font-bold leading-none whitespace-nowrap">{label}</span>
      {!!badge && (
        <span className="absolute top-1.5 right-3 min-w-4 h-4 px-1 rounded-full bg-[#d13438] text-white text-[10px] font-bold leading-4 tnum" aria-hidden="true">
          {badge > 99 ? '99+' : badge}
        </span>
      )}
    </button>
  );
}

export default function BottomIsland({ activeMenu, setActiveMenu, onOpenAIChat }: Props) {
  const { can } = usePermissions();
  const [open, setOpen] = useState(true); // shown once at start, so people find it
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [marker, setMarker] = useState<{ x: number; width: number } | null>(null);
  const [lowStock, setLowStock] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const pointerInside = useRef(false);
  const keyboardInside = useRef(false);

  const pages = NAV_PAGES.filter((p) => !p.needs || p.needs.some((perm) => can(perm)));
  const pageIds = pages.map((p) => p.id).join();

  const stay = useCallback(() => {
    window.clearTimeout(timer.current);
    setOpen(true);
  }, []);
  const leaveSoon = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      if (!pointerInside.current && !keyboardInside.current) setOpen(false);
    }, HIDE_AFTER);
  }, []);

  useEffect(() => {
    leaveSoon();
    return () => window.clearTimeout(timer.current);
  }, [leaveSoon]);

  useEffect(() => {
    getLowStockAlerts('main').then((alerts) => setLowStock(alerts.length)).catch(() => {});
  }, [activeMenu]);

  // Clicking into the page means "I am working there now": get out of the way at once.
  useEffect(() => {
    const outside = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) {
        window.clearTimeout(timer.current);
        pointerInside.current = false;
        setOpen(false);
      }
    };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, []);

  // The island animates to the size of its buttons, and the coloured marker slides to the current page.
  useLayoutEffect(() => {
    const el = content.current;
    if (!el) return;
    const measure = () => {
      setSize({ width: el.offsetWidth, height: el.offsetHeight });
      const current = el.querySelector<HTMLElement>('[aria-current="page"]');
      setMarker(current ? { x: current.offsetLeft, width: current.offsetWidth } : null);
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, [activeMenu, pageIds]);

  const openWindow = (id: string, label: string) => (e: React.MouseEvent) => {
    // Right-click opens the page in its own window instead of the global menu.
    e.preventDefault();
    e.stopPropagation();
    openPageWindow(id, label).catch((err) => console.error('Gagal membuka jendela:', err));
  };

  const shape = open ? { width: size.width, height: size.height, borderRadius: 28 } : { ...HANDLE, borderRadius: HANDLE.height / 2 };

  return (
    <div className="hidden md:flex fixed inset-x-0 bottom-0 z-[900] justify-center pointer-events-none">
      <div
        ref={root}
        onPointerEnter={() => {
          pointerInside.current = true;
          stay();
        }}
        onPointerLeave={() => {
          pointerInside.current = false;
          leaveSoon();
        }}
        onFocus={(e) => {
          // A mouse click also focuses the button; only keyboard focus should hold the island open.
          keyboardInside.current = e.target.matches(':focus-visible');
          if (keyboardInside.current) stay();
        }}
        onBlur={(e) => {
          if (e.currentTarget.contains(e.relatedTarget)) return;
          keyboardInside.current = false;
          leaveSoon();
        }}
        onKeyDown={(e) => {
          if (e.key !== 'Escape') return;
          window.clearTimeout(timer.current);
          keyboardInside.current = false;
          setOpen(false);
          (document.activeElement as HTMLElement | null)?.blur();
        }}
        // The padding is the hover area: wider and taller than the resting handle.
        className={`pointer-events-auto flex justify-center ${open ? 'px-3 pt-2 pb-3' : 'px-16 pt-2 pb-0.5'}`}
      >
        <nav
          aria-label="Navigasi utama"
          onClick={stay}
          style={{
            ...shape,
            transitionProperty: 'width, height, border-radius, background-color, box-shadow',
            transitionDuration: open ? '460ms' : '320ms',
            transitionTimingFunction: open ? GROW : SHRINK,
          }}
          // "clip", not "hidden": focusing a button in the resting handle must not scroll the island.
          className={`relative overflow-clip border ${
            open
              ? 'bg-[#14161b] dark:bg-[#20242d] border-white/10 shadow-[0_18px_40px_-10px_rgba(10,11,14,0.55)]'
              : 'bg-[#3a3f4b]/80 dark:bg-[#8f96a6]/70 border-transparent'
          }`}
        >
          <div
            ref={content}
            style={{ transitionDelay: open ? '90ms' : '0ms' }}
            className={`absolute left-1/2 bottom-0 -translate-x-1/2 flex items-center gap-1 p-2 w-max transition-[opacity,scale] ${
              open ? 'opacity-100 scale-100 duration-300' : 'opacity-0 scale-90 duration-100 pointer-events-none'
            }`}
          >
            {marker && (
              <span
                aria-hidden="true"
                className="absolute left-0 top-2 h-[68px] rounded-[20px] bg-primary"
                style={{ width: marker.width, transform: `translateX(${marker.x}px)`, transition: `transform 420ms ${GROW}, width 250ms ${SHRINK}` }}
              />
            )}
            {pages.map((p) => (
              <Item
                key={p.id}
                id={p.id}
                label={p.label}
                icon={p.icon}
                active={activeMenu === p.id}
                badge={p.id === 'inventory' ? lowStock : undefined}
                onClick={() => setActiveMenu(p.id)}
                onContextMenu={openWindow(p.id, p.label)}
              />
            ))}
            {onOpenAIChat && (
              <>
                <span className="w-px h-10 mx-1 bg-white/15" aria-hidden="true" />
                <Item id="ai" label="Kivo AI" icon={MessageSquare} active={false} onClick={onOpenAIChat} />
              </>
            )}
          </div>
        </nav>
      </div>
    </div>
  );
}
