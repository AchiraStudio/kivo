// Owner-only: the defaults for new chats, and which models / efforts / modes are locked for this PC
// and for each user.
import { useState } from 'react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import Select from '../../components/ui/Select';
import { toast } from '../../components/ui/Toast';
import {
  Access, Choice, EFFORT_LABEL, Mode, MODES, Policy, PROVIDER_IDS, PROVIDERS, ProviderId, ProviderInfo, Rule,
  CHEAP_EFFORTS, cheapestModels, effortsFor, setPolicy,
} from '../../lib/agent';

const EMPTY_RULE: Rule = { models: null, efforts: null, modes: null };
const ALL_EFFORTS = ['', 'none', 'low', 'medium', 'high', 'xhigh', 'max'];

interface Option { value: string; label: string }

/** One lockable list: off means everything is allowed, on means only the ticked ones. */
function Lockable({ title, options, value, onChange }: {
  title: string;
  options: Option[];
  value: string[] | null;
  onChange: (v: string[] | null) => void;
}) {
  return (
    <div className="border border-line rounded-lg p-3 space-y-2">
      <label className="flex items-center gap-2 text-sm font-semibold text-heading cursor-pointer">
        <input
          type="checkbox"
          className="accent-primary"
          checked={value !== null}
          onChange={(e) => onChange(e.target.checked ? options.map((o) => o.value) : null)}
        />
        Batasi {title}
      </label>
      {value !== null && (
        <>
          <p className="text-xs text-dim">Yang tidak dicentang akan berwarna abu-abu dan tidak bisa dipilih.</p>
          <div className="grid grid-cols-2 gap-x-3 gap-y-1 max-h-40 overflow-y-auto custom-scrollbar">
            {options.map((o) => (
              <label key={o.value} className="flex items-center gap-2 text-xs text-body cursor-pointer min-w-0">
                <input
                  type="checkbox"
                  className="accent-primary"
                  checked={value.includes(o.value)}
                  onChange={(e) =>
                    onChange(e.target.checked ? [...value, o.value] : value.filter((v) => v !== o.value))
                  }
                />
                <span className="truncate">{o.label}</span>
              </label>
            ))}
          </div>
          {value.length === 0 && <p className="text-xs text-danger">Tidak ada yang dicentang: AI tidak bisa dipakai.</p>}
        </>
      )}
    </div>
  );
}

function RuleEditor({ rule, providers, onChange }: { rule: Rule; providers: ProviderInfo[]; onChange: (r: Rule) => void }) {
  const models = providers
    .filter((p) => p.installed)
    .flatMap((p) => p.models.map((m) => ({ value: `${p.id}:${m.id}`, label: `${PROVIDERS[p.id].name}: ${m.label}` })));
  const cheap = cheapestModels(providers);
  const isCheapOnly =
    !!rule.models && rule.models.length === cheap.length && cheap.every((m) => rule.models!.includes(m)) &&
    !!rule.efforts && rule.efforts.length === CHEAP_EFFORTS.length && CHEAP_EFFORTS.every((e) => rule.efforts!.includes(e));
  return (
    <div className="space-y-2">
      <Button
        variant="outline"
        size="sm"
        disabled={cheap.length === 0 || isCheapOnly}
        onClick={() => onChange({ ...rule, models: cheap, efforts: CHEAP_EFFORTS })}
        title="Mengunci ke Haiku (Claude Code) dan Hydrogen (Antigravity), effort Sedang dan Tinggi. Codex tidak dipilih karena model termurahnya tidak diketahui."
      >
        {isCheapOnly ? 'Terkunci ke model termurah' : 'Hanya model termurah (Haiku, Hydrogen), effort sedang dan tinggi'}
      </Button>
      <Lockable title="model" options={models} value={rule.models} onChange={(v) => onChange({ ...rule, models: v })} />
      <Lockable
        title="effort"
        options={ALL_EFFORTS.map((e) => ({ value: e, label: EFFORT_LABEL[e] }))}
        value={rule.efforts}
        onChange={(v) => onChange({ ...rule, efforts: v })}
      />
      <Lockable
        title="izin"
        options={MODES.map((m) => ({ value: m.id, label: m.label }))}
        value={rule.modes}
        onChange={(v) => onChange({ ...rule, modes: v as Mode[] | null })}
      />
    </div>
  );
}

