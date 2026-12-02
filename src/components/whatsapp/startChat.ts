import { create } from 'zustand';
import { toast } from '../ui/Toast';
import { loadWhatsAppPrefs, openWhatsAppChat } from '../../lib/whatsapp';
import { needsChooser } from '../../lib/whatsappCore';

export interface WhatsAppChatRequest {
  phone: string;
  /** Recipient name, shown in the chooser. */
  name?: string;
  /** Optional message to pre-fill. */
  text?: string;
}

interface ChooserState {
  request: WhatsAppChatRequest | null;
  /** The account setup dialog, openable from anywhere (mobile menu, chooser) without Settings access. */
  settingsOpen: boolean;
  show: (request: WhatsAppChatRequest) => void;
  close: () => void;
  openSettings: () => void;
  closeSettings: () => void;
}

export const useWhatsAppChooser = create<ChooserState>(set => ({
  request: null,
  settingsOpen: false,
  show: request => set({ request }),
  close: () => set({ request: null }),
  openSettings: () => set({ request: null, settingsOpen: true }),
  closeSettings: () => set({ settingsOpen: false }),
}));

/** Opens the chat and reports a failure as a toast. Returns true when WhatsApp was asked to open. */
export const openChatWithToast = async (
  request: WhatsAppChatRequest,
  account?: Parameters<typeof openWhatsAppChat>[1]
): Promise<boolean> => {
  try {
    await openWhatsAppChat({ phone: request.phone, text: request.text }, account);
    return true;
  } catch (e) {
    toast.error('Tidak bisa membuka WhatsApp', e instanceof Error ? e.message : String(e));
    return false;
  }
};

/**
 * The one entry point for "message this customer or supplier on WhatsApp".
 * Asks which account to use when the user turned that on and has two or more; otherwise opens
 * straight away with the default account.
 */
export const startWhatsAppChat = (request: WhatsAppChatRequest): void => {
  if (needsChooser(loadWhatsAppPrefs())) {
    useWhatsAppChooser.getState().show(request);
    return;
  }
  void openChatWithToast(request);
};
