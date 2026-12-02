import { useEffect, useMemo, useState } from 'react';
import { MessageCircle, Plus, Trash2, Play, Info, AlertTriangle } from 'lucide-react';
import Button from '../ui/Button';
import Select from '../ui/Select';
import { toast } from '../ui/Toast';
import { openChatWithToast } from './startChat';
import {
  WhatsAppCapabilities,
  getWhatsAppCapabilities,
  getWhatsAppPlatform,
  loadWhatsAppPrefs,
  saveWhatsAppPrefs,
} from '../../lib/whatsapp';
import {
  WhatsAppAccount,
  WhatsAppMethod,
  WhatsAppPrefs,
  availableMethods,
  methodLabel,
  newAccount,
  normalizePhone,
} from '../../lib/whatsappCore';

const inputCls =
  'w-full h-9 bg-input border border-line rounded-lg px-3 text-sm text-heading placeholder:text-dim focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none';
const labelCls = 'block text-xs font-semibold text-heading mb-1.5';

const HOW_IT_WORKS: Record<ReturnType<typeof getWhatsAppPlatform>, string> = {
  android:
    'Satu nomor = satu aplikasi. Pasang WhatsApp dan WhatsApp Business di HP ini, login dengan nomor yang berbeda, lalu buat satu akun di sini untuk masing-masing.',
  desktop:
    'WhatsApp memakai nomor yang sedang login di aplikasi atau browser yang membuka chat. Untuk dua nomor di PC ini, buat dua profil Chrome/Edge, login WhatsApp Web di masing-masing profil, lalu pilih profilnya di sini.',
  web: 'Dari browser biasa, WhatsApp memakai akun yang sedang login di browser itu. Pilihan akun hanya tersedia di aplikasi Kivo desktop dan Android.',
};

