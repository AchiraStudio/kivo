// Daily tasks: a message sent to an assistant at a set time, with the answer e-mailed (e.g. the day's sales report).
// Owner only. Kivo has to be open at that time; a task missed while it was closed runs when Kivo opens that day.
import { useEffect, useState } from 'react';
import { Mail, Pencil, Play, Trash2 } from 'lucide-react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import Select from '../../components/ui/Select';
import { toast } from '../../components/ui/Toast';
import {
  cheapestPick, deleteTask, EFFORT_LABEL, effortsFor, EmailSettings, getEmailSettings, listTasks, PROVIDERS, ProviderInfo,
  runTaskNow, saveEmailSettings, saveTask, SALES_REPORT_PROMPT, Task, testEmail,
} from '../../lib/agent';

const DAYS = ['Sen', 'Sel', 'Rab', 'Kam', 'Jum', 'Sab', 'Min'];

const field =
  'w-full rounded-md border border-line bg-card px-3 py-2 text-sm text-heading placeholder:text-dim focus-visible:outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20';

const label = (text: string) => <span className="text-xs font-semibold text-heading">{text}</span>;

const when = (iso: string) => (iso ? new Date(iso).toLocaleString('id-ID', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : '');
const schedule = (t: Task) => `${t.days.length === 0 || t.days.length === 7 ? 'Setiap hari' : t.days.map((d) => DAYS[d]).join(', ')} pukul ${t.time}`;

const blank = (providers: ProviderInfo[]): Partial<Task> => {
  const first = providers.find((p) => p.installed && p.signed_in) ?? providers.find((p) => p.installed);
  const id = first?.id ?? 'claude';
  const pick = cheapestPick(id, first?.models);
  return { name: '', prompt: '', provider: id, model: pick.model, effort: pick.effort, time: '08:00', days: [], email_to: '', enabled: true };
};

function EmailBox({ token }: { token: string }) {
  const [saved, setSaved] = useState<EmailSettings | null>(null);
  const [form, setForm] = useState({ host: '', port: 587, username: '', password: '', from: '', security: 'starttls' });
  const [testTo, setTestTo] = useState('');
  const [busy, setBusy] = useState('');

  useEffect(() => {
    getEmailSettings(token)
      .then((s) => {
        setSaved(s);
        setForm({ host: s.host, port: s.port || 587, username: s.username, password: '', from: s.from, security: s.security || 'starttls' });
      })
      .catch((e) => toast.error(String(e)));
  }, [token]);

  const save = async () => {
    setBusy('save');
    try {
      await saveEmailSettings(token, form);
      toast.success('Pengaturan email tersimpan');
      setSaved(await getEmailSettings(token));
      setForm((f) => ({ ...f, password: '' }));
    } catch (e) {
      toast.error('Gagal menyimpan', String(e));
    } finally {
      setBusy('');
    }
  };

  const test = async () => {
    setBusy('test');
    try {
      await testEmail(token, testTo);
      toast.success('Email percobaan terkirim', testTo);
    } catch (e) {
      toast.error('Email gagal terkirim', String(e));
    } finally {
      setBusy('');
    }
  };

  return (
    <details className="rounded-lg border border-line">
      <summary className="cursor-pointer select-none px-3 py-2.5 text-sm font-semibold text-heading flex items-center gap-2">
        <Mail size={14} aria-hidden="true" /> Email pengirim
        <span className="text-xs font-normal text-dim">{saved?.host ? `${saved.host}` : 'belum diisi'}</span>
      </summary>
      <div className="px-3 pb-3 space-y-2">
        <p className="text-xs text-dim">
          Kivo mengirim lewat akun email milik toko (SMTP). Untuk Gmail: smtp.gmail.com, port 587, STARTTLS, dan sandi aplikasi (bukan sandi biasa).
        </p>
        <div className="grid grid-cols-3 gap-2">
          <label className="col-span-2 space-y-1">{label('Server SMTP')}<input className={field} value={form.host} onChange={(e) => setForm({ ...form, host: e.target.value })} placeholder="smtp.gmail.com" /></label>
          <label className="space-y-1">{label('Port')}<input className={field} type="number" value={form.port} onChange={(e) => setForm({ ...form, port: Number(e.target.value) })} /></label>
          <label className="space-y-1">{label('Pengaman')}
            <Select ariaLabel="Pengaman" value={form.security} onChange={(v) => setForm({ ...form, security: v })} options={[{ value: 'starttls', label: 'STARTTLS' }, { value: 'tls', label: 'TLS' }, { value: 'none', label: 'Tanpa (hanya localhost)' }]} />
          </label>
          <label className="col-span-2 space-y-1">{label('Nama pengguna')}<input className={field} value={form.username} onChange={(e) => setForm({ ...form, username: e.target.value })} autoComplete="off" /></label>
          <label className="col-span-2 space-y-1">{label('Sandi')}
            <input className={field} type="password" value={form.password} onChange={(e) => setForm({ ...form, password: e.target.value })} placeholder={saved?.hasPassword ? 'Tersimpan, kosongkan untuk tetap' : ''} autoComplete="new-password" />
          </label>
          <label className="col-span-3 space-y-1">{label('Alamat pengirim')}<input className={field} value={form.from} onChange={(e) => setForm({ ...form, from: e.target.value })} placeholder="Toko Saya <toko@gmail.com>" /></label>
        </div>
        <div className="flex flex-wrap items-end gap-2">
          <Button size="sm" onClick={save} loading={busy === 'save'} disabled={!form.host.trim() || !form.from.trim()}>Simpan</Button>
          <input className={`${field} !w-56`} aria-label="Email tujuan percobaan" placeholder="Kirim percobaan ke..." value={testTo} onChange={(e) => setTestTo(e.target.value)} />
          <Button variant="outline" size="sm" onClick={test} loading={busy === 'test'} disabled={!testTo.trim() || !saved?.host}>Kirim email percobaan</Button>
        </div>
      </div>
    </details>
  );
}

function TaskForm({ draft, providers, onChange, onSave, onCancel, saving }: {
  draft: Partial<Task>; providers: ProviderInfo[]; onChange: (t: Partial<Task>) => void; onSave: () => void; onCancel: () => void; saving: boolean;
}) {
  const provider = providers.find((p) => p.id === draft.provider);
  const model = provider?.models.find((m) => m.id === draft.model);
  const efforts = effortsFor(draft.provider ?? 'claude', model);
  const days = draft.days ?? [];
  return (
    <section className="space-y-3 rounded-lg border border-line p-3">
      <h3 className="text-sm font-bold text-heading">{draft.id ? 'Ubah tugas' : 'Tugas baru'}</h3>
      <label className="block space-y-1">{label('Nama')}<input className={field} value={draft.name ?? ''} maxLength={80} onChange={(e) => onChange({ ...draft, name: e.target.value })} placeholder="Laporan penjualan harian" /></label>
      <label className="block space-y-1">
        <span className="flex items-center justify-between">
          {label('Perintah untuk asisten')}
          <button type="button" className="text-xs font-semibold text-primary-text hover:underline cursor-pointer" onClick={() => onChange({ ...draft, prompt: SALES_REPORT_PROMPT, name: draft.name || 'Laporan penjualan harian' })}>
            Pakai contoh laporan penjualan
          </button>
        </span>
        <textarea className={`${field} min-h-28 resize-y`} value={draft.prompt ?? ''} onChange={(e) => onChange({ ...draft, prompt: e.target.value })} placeholder="Apa yang harus dikerjakan asisten setiap kali" />
      </label>
      <div className="grid grid-cols-2 gap-2">
        <label className="space-y-1">{label('Jam (waktu PC ini)')}<input className={field} type="time" value={draft.time ?? '08:00'} onChange={(e) => onChange({ ...draft, time: e.target.value })} /></label>
        <div className="space-y-1">
          {label('Hari')}
          <div className="flex flex-wrap gap-1" role="group" aria-label="Hari">
            {DAYS.map((d, i) => (
              <button
                key={d}
                type="button"
                aria-pressed={days.includes(i)}
                onClick={() => onChange({ ...draft, days: days.includes(i) ? days.filter((x) => x !== i) : [...days, i] })}
                className={`h-8 px-2 rounded-md text-xs font-semibold border cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${days.includes(i) ? 'bg-primary-soft border-primary text-primary-text' : 'border-line text-body hover:bg-muted'}`}
              >
                {d}
              </button>
            ))}
          </div>
          <p className="text-[11px] text-dim">{days.length === 0 ? 'Tidak ada yang dipilih berarti setiap hari.' : ''}</p>
        </div>
        <Select
          ariaLabel="Asisten"
          value={draft.provider ?? 'claude'}
          onChange={(v) => {
            const info = providers.find((p) => p.id === v);
            const pick = cheapestPick(v as Task['provider'], info?.models);
            onChange({ ...draft, provider: v as Task['provider'], model: pick.model, effort: pick.effort });
          }}
          options={providers.filter((p) => p.installed).map((p) => ({ value: p.id, label: PROVIDERS[p.id].name }))}
        />
        <Select
          ariaLabel="Model"
          value={draft.model ?? ''}
          onChange={(v) => {
            const m = provider?.models.find((x) => x.id === v);
            const list = effortsFor(draft.provider ?? 'claude', m);
            onChange({ ...draft, model: v, effort: list.includes('medium') ? 'medium' : list[0] ?? '' });
          }}
          options={(provider?.models ?? []).map((m) => ({ value: m.id, label: `Model: ${m.label}` }))}
          placeholder="Model: Bawaan"
        />
        <Select
          ariaLabel="Effort"
          value={draft.effort ?? ''}
          onChange={(v) => onChange({ ...draft, effort: v })}
          options={efforts.map((e) => ({ value: e, label: `Effort: ${EFFORT_LABEL[e] ?? e}` }))}
          placeholder="Effort: Bawaan"
        />
      </div>
      <label className="block space-y-1">{label('Kirim hasilnya ke email (pisahkan dengan koma, boleh kosong)')}<input className={field} value={draft.email_to ?? ''} onChange={(e) => onChange({ ...draft, email_to: e.target.value })} placeholder="pemilik@gmail.com" /></label>
      <label className="flex items-center gap-2 text-xs font-semibold text-heading cursor-pointer">
        <input type="checkbox" className="accent-primary" checked={draft.enabled ?? true} onChange={(e) => onChange({ ...draft, enabled: e.target.checked })} />
        Aktif
      </label>
      <div className="flex gap-2">
        <Button size="sm" onClick={onSave} loading={saving}>Simpan tugas</Button>
        <Button variant="outline" size="sm" onClick={onCancel}>Batal</Button>
      </div>
    </section>
  );
}

const STATUS_TEXT: Record<string, string> = { ok: 'Berhasil', warn: 'Selesai, email gagal', error: 'Gagal', running: 'Sedang berjalan...' };

export default function TasksModal({ token, providers, onClose }: { token: string; providers: ProviderInfo[]; onClose: () => void }) {
  const [tasks, setTasks] = useState<Task[] | null>(null);
  const [error, setError] = useState('');
  const [draft, setDraft] = useState<Partial<Task> | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState('');

  const load = () =>
    listTasks(token)
      .then((list) => {
        setTasks(list);
        setError('');
      })
      .catch((e) => setError(String(e)));

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 4000); // picks up a finished run
    return () => clearInterval(timer);
  }, [token]); // eslint-disable-line react-hooks/exhaustive-deps

  const save = async () => {
    if (!draft) return;
    setSaving(true);
    try {
      await saveTask(token, draft);
      toast.success('Tugas tersimpan');
      setDraft(null);
      void load();
    } catch (e) {
      toast.error('Gagal menyimpan tugas', String(e));
    } finally {
      setSaving(false);
    }
  };

  const act = async (job: Promise<unknown>, done?: string) => {
    try {
      await job;
      if (done) toast.success(done);
      void load();
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <Modal title="Tugas harian" subtitle="Asisten bekerja sendiri setiap hari, hasilnya bisa dikirim ke email" onClose={onClose} size="3xl" footer={<Button size="sm" onClick={onClose}>Tutup</Button>}>
      <div className="space-y-4">
        <p className="text-xs text-dim">
          Kivo harus terbuka pada jamnya. Tugas yang terlewat berjalan saat Kivo dibuka di hari yang sama. Tugas hanya membaca data toko, tidak mengubah apa pun.
        </p>
        <EmailBox token={token} />

        {draft ? (
          <TaskForm draft={draft} providers={providers} onChange={setDraft} onSave={save} onCancel={() => setDraft(null)} saving={saving} />
        ) : (
          <div className="flex justify-end">
            <Button size="sm" onClick={() => setDraft(blank(providers))}>Tugas baru</Button>
          </div>
        )}

        {error && <p className="text-xs text-danger bg-danger-soft rounded-lg px-3 py-2 break-words" role="alert">{error}</p>}
        {!error && tasks === null && <p className="text-xs text-dim" role="status">Memuat tugas...</p>}
        {tasks && tasks.length === 0 && !draft && <p className="text-xs text-dim py-2">Belum ada tugas. Buat satu, misalnya laporan penjualan harian ke email.</p>}
        <ul className="divide-y divide-line">
          {(tasks ?? []).map((t) => (
            <li key={t.id} className="py-3 space-y-1.5">
              <div className="flex items-start gap-2">
                <div className="min-w-0 flex-1">
                  <p className={`text-sm font-semibold break-words ${t.enabled ? 'text-heading' : 'text-dim'}`}>{t.name}{t.enabled ? '' : ' (nonaktif)'}</p>
                  <p className="text-[11px] text-dim">
                    {schedule(t)} · {PROVIDERS[t.provider]?.name ?? t.provider}
                    {t.email_to ? ` · ${t.email_to}` : ''}
                  </p>
                  {t.last_status && (
                    <p className={`text-[11px] ${t.last_status === 'error' ? 'text-danger' : t.last_status === 'warn' ? 'text-warning' : 'text-dim'}`}>
                      {STATUS_TEXT[t.last_status]}
                      {t.last_run_at ? ` · ${when(t.last_run_at)}` : ''}
                      {t.last_message ? ` · ${t.last_message}` : ''}
                    </p>
                  )}
                </div>
                <Button variant="outline" size="sm" disabled={t.last_status === 'running'} onClick={() => act(runTaskNow(token, t.id), 'Tugas dimulai')}>
                  <Play size={13} /> Jalankan sekarang
                </Button>
                <button type="button" aria-label={`Ubah ${t.name}`} onClick={() => setDraft(t)} className="p-2 rounded-md text-dim hover:text-heading hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary">
                  <Pencil size={14} aria-hidden="true" />
                </button>
                {confirmDelete === t.id ? (
                  <Button variant="danger" size="sm" onClick={() => act(deleteTask(token, t.id)).then(() => setConfirmDelete(''))}>Yakin hapus?</Button>
                ) : (
                  <button type="button" aria-label={`Hapus ${t.name}`} onClick={() => setConfirmDelete(t.id)} className="p-2 rounded-md text-dim hover:text-danger hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary">
                    <Trash2 size={14} aria-hidden="true" />
                  </button>
                )}
              </div>
              {t.last_result && (
                <details className="text-xs">
                  <summary className="cursor-pointer text-primary-text font-semibold">Lihat hasil terakhir</summary>
                  <pre className="mt-1 whitespace-pre-wrap break-words font-sans text-body max-h-64 overflow-y-auto custom-scrollbar">{t.last_result}</pre>
                </details>
              )}
            </li>
          ))}
        </ul>
      </div>
    </Modal>
  );
}
