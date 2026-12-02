import { useMemo, useState } from 'react';
import { MessageCircle, Check, Settings2 } from 'lucide-react';
import Modal from '../ui/Modal';
import Button from '../ui/Button';
import { getWhatsAppPlatform, loadWhatsAppPrefs, saveWhatsAppPrefs } from '../../lib/whatsapp';
import { WhatsAppAccount, effectiveMethod, methodLabel, normalizePhone, resolveAccount } from '../../lib/whatsappCore';
import { WhatsAppChatRequest, openChatWithToast, useWhatsAppChooser } from './startChat';
import WhatsAppAccountsPanel from './WhatsAppAccountsPanel';

const BROWSER_NAMES: Record<string, string> = { chrome: 'Chrome', edge: 'Edge', brave: 'Brave' };

const describe = (account: WhatsAppAccount, platform: ReturnType<typeof getWhatsAppPlatform>): string => {
  const method = effectiveMethod(account.method, platform);
  const base = methodLabel(method, platform);
  if (method === 'web' && account.browser) return `${base} · ${BROWSER_NAMES[account.browser] ?? account.browser}`;
  return base;
};

function ChooserDialog({ request, onClose }: { request: WhatsAppChatRequest; onClose: () => void }) {
  const platform = useMemo(() => getWhatsAppPlatform(), []);
  const prefs = useMemo(() => loadWhatsAppPrefs(), []);
  const [selectedId, setSelectedId] = useState(() => resolveAccount(prefs).id);
  const [text, setText] = useState(request.text ?? '');
  const [makeDefault, setMakeDefault] = useState(false);
  const [busy, setBusy] = useState(false);

  const digits = normalizePhone(request.phone);
  const selected = prefs.accounts.find(a => a.id === selectedId);

  const submit = async () => {
    if (!selected) return;
    setBusy(true);
    const ok = await openChatWithToast({ ...request, text }, selected);
    setBusy(false);
    if (!ok) return; // keep the dialog open so another account can be tried
    if (makeDefault && prefs.defaultId !== selected.id) {
      saveWhatsAppPrefs({ ...prefs, defaultId: selected.id });
    }
    onClose();
  };

  return (
    <Modal
      isOpen
      onClose={onClose}
      size="sm"
      title="Kirim WhatsApp"
      subtitle={`${request.name ? `${request.name} · ` : ''}${digits ? `+${digits}` : request.phone}`}
      icon={MessageCircle}
      iconBg="bg-success-soft text-success"
      headerRight={
        <button
          type="button"
          onClick={() => useWhatsAppChooser.getState().openSettings()}
          aria-label="Atur akun WhatsApp"
          className="w-8 h-8 flex items-center justify-center text-dim hover:text-heading hover:bg-muted rounded-lg transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
        >
          <Settings2 size={16} />
        </button>
      }
      footer={
        <>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Batal
          </Button>
          <Button onClick={submit} loading={busy} disabled={!selected || !digits}>
            Buka WhatsApp
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <div role="radiogroup" aria-label="Akun WhatsApp" className="space-y-2">
          {prefs.accounts.map(account => {
            const active = account.id === selectedId;
            return (
              <button
                key={account.id}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => setSelectedId(account.id)}
                className={`w-full text-left rounded-lg border px-3 py-2.5 flex items-center gap-3 cursor-pointer transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${
                  active ? 'border-primary bg-primary/5' : 'border-line bg-card hover:bg-muted'
                }`}
              >
                <span
                  className={`size-5 rounded-full border flex items-center justify-center shrink-0 ${
                    active ? 'bg-primary border-primary text-white' : 'border-line-strong'
                  }`}
                >
                  {active && <Check size={12} strokeWidth={3} />}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-2">
                    <span className="text-sm font-semibold text-heading truncate">{account.label}</span>
                    {account.id === prefs.defaultId && (
                      <span className="text-[10px] font-bold uppercase tracking-wide text-dim">Default</span>
                    )}
                  </span>
                  <span className="block text-xs text-dim truncate">
                    {describe(account, platform)}
                    {account.number ? ` · ${account.number}` : ''}
                  </span>
                </span>
              </button>
            );
          })}
        </div>

        <div>
          <label htmlFor="wa-chooser-text" className="block text-xs font-semibold text-heading mb-1.5">
            Pesan (opsional)
          </label>
          <textarea
            id="wa-chooser-text"
            value={text}
            onChange={e => setText(e.target.value)}
            rows={3}
            placeholder="Tulis pesan yang akan terisi otomatis di WhatsApp"
            className="w-full bg-input border border-line rounded-lg px-3 py-2 text-sm text-heading placeholder:text-dim focus:border-primary focus:ring-2 focus:ring-primary/20 outline-none resize-none"
          />
        </div>

        <label className="flex items-center gap-2 text-xs text-body cursor-pointer select-none">
          <input
            type="checkbox"
            checked={makeDefault}
            onChange={e => setMakeDefault(e.target.checked)}
            className="size-4 accent-primary"
          />
          Jadikan akun ini default
        </label>
      </div>
    </Modal>
  );
}

/**
 * Mounted once at the app root. Shows the account chooser when `startWhatsAppChat` asks for it,
 * and the account setup dialog when opened from the mobile menu or the chooser.
 */
export default function WhatsAppChooserHost() {
  const request = useWhatsAppChooser(s => s.request);
  const close = useWhatsAppChooser(s => s.close);
  const settingsOpen = useWhatsAppChooser(s => s.settingsOpen);
  const closeSettings = useWhatsAppChooser(s => s.closeSettings);
  return (
    <>
      {request && <ChooserDialog request={request} onClose={close} />}
      <Modal
        isOpen={settingsOpen}
        onClose={closeSettings}
        size="xl"
        title="Akun WhatsApp"
        icon={MessageCircle}
        iconBg="bg-success-soft text-success"
        footer={
          <Button variant="primary" onClick={closeSettings}>
            Selesai
          </Button>
        }
      >
        <WhatsAppAccountsPanel />
      </Modal>
    </>
  );
}
