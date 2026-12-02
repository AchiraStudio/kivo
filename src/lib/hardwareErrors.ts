import { toast } from '../components/ui/Toast';

const messageOf = (err: unknown): string => {
  if (err instanceof Error) return err.message;
  if (typeof err === 'string') return err;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
};

/**
 * Shows why the cash drawer did not open. The drawer shortcut (F2) and the automatic kick after
 * a sale used to log to the console only, so a wrong printer name or an unplugged cable looked
 * like "nothing happens". A visible message turns that into something the cashier can act on.
 */
export const reportDrawerFailure = (err: unknown): void => {
  console.error('Cash drawer kick failed:', err);
  toast.error('Laci kasir tidak terbuka', `${messageOf(err)}. Periksa printer di Pengaturan > Hardware POS.`);
};
