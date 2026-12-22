// Bug reports, feature requests and fix requests. Everyone can send one; the owner reads them here,
// and Kivo sends each one to its developers by itself.
// The assistants file them too (report_issue), and Kivo files one by itself when an assistant run fails.
import { useEffect, useMemo, useState } from 'react';
import { Check, Copy, ExternalLink, RotateCcw, Trash2 } from 'lucide-react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import Select from '../../components/ui/Select';
import { toast } from '../../components/ui/Toast';
import {
  addReport, deleteReport, listReports, openReportOnGithub, Report, ReportKind, REPORT_KINDS, REPORT_SOURCE, setReportStatus,
  submitReport,
} from '../../lib/agent';
import { isRemoteClient } from '../../lib/runtime';

type Filter = 'open' | 'done' | 'all';

const field =
  'w-full rounded-md border border-line bg-card px-3 py-2 text-sm text-heading placeholder:text-dim focus-visible:outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20';

const kindLabel = (kind: ReportKind) => REPORT_KINDS.find((k) => k.id === kind)?.label ?? kind;
const when = (iso: string) => new Date(iso).toLocaleString('id-ID', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

/** All reports as text a developer can paste anywhere. */
export function reportsToMarkdown(reports: Report[]): string {
  return reports
    .map((r) => {
      const meta = [kindLabel(r.kind), REPORT_SOURCE[r.source], r.provider, `v${r.app_version}`, when(r.created_at), r.count > 1 ? `${r.count}x` : '']
        .filter(Boolean)
        .join(' | ');
      return `## ${r.title}\n${r.status === 'done' ? '(selesai) ' : ''}${meta}\n\n${r.details || '(tanpa detail)'}\n`;
    })
    .join('\n');
}

interface Props {
  /** Null on the sign-in screen: anyone can report there, with no account. */
  token: string | null;
  owner: boolean;
  onClose: () => void;
  /** Text already filled in, e.g. from the chat answer being reported. Nothing is sent until the button is pressed. */
  draft?: { title: string; details: string };
}

export default function ReportsModal({ token, owner, onClose, draft }: Props) {
  const [reports, setReports] = useState<Report[] | null>(null);
  const [error, setError] = useState('');
  const [filter, setFilter] = useState<Filter>('open');
  const [kind, setKind] = useState<ReportKind>('bug');
  const [title, setTitle] = useState(draft?.title ?? '');
  const [details, setDetails] = useState(draft?.details ?? '');
  const [sending, setSending] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState('');
  // The GitHub page is opened by the PC that holds the report.
  const holdsReports = !isRemoteClient();

  const load = () => {
    if (!owner || !token) return;
    listReports(token)
      .then((list) => {
        setReports(list);
        setError('');
      })
      .catch((e) => setError(String(e)));
  };
  useEffect(load, [owner, token]); // eslint-disable-line react-hooks/exhaustive-deps

  const shown = useMemo(() => (reports ?? []).filter((r) => filter === 'all' || r.status === filter), [reports, filter]);

  const send = async () => {
    setSending(true);
    try {
      if (token) await addReport(token, kind, title, details);
      else await submitReport(kind, title, details);
      toast.success('Laporan terkirim');
      setTitle('');
      setDetails('');
      load();
    } catch (e) {
      toast.error('Gagal mengirim laporan', String(e));
    } finally {
      setSending(false);
    }
  };

  const act = async (job: Promise<void> | null) => {
    if (!job) return;
    try {
      await job;
      load();
    } catch (e) {
      toast.error(String(e));
    }
  };

  const copyAll = async () => {
    try {
      await navigator.clipboard.writeText(reportsToMarkdown(shown));
      toast.success('Laporan disalin', `${shown.length} laporan, format Markdown`);
    } catch {
      toast.error('Gagal menyalin');
    }
  };

  return (
    <Modal
      title="Lapor masalah"
      subtitle="Bug, permintaan fitur, dan perbaikan"
      onClose={onClose}
      size="2xl"
      footer={
        <>
          {owner && (
            <Button variant="outline" size="sm" onClick={copyAll} disabled={shown.length === 0}>
              <Copy size={13} /> Salin sebagai Markdown
            </Button>
          )}
          <Button size="sm" onClick={onClose}>Tutup</Button>
        </>
      }
    >
      <div className="space-y-5">
        <section className="space-y-2">
          <h3 className="text-sm font-bold text-heading">Kirim laporan</h3>
          <p className="text-xs text-dim">
            {draft
              ? 'Isi chat di bawah ikut terkirim. Tambahkan apa yang salah, dan hapus yang tidak perlu.'
              : token ? 'Kivo mengirim laporan ke pengembang secara otomatis.' : 'Tidak perlu akun. Laporan dikirim ke pemilik toko dan pengembang.'}
          </p>
          <Select
            ariaLabel="Jenis laporan"
            value={kind}
            onChange={(v) => setKind(v as ReportKind)}
            options={REPORT_KINDS.map((k) => ({ value: k.id, label: k.label }))}
          />
          <input
            className={field}
            aria-label="Judul laporan"
            placeholder="Judul singkat"
            maxLength={120}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
          <textarea
            className={`${field} resize-y ${draft ? 'min-h-52' : 'min-h-20'}`}
            aria-label="Detail laporan"
            placeholder="Apa yang terjadi, apa yang diharapkan, langkah-langkahnya"
            maxLength={4000}
            value={details}
            onChange={(e) => setDetails(e.target.value)}
          />
          <Button size="sm" onClick={send} loading={sending} disabled={!title.trim()}>Kirim laporan</Button>
        </section>

        {owner ? (
          <section className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-sm font-bold text-heading">Laporan masuk</h3>
              <div className="w-40">
                <Select
                  ariaLabel="Saring laporan"
                  value={filter}
                  onChange={(v) => setFilter(v as Filter)}
                  options={[
                    { value: 'open', label: 'Terbuka' },
                    { value: 'done', label: 'Selesai' },
                    { value: 'all', label: 'Semua' },
                  ]}
                />
              </div>
            </div>
            {error && <p className="text-xs text-danger bg-danger-soft rounded-lg px-3 py-2 break-words" role="alert">{error}</p>}
            {!error && reports === null && <p className="text-xs text-dim" role="status">Memuat laporan...</p>}
            {reports && shown.length === 0 && (
              <p className="text-xs text-dim py-4">
                {filter === 'open' ? 'Tidak ada laporan yang terbuka.' : filter === 'done' ? 'Belum ada laporan yang selesai.' : 'Belum ada laporan.'}
              </p>
            )}
            <ul className="divide-y divide-line">
              {shown.map((r) => (
                <li key={r.id} className="py-3 space-y-1.5">
                  <div className="flex items-start gap-2">
                    <div className="min-w-0 flex-1">
                      <p className={`text-sm font-semibold break-words ${r.status === 'done' ? 'text-dim line-through' : 'text-heading'}`}>{r.title}</p>
                      <p className="text-[11px] text-dim">
                        {kindLabel(r.kind)} · {REPORT_SOURCE[r.source]}
                        {r.reporter ? ` (${r.reporter})` : ''}
                        {r.provider ? ` · ${r.provider}` : ''} · v{r.app_version} · {when(r.created_at)}
                        {r.count > 1 ? ` · terjadi ${r.count} kali` : ''}
                        {r.sent_at ? ' · terkirim ke pengembang' : ' · belum terkirim'}
                      </p>
                    </div>
                    {holdsReports && <button
                      type="button"
                      aria-label={`Buka ${r.title} di GitHub sebagai issue baru`}
                      title="Buka di GitHub sebagai issue baru (belum terkirim sebelum kamu menekan Submit di sana)"
                      onClick={() => act(token ? openReportOnGithub(token, r.id) : null)}
                      className="p-2 rounded-md text-dim hover:text-heading hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                    >
                      <ExternalLink size={14} aria-hidden="true" />
                    </button>}
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => act(token ? setReportStatus(token, r.id, r.status === 'open' ? 'done' : 'open') : null)}
                    >
                      {r.status === 'open' ? <><Check size={13} /> Selesai</> : <><RotateCcw size={13} /> Buka lagi</>}
                    </Button>
                    {confirmDelete === r.id ? (
                      <Button variant="danger" size="sm" onClick={() => act(token ? deleteReport(token, r.id) : null).then(() => setConfirmDelete(''))}>
                        Yakin hapus?
                      </Button>
                    ) : (
                      <button
                        type="button"
                        aria-label={`Hapus laporan ${r.title}`}
                        onClick={() => setConfirmDelete(r.id)}
                        className="p-2 rounded-md text-dim hover:text-danger hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                      >
                        <Trash2 size={14} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                  {r.details && <p className="text-xs text-body whitespace-pre-wrap break-words max-h-40 overflow-y-auto custom-scrollbar">{r.details}</p>}
                </li>
              ))}
            </ul>
          </section>
        ) : (
          <p className="text-xs text-dim">Laporan yang masuk hanya dibaca oleh pemilik toko.</p>
        )}
      </div>
    </Modal>
  );
}
