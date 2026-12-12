// src/lib/runtime.ts
// Multi-Device Runtime Detector & Host Gateway Resolver

export const isTauri = (): boolean => {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
};

export const isAndroid = (): boolean => {
  if (typeof navigator === 'undefined') return false;
  return /android/i.test(navigator.userAgent);
};

export const isIOS = (): boolean => {
  if (typeof navigator === 'undefined') return false;
  return /iphone|ipad|ipod/i.test(navigator.userAgent) ||
    (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
};

export const isMobilePlatform = (): boolean => {
  return isAndroid() || isIOS();
};

export const isDesktopTauri = (): boolean => {
  return isTauri() && !isMobilePlatform();
};

export const isMobileTauri = (): boolean => {
  return isTauri() && isMobilePlatform();
};

/**
 * True when business data lives on another device: a plain browser, or the Android
 * app acting as a LAN terminal for the main cashier PC.
 */
export const isRemoteClient = (): boolean => {
  if (!isTauri()) return true;
  return isMobileTauri();
};

export const hasConfiguredHost = (): boolean => {
  try {
    const custom = localStorage.getItem('kivo_host_url') || localStorage.getItem('kivo_lan_parent_url');
    return Boolean(custom && custom.trim() !== '');
  } catch {
    return false;
  }
};

export interface ParsedHostLink {
  hostUrl: string;
  session: string | null;
  /** Secret from an online link (?key=...). Plain Wi-Fi addresses have none. */
  key: string | null;
}

const HOST_KEY = 'kivo_host_key';

/** Sent with every request to the main PC. Empty on the same Wi-Fi, set when connected by an online link. */
export const hostHeaders = (): Record<string, string> => {
  const key = localStorage.getItem(HOST_KEY);
  return key ? { 'X-Kivo-Key': key } : {};
};

export const setHostKey = (key: string | null) => {
  if (key) localStorage.setItem(HOST_KEY, key);
  else localStorage.removeItem(HOST_KEY);
};

// --- Proving to the main PC who we are ---

/** A second cashier PC signs in locally and also on the main PC. This is that second sign-in. */
const HOST_SESSION_KEY = 'kivo_host_session';
/** Keys earned by typing a pairing code, per main PC, so switching hosts does not forget them. */
const PAIRED_KEYS = 'kivo_paired_keys';

export const NEEDS_PAIRING_EVENT = 'kivo:needs-pairing';
export const SESSION_EXPIRED_EVENT = 'kivo:session-expired';

export const setHostSession = (token: string | null) => {
  if (token) localStorage.setItem(HOST_SESSION_KEY, token);
  else localStorage.removeItem(HOST_SESSION_KEY);
};

const pairedKeys = (): Record<string, string> => {
  try {
    return JSON.parse(localStorage.getItem(PAIRED_KEYS) || '{}');
  } catch {
    return {};
  }
};

/** Device key plus the signed-in user, for every command sent to the main PC. */
export const sessionHeaders = (): Record<string, string> => {
  let token = localStorage.getItem(HOST_SESSION_KEY);
  if (!token) {
    try {
      token = JSON.parse(localStorage.getItem('kivo-auth') || '{}')?.state?.token ?? null;
    } catch {
      token = null;
    }
  }
  return { ...hostHeaders(), ...(token ? { Authorization: `Bearer ${token}` } : {}) };
};

/** Trades the code shown on the main PC for this device's key. */
export const pairWithHost = async (code: string): Promise<void> => {
  const host = getHostUrl();
  const res = await fetch(`${host}/api/lan/pair`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ code }),
    signal: AbortSignal.timeout(8000),
  });
  if (!res.ok) throw new Error((await res.text()) || `Server menjawab ${res.status}.`);
  const { key } = await res.json();
  localStorage.setItem(PAIRED_KEYS, JSON.stringify({ ...pairedKeys(), [host]: key }));
  setHostKey(key);
};

/**
 * Accepts what people actually type or scan: "192.168.1.8", "192.168.1.8:3699",
 * "http://192.168.1.8:3699" or the full Host QR link with "?session=...".
 */
export const parseHostLink = (raw: string): ParsedHostLink | null => {
  let text = (raw || '').trim();
  if (!text) return null;
  if (!/^https?:\/\//i.test(text)) text = `http://${text}`;
  try {
    const url = new URL(text);
    if (!url.hostname) return null;
    const online = url.protocol === 'https:';
    return {
      hostUrl: online ? url.origin : `http://${url.hostname}:${url.port || '3699'}`,
      session: url.searchParams.get('session'),
      key: url.searchParams.get('key'),
    };
  } catch {
    return null;
  }
};

export const getHostUrl = (): string => {
  // 1. Check custom user-configured host in localStorage
  const custom = localStorage.getItem('kivo_host_url') || localStorage.getItem('kivo_lan_parent_url');
  if (custom && custom.trim() !== '') {
    return custom.trim().replace(/\/+$/, '');
  }

  // 2. If running in a web browser (e.g. mobile Safari / Chrome)
  if (typeof window !== 'undefined') {
    // If running on Vite dev server (port 1420, 5173, etc.), route API calls to the Rust Axum LAN server on port 3699
    if (window.location.port === '1420' || window.location.port === '5173' || window.location.port === '5174') {
      return `http://${window.location.hostname}:3699`;
    }
    return window.location.origin;
  }

  return 'http://localhost:3699';
};

export const setHostUrl = (url: string | null, key: string | null = null) => {
  setHostKey(url ? key ?? pairedKeys()[url.trim().replace(/\/+$/, '')] ?? null : null);
  if (url && url.trim() !== '') {
    const clean = url.trim().replace(/\/+$/, '');
    localStorage.setItem('kivo_host_url', clean);
    localStorage.setItem('kivo_lan_parent_url', clean);
  } else {
    localStorage.removeItem('kivo_host_url');
    localStorage.removeItem('kivo_lan_parent_url');
  }
};

