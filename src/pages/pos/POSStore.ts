import { useCallback, type SetStateAction } from 'react';
import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { Customer, ItemPriceTier } from '../../lib/api';
import { getPopoutPage } from '../../lib/windowManager';

export interface PosLine {
  item_id: string;
  item_name: string;
  unit_id: string;
  unit_name: string;
  qty: number;
  price_type: 'retail' | 'wholesale';
  price: number;
  discount_amount: number;
  hpp_value: number;
  is_bogo_free?: boolean;
  /** What the line needs to re-price itself when its quantity changes, even after the search no longer lists the item. */
  tiers?: ItemPriceTier[];
  retail_price?: number;
  wholesale_price?: number;
}

export interface PosHold {
  id: string;
  timestamp: string;
  customer_id?: string;
  customer_name?: string;
  lines: PosLine[];
  price_type: 'retail' | 'wholesale';
  total: number;
}

interface PosState {
  holds: PosHold[];
  addHold: (hold: PosHold) => void;
  removeHold: (id: string) => void;
}

export const usePosStore = create<PosState>()(
  persist(
    (set) => ({
      holds: [],
      addHold: (hold) => set((state) => {
        // limit to 5 holds
        if (state.holds.length >= 5) {
            return { holds: [hold, ...state.holds.slice(0, 4)] };
        }
        return { holds: [hold, ...state.holds] };
      }),
      removeHold: (id) => set((state) => ({
        holds: state.holds.filter(h => h.id !== id)
      }))
    }),
    {
      name: 'pos-storage',
    }
  )
);

/** The sale being rung up right now. */
interface PosDraft {
  cart: PosLine[];
  cartDiscount: number;
  selectedCustomer: Customer | null;
  priceType: 'retail' | 'wholesale';
  customGrandTotal: number | null;
}

const useDraftStore = create<PosDraft>()(
  persist<PosDraft>(
    () => ({
      cart: [],
      cartDiscount: 0,
      selectedCustomer: null,
      priceType: 'retail',
      customGrandTotal: null,
    }),
    // A cashier screen popped out into its own window rings up its own sale.
    { name: getPopoutPage() ? 'pos-draft-window' : 'pos-draft' },
  ),
);

/**
 * Like useState, but for the open sale: it stays when the cashier switches pages or the app
 * restarts, until it is paid, held or cleared.
 */
export function usePosDraft<K extends keyof PosDraft>(key: K) {
  const value = useDraftStore((s) => s[key]);
  const setValue = useCallback(
    (next: SetStateAction<PosDraft[K]>) => {
      useDraftStore.setState(
        (s) =>
          ({
            [key]: typeof next === 'function' ? (next as (prev: PosDraft[K]) => PosDraft[K])(s[key]) : next,
          }) as Partial<PosDraft>,
      );
    },
    [key],
  );
  return [value, setValue] as const;
}
