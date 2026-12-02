// Pure WhatsApp logic: no Tauri, DOM or storage access, so it can be unit tested under plain Node.
//
// A wa.me link cannot choose which number sends. The account that is signed in to the app (or
// browser profile) opening the link is the sender. So "choose between two numbers" means
// "choose which app / profile opens the chat", and that is what an account stores here.

export type WhatsAppMethod = 'default' | 'app' | 'business' | 'web';
export type WhatsAppPlatform = 'android' | 'desktop' | 'web';

export interface WhatsAppAccount {
  id: string;
  /** Shown in the chooser, e.g. "Toko" or "Pribadi". */
  label: string;
  /** The number this account is signed in with. Only used to label it and for the test button. */
  number: string;
  method: WhatsAppMethod;
  /** Desktop "web" method: browser id from the backend ("chrome" | "edge" | "brave"). */
  browser: string;
  /** Desktop "web" method: Chromium profile directory such as "Profile 2". */
  profile: string;
}

export interface WhatsAppPrefs {
  accounts: WhatsAppAccount[];
  defaultId: string | null;
  /** With two or more accounts, ask which one to use every time a chat is started. */
  askEachTime: boolean;
}

export const EMPTY_PREFS: WhatsAppPrefs = { accounts: [], defaultId: null, askEachTime: false };

/** Used when nothing is configured: behaves like the old plain wa.me link. */
export const IMPLICIT_ACCOUNT: WhatsAppAccount = {
  id: '',
  label: 'WhatsApp',
  number: '',
  method: 'default',
  browser: '',
  profile: '',
};

export const ANDROID_PACKAGES: Record<'app' | 'business', string> = {
  app: 'com.whatsapp',
  business: 'com.whatsapp.w4b',
};

const METHODS: WhatsAppMethod[] = ['default', 'app', 'business', 'web'];

export const availableMethods = (platform: WhatsAppPlatform): WhatsAppMethod[] => {
  if (platform === 'android') return ['default', 'app', 'business'];
  if (platform === 'desktop') return ['default', 'app', 'web'];
  return ['default'];
};

export const methodLabel = (method: WhatsAppMethod, platform: WhatsAppPlatform): string => {
  switch (method) {
    case 'app':
      return platform === 'android' ? 'WhatsApp' : 'Aplikasi WhatsApp Desktop';
    case 'business':
      return 'WhatsApp Business';
    case 'web':
      return 'WhatsApp Web (profil browser)';
    default:
      return platform === 'android' ? 'Pilihan otomatis Android' : 'Browser bawaan (wa.me)';
  }
};

/**
 * Turns whatever people type into digits with country code, or null when it cannot be a phone
 * number. Rules (deliberately no guessing beyond Indonesia's local "0" prefix):
 *   "+62 812-3456-7890" -> 6281234567890     "0812 3456 7890" -> 6281234567890
 *   "0062812..."        -> 62812...          "62812..."       -> unchanged
 */
export const normalizePhone = (raw: string): string | null => {
  let digits = (raw ?? '').replace(/[^\d]/g, '');
  if (digits.startsWith('00')) digits = digits.slice(2);
  else if (digits.startsWith('0')) digits = '62' + digits.slice(1);
  return /^\d{8,15}$/.test(digits) ? digits : null;
};

export const waMeUrl = (digits: string, text?: string): string =>
  `https://wa.me/${digits}${text ? `?text=${encodeURIComponent(text)}` : ''}`;

export const newAccountId = (): string => {
  const c = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto;
  return c?.randomUUID ? c.randomUUID() : `wa-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
};

export const newAccount = (patch: Partial<WhatsAppAccount> = {}): WhatsAppAccount => ({
  id: newAccountId(),
  label: '',
  number: '',
  method: 'default',
  browser: '',
  profile: '',
  ...patch,
});

/** Reads stored preferences defensively: anything unexpected falls back to a safe value. */
export const parsePrefs = (raw: string | null | undefined): WhatsAppPrefs => {
  if (!raw) return { ...EMPTY_PREFS };
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return { ...EMPTY_PREFS };
  }
  if (!data || typeof data !== 'object') return { ...EMPTY_PREFS };
  const obj = data as Record<string, unknown>;

  const seen = new Set<string>();
  const accounts: WhatsAppAccount[] = [];
  for (const entry of Array.isArray(obj.accounts) ? obj.accounts : []) {
    if (!entry || typeof entry !== 'object') continue;
    const a = entry as Record<string, unknown>;
    const id = typeof a.id === 'string' && a.id ? a.id : newAccountId();
    if (seen.has(id)) continue;
    seen.add(id);
    const str = (v: unknown) => (typeof v === 'string' ? v : '');
    accounts.push({
      id,
      label: str(a.label).trim() || `Akun ${accounts.length + 1}`,
      number: str(a.number),
      method: METHODS.includes(a.method as WhatsAppMethod) ? (a.method as WhatsAppMethod) : 'default',
      browser: str(a.browser),
      profile: str(a.profile),
    });
  }

  const defaultId = typeof obj.defaultId === 'string' && seen.has(obj.defaultId) ? obj.defaultId : null;
  return { accounts, defaultId, askEachTime: obj.askEachTime === true };
};

export const serializePrefs = (prefs: WhatsAppPrefs): string => JSON.stringify(prefs);

/** Which account to use: the one asked for, else the default, else the first, else plain wa.me. */
export const resolveAccount = (prefs: WhatsAppPrefs, accountId?: string): WhatsAppAccount => {
  const byId = (id: string | null | undefined) => (id ? prefs.accounts.find(a => a.id === id) : undefined);
  return byId(accountId) ?? byId(prefs.defaultId) ?? prefs.accounts[0] ?? IMPLICIT_ACCOUNT;
};

export const needsChooser = (prefs: WhatsAppPrefs): boolean => prefs.askEachTime && prefs.accounts.length > 1;

/** A method this platform cannot do (e.g. synced from elsewhere) degrades to the universal link. */
export const effectiveMethod = (method: WhatsAppMethod, platform: WhatsAppPlatform): WhatsAppMethod =>
  availableMethods(platform).includes(method) ? method : 'default';
