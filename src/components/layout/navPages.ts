// The desktop pages, shared by the bottom island (which lists them) and the header (which names the current one).
import { FileText, LayoutDashboard, Package, Settings, ShoppingCart, Truck, Users, type LucideIcon } from 'lucide-react';

export interface NavPage {
  id: string;
  label: string;
  icon: LucideIcon;
  /** Any one of these permissions shows the page; none listed means everyone sees it. */
  needs?: string[];
}

export const NAV_PAGES: NavPage[] = [
  { id: 'dashboard', label: 'Ringkasan', icon: LayoutDashboard },
  { id: 'pos', label: 'Kasir', icon: ShoppingCart, needs: ['sales.create'] },
  { id: 'inventory', label: 'Inventaris', icon: Package, needs: ['items.view', 'inventory.view'] },
  { id: 'purchasing', label: 'Pembelian', icon: Truck, needs: ['purchasing.view', 'purchasing.create'] },
  { id: 'customers', label: 'Pelanggan', icon: Users, needs: ['crm.customers', 'promos.manage'] },
  { id: 'reports', label: 'Laporan', icon: FileText, needs: ['reports.view', 'accounting.manage'] },
  { id: 'settings', label: 'Pengaturan', icon: Settings, needs: ['settings.general', 'settings.hardware', 'settings.users', 'settings.database', 'settings.lan'] },
];
