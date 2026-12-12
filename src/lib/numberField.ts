import type { FocusEvent, KeyboardEvent, WheelEvent } from 'react';

interface Options {
  /** Show the decimal keypad on phones (kg, ml, Rp with cents). Whole numbers by default. */
  decimal?: boolean;
  /** Enter in a table cell moves to the same column of the next row, like a spreadsheet. */
  nextRow?: boolean;
  /** Enter in the field, e.g. back to the scan box. Runs instead of `nextRow`. */
  onEnter?: () => void;
}

/** Focus the input in the same column of the next table row that has one. Returns false at the last row. */
export function focusNextRow(input: HTMLInputElement): boolean {
  const cell = input.closest('td');
  const row = cell?.parentElement;
  if (!cell || !row) return false;
  const column = Array.prototype.indexOf.call(row.children, cell);
  for (let next = row.nextElementSibling; next; next = next.nextElementSibling) {
    const target = next.children[column]?.querySelector<HTMLInputElement>('input:not([disabled]):not([readonly])');
    if (target) {
      target.focus();
      return true;
    }
  }
  return false;
}

/**
 * Spread onto `<input type="number">` to get the cashier's number-field behaviour everywhere:
 * focusing selects the whole number so typing replaces it, the mouse wheel can no longer change a
 * number by accident while scrolling, phones open the numeric keypad, and Enter can move on.
 * Keep your own `value`, `onChange`, `min`, `max` and styling.
 */
export function numberField({ decimal = false, nextRow = false, onEnter }: Options = {}) {
  const onKeyDown =
    onEnter || nextRow
      ? (e: KeyboardEvent<HTMLInputElement>) => {
          if (e.key !== 'Enter') return;
          e.preventDefault();
          if (onEnter) onEnter();
          else focusNextRow(e.currentTarget);
        }
      : undefined;
  return {
    inputMode: decimal ? ('decimal' as const) : ('numeric' as const),
    onFocus: (e: FocusEvent<HTMLInputElement>) => e.currentTarget.select(),
    onWheel: (e: WheelEvent<HTMLInputElement>) => e.currentTarget.blur(),
    onKeyDown,
  };
}