/** Account setup. Shown as a Settings tab and as a dialog from the mobile menu / chooser. */
export default function WhatsAppAccountsPanel() {
  const platform = useMemo(() => getWhatsAppPlatform(), []);
  const [prefs, setPrefs] = useState<WhatsAppPrefs>(() => loadWhatsAppPrefs());
  const [caps, setCaps] = useState<WhatsAppCapabilities | null>(null);
  const [testingId, setTestingId] = useState<string | null>(null);

  useEffect(() => {
    getWhatsAppCapabilities().then(setCaps).catch(() => setCaps(null));
  }, []);

  // Everything here is stored on this device only, so every change is saved straight away.
  const commit = (next: WhatsAppPrefs) => {
    setPrefs(next);
    saveWhatsAppPrefs(next);
  };

  const patchAccount = (id: string, patch: Partial<WhatsAppAccount>) =>
    commit({ ...prefs, accounts: prefs.accounts.map(a => (a.id === id ? { ...a, ...patch } : a)) });

  const addAccount = () => {
    const methods = availableMethods(platform);
    const first = prefs.accounts.length === 0;
    const account = newAccount({
      label: `Akun ${prefs.accounts.length + 1}`,
      method: platform === 'android' ? 'app' : methods.includes('app') ? 'app' : 'default',
    });
    commit({ ...prefs, accounts: [...prefs.accounts, account], defaultId: first ? account.id : prefs.defaultId });
  };

  // The common Android case: two numbers, one in WhatsApp and one in WhatsApp Business.
  const bothAndroidAppsInstalled = platform === 'android' && !!caps?.androidApps.app && !!caps.androidApps.business;
  const addBothAndroidApps = () => {
    const first = newAccount({ label: 'WhatsApp', method: 'app' });
    const second = newAccount({ label: 'WhatsApp Business', method: 'business' });
    commit({ ...prefs, accounts: [...prefs.accounts, first, second], defaultId: prefs.defaultId ?? first.id });
  };

  const removeAccount = (id: string) => {
    const accounts = prefs.accounts.filter(a => a.id !== id);
    commit({
      ...prefs,
      accounts,
      defaultId: prefs.defaultId === id ? (accounts[0]?.id ?? null) : prefs.defaultId,
      askEachTime: accounts.length > 1 ? prefs.askEachTime : false,
    });
  };

  const changeMethod = (account: WhatsAppAccount, method: WhatsAppMethod) => {
    const patch: Partial<WhatsAppAccount> = { method };
    if (method === 'web') {
      const browser = caps?.browsers.find(b => b.id === account.browser) ?? caps?.browsers[0];
      patch.browser = browser?.id ?? '';
      patch.profile = browser?.profiles.find(p => p.dir === account.profile)?.dir ?? browser?.profiles[0]?.dir ?? '';
    }
    patchAccount(account.id, patch);
  };

  const testAccount = async (account: WhatsAppAccount) => {
    if (!normalizePhone(account.number)) {
      toast.warning('Isi nomor akun ini dulu', 'Tes membuka chat ke nomor akun itu sendiri, jadi tidak ada pesan terkirim ke orang lain.');
      return;
    }
    setTestingId(account.id);
    const ok = await openChatWithToast({ phone: account.number }, account);
    setTestingId(null);
    if (ok) toast.info('Perintah dikirim ke WhatsApp', 'Jika yang terbuka bukan akun yang diinginkan, ubah pengaturannya di sini.');
  };

  const methodOptions = (account: WhatsAppAccount) =>
    availableMethods(platform).map(m => {
      const missing =
        (platform === 'android' && (m === 'app' || m === 'business') && caps && !caps.androidApps[m]) ||
        (platform === 'desktop' && m === 'app' && caps && !caps.desktopAppInstalled) ||
        (platform === 'desktop' && m === 'web' && caps && caps.browsers.length === 0);
      return {
        value: m,
        label: `${methodLabel(m, platform)}${missing ? ' (tidak terdeteksi)' : ''}`,
        disabled: Boolean(missing) && account.method !== m,
      };
    });

  // Two web accounts on one profile would send from the same number: flag it.
  const profileKey = (a: WhatsAppAccount) => (a.method === 'web' && a.browser ? `${a.browser}|${a.profile}` : '');
  const duplicateProfiles = new Set(
    prefs.accounts
      .map(profileKey)
      .filter((k, i, all) => k && all.indexOf(k) !== i)
  );

  return (
    <div className="space-y-4 animate-fade-in w-full max-w-3xl">
      <div className="px-4 py-3 bg-info-soft border border-info/30 text-info rounded-xl flex items-start gap-2.5 text-xs">
        <Info size={16} className="shrink-0 mt-0.5" />
        <p className="leading-relaxed">{HOW_IT_WORKS[platform]}</p>
      </div>

      <div className="bg-card rounded-xl border border-line p-5 space-y-5">
        <div className="flex items-center justify-between gap-3 border-b border-line pb-3.5">
          <div className="flex items-center gap-2.5">
            <div className="w-8 h-8 rounded-lg bg-muted border border-line text-heading flex items-center justify-center shrink-0">
              <MessageCircle size={16} strokeWidth={1.75} />
            </div>
            <div>
              <h2 className="text-sm font-bold text-heading">Akun WhatsApp</h2>
              <p className="text-xs text-dim">Tersimpan di perangkat ini saja</p>
            </div>
          </div>
          {platform !== 'web' && (
            <Button type="button" variant="outline" size="sm" onClick={addAccount}>
              <Plus size={13} />
              <span>Tambah akun</span>
            </Button>
          )}
        </div>

        {prefs.accounts.length === 0 ? (
          <div className="space-y-3">
            <p className="text-xs text-dim leading-relaxed">
              Belum ada akun. Tombol WhatsApp memakai pilihan otomatis perangkat. Tambahkan akun untuk memilih WhatsApp
              atau WhatsApp Business, atau untuk beralih antara dua nomor.
            </p>
            {bothAndroidAppsInstalled && (
              <Button type="button" variant="outline" size="sm" onClick={addBothAndroidApps}>
                <Plus size={13} />
                <span>Tambah WhatsApp &amp; WhatsApp Business</span>
              </Button>
            )}
          </div>
        ) : (
          <div className="space-y-4">
            {prefs.accounts.map(account => {
              const browser = caps?.browsers.find(b => b.id === account.browser);
              const isDefault = prefs.defaultId === account.id;
              const duplicate = duplicateProfiles.has(profileKey(account));
              return (
                <div key={account.id} className="rounded-lg border border-line bg-background/40 p-4 space-y-3.5">
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                    <div>
                      <label className={labelCls} htmlFor={`wa-label-${account.id}`}>
                        Nama akun
                      </label>
                      <input
                        id={`wa-label-${account.id}`}
                        value={account.label}
                        onChange={e => patchAccount(account.id, { label: e.target.value })}
                        placeholder="Toko / Pribadi"
                        className={inputCls}
                      />
                    </div>
                    <div>
                      <label className={labelCls} htmlFor={`wa-number-${account.id}`}>
                        Nomor akun ini
                      </label>
                      <input
                        id={`wa-number-${account.id}`}
                        value={account.number}
                        onChange={e => patchAccount(account.id, { number: e.target.value })}
                        placeholder="0812xxxxxxxx"
                        inputMode="tel"
                        className={inputCls}
                      />
                    </div>
                  </div>

                  <div>
                    <label className={labelCls}>Dibuka lewat</label>
                    <Select
                      value={account.method}
                      onChange={v => changeMethod(account, v as WhatsAppMethod)}
                      options={methodOptions(account)}
                      className="w-full"
                    />
                  </div>

                  {account.method === 'web' && platform === 'desktop' && (
                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                      <div>
                        <label className={labelCls}>Browser</label>
                        <Select
                          value={account.browser}
                          onChange={v =>
                            patchAccount(account.id, {
                              browser: v,
                              profile: caps?.browsers.find(b => b.id === v)?.profiles[0]?.dir ?? '',
                            })
                          }
                          options={(caps?.browsers ?? []).map(b => ({ value: b.id, label: b.name }))}
                          placeholder="Pilih browser"
                          className="w-full"
                        />
                      </div>
                      <div>
                        <label className={labelCls}>Profil browser</label>
                        <Select
                          value={account.profile}
                          onChange={v => patchAccount(account.id, { profile: v })}
                          options={(browser?.profiles ?? []).map(p => ({
                            value: p.dir,
                            label: p.email ? `${p.name} (${p.email})` : p.name,
                          }))}
                          placeholder="Pilih profil"
                          className="w-full"
                        />
                      </div>
                    </div>
                  )}

                  {duplicate && (
                    <div className="flex items-start gap-2 text-xs text-warning">
                      <AlertTriangle size={14} className="shrink-0 mt-0.5" />
                      <span>Ada akun lain yang memakai profil yang sama, jadi pesannya akan keluar dari nomor yang sama.</span>
                    </div>
                  )}

                  <div className="flex flex-wrap items-center gap-2 pt-1">
                    <label className="inline-flex items-center gap-2 text-xs text-body cursor-pointer select-none">
                      <input
                        type="radio"
                        name="wa-default"
                        checked={isDefault}
                        onChange={() => commit({ ...prefs, defaultId: account.id })}
                        className="size-4 accent-primary"
                      />
                      Akun default
                    </label>
                    <div className="ml-auto flex items-center gap-2">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        loading={testingId === account.id}
                        onClick={() => testAccount(account)}
                      >
                        <Play size={12} />
                        <span>Tes buka</span>
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        aria-label={`Hapus akun ${account.label}`}
                        onClick={() => removeAccount(account.id)}
                      >
                        <Trash2 size={13} />
                      </Button>
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <label
          className={`flex items-start gap-3 border-t border-line pt-4 ${
            prefs.accounts.length > 1 ? 'cursor-pointer' : 'opacity-50 cursor-not-allowed'
          }`}
        >
          <input
            type="checkbox"
            checked={prefs.askEachTime && prefs.accounts.length > 1}
            disabled={prefs.accounts.length < 2}
            onChange={e => commit({ ...prefs, askEachTime: e.target.checked })}
            className="size-4 accent-primary mt-0.5"
          />
          <span>
            <span className="block text-sm font-semibold text-heading">Tanya akun setiap kali kirim pesan</span>
            <span className="block text-xs text-dim mt-0.5">
              {prefs.accounts.length < 2
                ? 'Aktif setelah ada dua akun atau lebih.'
                : 'Jika mati, pesan selalu lewat akun default.'}
            </span>
          </span>
        </label>
      </div>
    </div>
  );
}
