// Owner only: bring chats from the assistants' own history into Kivo, so they can be read here and continued.
import { useEffect, useState } from 'react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { toast } from '../../components/ui/Toast';
import { ImportCandidate, importChats, listImportable, PROVIDER_IDS, PROVIDERS, ProviderId, ProviderInfo } from '../../lib/agent';

const when = (iso: string) => (iso ? new Date(iso).toLocaleString('id-ID', { day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' }) : '');

export default function ImportModal({ token, providers, onClose, onImported }: {
  token: string;
  providers: ProviderInfo[];
  onClose: () => void;
  onImported: () => void;
}) {
  const [provider, setProvider] = useState<ProviderId>(() => providers.find((p) => p.installed)?.id ?? 'claude');
  const [list, setList] = useState<ImportCandidate[] | null>(null);
  const [error, setError] = useState('');
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    setList(null);
    setError('');
    setPicked(new Set());
    listImportable(token, provider)
      .then((l) => current && setList(l))
      .catch((e) => current && setError(String(e)));
    return () => {
      current = false;
    };
  }, [token, provider]);

  const fresh = (list ?? []).filter((c) => !c.imported);
  const toggle = (id: string) =>
    setPicked((s) => {
      const next = new Set(s);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const run = async () => {
    setBusy(true);
    try {
      const n = await importChats(token, provider, [...picked]);
      toast.success(`${n} chat diimpor`, 'Buka lewat Riwayat. Pesan berikutnya melanjutkan percakapan aslinya.');
      onImported();
    } catch (e) {
      toast.error('Gagal mengimpor', String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="Impor riwayat chat"
      subtitle="Bawa chat dari Claude Code, Codex, atau Antigravity di PC ini ke Kivo"
      onClose={onClose}
      size="2xl"
      footer={
        <>
          <Button variant="outline" size="sm" onClick={onClose}>Batal</Button>
          <Button size="sm" onClick={run} loading={busy} disabled={picked.size === 0}>
            Impor {picked.size > 0 ? `${picked.size} chat` : ''}
          </Button>
        </>
      }
    >
      <div className="space-y-3">
        <div className="flex gap-1" role="tablist" aria-label="Asisten">
          {PROVIDER_IDS.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={provider === id}
              onClick={() => setProvider(id)}
              className={`h-8 px-3 rounded-md text-xs font-semibold cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${provider === id ? 'bg-primary-soft text-primary-text' : 'text-body hover:bg-muted'}`}
            >
              {PROVIDERS[id].name}
            </button>
          ))}
        </div>
        <p className="text-xs text-dim">
          {provider === 'agy'
            ? 'Antigravity menyimpan isi chat dalam format tertutup, jadi Kivo hanya menampilkan pesan pertama. Pesan berikutnya tetap melanjutkan percakapan aslinya.'
            : 'Isi chat dibaca dari riwayat di PC ini. Pesan berikutnya melanjutkan percakapan aslinya dengan seluruh konteksnya.'}
        </p>
        {error && <p className="text-xs text-danger bg-danger-soft rounded-lg px-3 py-2 break-words" role="alert">{error}</p>}
        {!error && list === null && <p className="text-xs text-dim" role="status">Membaca riwayat...</p>}
        {list && list.length === 0 && <p className="text-xs text-dim py-4">Tidak ada riwayat {PROVIDERS[provider].name} di PC ini.</p>}
        {fresh.length > 1 && (
          <button
            type="button"
            className="text-xs font-semibold text-primary-text hover:underline cursor-pointer"
            onClick={() => setPicked(picked.size === fresh.length ? new Set() : new Set(fresh.map((c) => c.id)))}
          >
            {picked.size === fresh.length ? 'Batalkan semua pilihan' : `Pilih semua yang belum diimpor (${fresh.length})`}
          </button>
        )}
        <ul className="divide-y divide-line max-h-[50dvh] overflow-y-auto custom-scrollbar">
          {(list ?? []).map((c) => (
            <li key={c.id}>
              <label className={`flex items-start gap-3 py-2.5 ${c.imported ? 'opacity-60' : 'cursor-pointer'}`}>
                <input
                  type="checkbox"
                  className="mt-1 accent-primary"
                  checked={picked.has(c.id)}
                  disabled={c.imported}
                  onChange={() => toggle(c.id)}
                  aria-label={c.title}
                />
                <span className="min-w-0 flex-1">
                  <span className="block text-sm font-semibold text-heading truncate">{c.title}</span>
                  <span className="block text-[11px] text-dim truncate">
                    {when(c.updated_at)} · {c.messages} pertanyaan{c.folder ? ` · ${c.folder}` : ''}{c.imported ? ' · sudah diimpor' : ''}
                  </span>
                </span>
              </label>
            </li>
          ))}
        </ul>
      </div>
    </Modal>
  );
}