export default function LockModal({ access, providers, token, onClose, onSaved }: {
  access: Access;
  providers: ProviderInfo[];
  token: string;
  onClose: () => void;
  /** Gets the new defaults when the owner changed them. */
  onSaved: (newDefaults: Choice | null) => void;
}) {
  const [policy, setDraft] = useState<Policy>(access.policy!);
  const [userId, setUserId] = useState('');
  const [saving, setSaving] = useState(false);

  const defaults: Choice = policy.defaults ?? { provider: 'claude', model: '', effort: '', mode: 'store' };
  const defaultModels = providers.find((p) => p.id === defaults.provider)?.models ?? [];
  const defaultModel = defaultModels.find((m) => m.id === defaults.model);
  const setDefaults = (patch: Partial<Choice>) => setDraft({ ...policy, defaults: { ...defaults, ...patch } });

  const userRule = userId ? policy.users[userId] : undefined;

  const save = async () => {
    setSaving(true);
    try {
      await setPolicy(token, policy);
      toast.success('Kunci dan bawaan AI tersimpan');
      const changed = JSON.stringify(policy.defaults) !== JSON.stringify(access.policy!.defaults);
      onSaved(changed ? policy.defaults : null);
      onClose();
    } catch (e) {
      toast.error(`Gagal menyimpan: ${e}`);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      title="Bawaan & kunci AI"
      subtitle={`Berlaku di PC ini (${access.deviceName})`}
      onClose={onClose}
      size="xl"
      footer={
        <>
          <Button variant="outline" size="sm" onClick={onClose}>Batal</Button>
          <Button size="sm" onClick={save} loading={saving}>Simpan</Button>
        </>
      }
    >
      <div className="space-y-5">
        <section className="space-y-2">
          <h3 className="text-sm font-bold text-heading">Bawaan untuk chat baru</h3>
          <div className="grid grid-cols-2 gap-2">
            <Select
              ariaLabel="Asisten bawaan"
              value={defaults.provider}
              onChange={(v) => setDefaults({ provider: v as ProviderId, model: '', effort: '' })}
              options={PROVIDER_IDS.map((id) => ({ value: id, label: PROVIDERS[id].name }))}
            />
            <Select
              ariaLabel="Model bawaan"
              value={defaults.model}
              onChange={(v) => setDefaults({ model: v, effort: '' })}
              options={defaultModels.map((m) => ({ value: m.id, label: `Model: ${m.label}` }))}
              placeholder="Model: Bawaan"
            />
            <Select
              ariaLabel="Effort bawaan"
              value={defaults.effort}
              onChange={(v) => setDefaults({ effort: v })}
              options={effortsFor(defaults.provider, defaultModel).map((e) => ({ value: e, label: `Effort: ${EFFORT_LABEL[e] ?? e}` }))}
              placeholder="Effort: Bawaan"
            />
          </div>
        </section>

        <section className="space-y-2">
          <h3 className="text-sm font-bold text-heading">Kunci PC ini</h3>
          <p className="text-xs text-dim">Berlaku untuk semua orang yang memakai PC ini, termasuk pemilik.</p>
          <RuleEditor rule={policy.device} providers={providers} onChange={(device) => setDraft({ ...policy, device })} />
        </section>

        <section className="space-y-2">
          <h3 className="text-sm font-bold text-heading">Kunci per pengguna</h3>
          <p className="text-xs text-dim">
            Tanpa aturan khusus, semua pengguna boleh meminta AI mengubah data; setiap perubahan tetap menunggu persetujuan. Kunci ke "Hanya lihat" untuk melarangnya.
          </p>
          <Select
            ariaLabel="Pengguna"
            value={userId}
            onChange={setUserId}
            placeholder="Pilih pengguna..."
            options={access.users.map((u) => ({
              value: u.id,
              label: `${u.name} (${u.role})${policy.users[u.id] ? ' · diatur' : ''}`,
            }))}
          />
          {userId && (
            <>
              <RuleEditor
                rule={userRule ?? EMPTY_RULE}
                providers={providers}
                onChange={(rule) => setDraft({ ...policy, users: { ...policy.users, [userId]: rule } })}
              />
              {userRule && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    const { [userId]: _removed, ...users } = policy.users;
                    setDraft({ ...policy, users });
                  }}
                >
                  Hapus aturan pengguna ini
                </Button>
              )}
            </>
          )}
        </section>
      </div>
    </Modal>
  );
}
