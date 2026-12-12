import { forwardRef, useState, type InputHTMLAttributes, type KeyboardEvent } from 'react';

interface QtyInputProps {
  value: number;
  /** Called with the new, already validated number (blur or Enter, or a step with ↑ ↓ + -). */
  onCommit: (next: number) => void;
  /** Called after Enter has committed, e.g. to put the cursor back in the scan box. */
  onEnter?: () => void;
  min?: number;
  max?: number;
  /** Allow a decimal part (kg, ml). Whole numbers by default. */
  decimal?: boolean;
  disabled?: boolean;
  ariaLabel: string;
  className?: string;
  onFocus?: InputHTMLAttributes<HTMLInputElement>['onFocus'];
}

const clamp = (n: number, min: number, max?: number) => Math.min(max ?? Infinity, Math.max(min, n));

/**
 * A quantity you can simply type: click (or Alt+Q in the cashier), type the number, Enter.
 * Focusing selects the whole number so typing replaces it; ↑ ↓ + - still step by one.
 * Anything invalid (empty, 0, letters) falls back to the previous number instead of changing it.
 * Plain keys never reach window-level shortcuts (Delete would otherwise remove the cart line);
 * function keys, End and Alt/Ctrl combinations still do.
 */
const QtyInput = forwardRef<HTMLInputElement, QtyInputProps>(function QtyInput(
  { value, onCommit, onEnter, min = 1, max, decimal = false, disabled, ariaLabel, className = '', onFocus },
  ref,
) {
  // null while the field is not being edited: it then just shows the current value.
  const [draft, setDraft] = useState<string | null>(null);

  const parse = (text: string) => Number(text.replace(',', '.'));

  const commit = () => {
    if (draft === null) return;
    const n = parse(draft);
    setDraft(null);
    if (!Number.isFinite(n) || n < min) return;
    const next = clamp(decimal ? Math.round(n * 1000) / 1000 : Math.round(n), min, max);
    if (next !== value) onCommit(next);
  };

  const step = (delta: number) => {
    const base = draft !== null && Number.isFinite(parse(draft)) ? parse(draft) : value;
    const next = clamp(base + delta, min, max);
    setDraft(String(next));
    if (next !== value) onCommit(next);
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    const passesThrough = /^F\d+$/.test(e.key) || e.key === 'End' || e.altKey || e.ctrlKey || e.metaKey;
    if (!passesThrough) e.stopPropagation();

    if (e.key === 'Enter') {
      e.preventDefault();
      commit();
      onEnter?.();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setDraft(null);
      e.currentTarget.blur();
    } else if (e.key === 'ArrowUp' || e.key === '+' || e.key === '=') {
      e.preventDefault();
      step(1);
    } else if (e.key === 'ArrowDown' || e.key === '-') {
      e.preventDefault();
      step(-1);
    }
  };

  return (
    <input
      ref={ref}
      type="text"
      inputMode={decimal ? 'decimal' : 'numeric'}
      autoComplete="off"
      aria-label={ariaLabel}
      disabled={disabled}
      value={draft ?? String(value)}
      onFocus={(e) => {
        setDraft(String(value));
        e.currentTarget.select();
        onFocus?.(e);
      }}
      onBlur={commit}
      onChange={(e) => setDraft(e.target.value.replace(decimal ? /[^\d.,]/g : /\D/g, '').slice(0, 9))}
      onKeyDown={handleKeyDown}
      onClick={(e) => e.stopPropagation()}
      className={`text-center tnum bg-transparent rounded-md outline-none focus:bg-input focus:ring-2 focus:ring-primary/40 ${className}`}
    />
  );
});

export default QtyInput;
