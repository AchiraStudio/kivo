import { invoke } from './api';
import { getAndroidBridge, openExternal } from './androidBridge';
import { isDesktopTauri } from './runtime';
import {
  ANDROID_PACKAGES,
  WhatsAppAccount,
  WhatsAppMethod,
  WhatsAppPlatform,
  WhatsAppPrefs,
  effectiveMethod,
  methodLabel,
  normalizePhone,
  parsePrefs,
  resolveAccount,
  serializePrefs,
  waMeUrl,
} from './whatsappCore';

// Preferences are per device on purpose: which apps are installed and which browser profiles
// exist differ from one machine to the next, so they must not travel with the synced database.
const PREFS_KEY = 'kivo_whatsapp_prefs_v1';

export const loadWhatsAppPrefs = (): WhatsAppPrefs => {
  try {
    return parsePrefs(localStorage.getItem(PREFS_KEY));
  } catch {
    return parsePrefs(null);
  }
};

export const saveWhatsAppPrefs = (prefs: WhatsAppPrefs): void => {
  try {
    localStorage.setItem(PREFS_KEY, serializePrefs(prefs));
  } catch {
    // Storage can be unavailable in restricted contexts; the choice then lasts until reload.
  }
};

export const getWhatsAppPlatform = (): WhatsAppPlatform => {
  if (getAndroidBridge()) return 'android';
  if (isDesktopTauri()) return 'desktop';
  return 'web';
};

export interface BrowserProfile {
  dir: string;
  name: string;
  email: string;
}

export interface DesktopBrowser {
  id: string;
  name: string;
  profiles: BrowserProfile[];
}

export interface WhatsAppCapabilities {
  platform: WhatsAppPlatform;
  /** Android: which of the two apps are installed. */
  androidApps: { app: boolean; business: boolean };
  /** Desktop: false only when WhatsApp Desktop is known to be missing. */
  desktopAppInstalled: boolean;
  /** Desktop: Chromium browsers found, with their profiles. */
  browsers: DesktopBrowser[];
}

export const getWhatsAppCapabilities = async (): Promise<WhatsAppCapabilities> => {
  const platform = getWhatsAppPlatform();
  const caps: WhatsAppCapabilities = {
    platform,
    androidApps: { app: true, business: true },
    desktopAppInstalled: true,
    browsers: [],
  };

  if (platform === 'android') {
    const raw = getAndroidBridge()?.getWhatsAppApps?.();
    if (raw) {
      try {
        const apps = JSON.parse(raw) as { app?: boolean; business?: boolean };
        caps.androidApps = { app: apps.app === true, business: apps.business === true };
      } catch {
        // Keep the optimistic default; opening still reports a clear error if the app is missing.
      }
    }
  } else if (platform === 'desktop') {
    try {
      const d = await invoke<{ desktopAppInstalled: boolean; browsers: DesktopBrowser[] }>('get_whatsapp_capabilities');
      caps.desktopAppInstalled = d.desktopAppInstalled;
      caps.browsers = d.browsers ?? [];
    } catch {
      // Older backend without the command: behave as if nothing could be detected.
    }
  }
  return caps;
};

export interface OpenChatInput {
  phone: string;
  text?: string;
  /** Use this account instead of the default one. */
  accountId?: string;
}

/**
 * Opens a WhatsApp chat through the account's chosen route. Throws an Error whose message is
 * safe to show to the user. Resolves once the OS has been asked to open it: WhatsApp itself
 * decides what happens next, and nothing is ever sent without the user pressing send there.
 */
export const openWhatsAppChat = async (input: OpenChatInput, account?: WhatsAppAccount): Promise<void> => {
  const digits = normalizePhone(input.phone);
  if (!digits) {
    throw new Error('Nomor WhatsApp tidak valid. Periksa nomor pelanggan (contoh 0812xxxxxxx atau +62812xxxxxxx).');
  }
  const text = input.text?.trim() ?? '';
  const chosen = account ?? resolveAccount(loadWhatsAppPrefs(), input.accountId);
  const platform = getWhatsAppPlatform();
  const method: WhatsAppMethod = effectiveMethod(chosen.method, platform);

  if (platform === 'android') {
    const bridge = getAndroidBridge();
    if (bridge?.openWhatsApp) {
      const pkg = method === 'app' || method === 'business' ? ANDROID_PACKAGES[method] : '';
      if (!bridge.openWhatsApp(digits, text, pkg)) {
        throw new Error(
          pkg
            ? `${methodLabel(method, platform)} tidak terpasang di HP ini atau tidak bisa dibuka.`
            : 'WhatsApp tidak bisa dibuka. Pastikan WhatsApp terpasang di HP ini.'
        );
      }
      return;
    }
    // An older Kivo APK has no targeted launcher: only the automatic route is possible.
    if (method !== 'default') {
      throw new Error('Perbarui aplikasi Kivo ke versi terbaru untuk memilih WhatsApp / WhatsApp Business.');
    }
    openExternal(waMeUrl(digits, text));
    return;
  }

  if (platform === 'desktop') {
    await invoke('open_whatsapp', {
      request: { phone: digits, text, method, browser: chosen.browser, profile: chosen.profile },
    });
    return;
  }

  // Plain browser: a link is all that is possible, and the browser decides who handles it.
  window.open(waMeUrl(digits, text), '_blank', 'noopener');
};
