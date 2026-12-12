// What is left of each assistant's 5 hour and weekly limits.
import { RefreshCw } from 'lucide-react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { PROVIDER_IDS, PROVIDERS, ProviderId, Usage, UsageBucket, UsageGroup } from '../../lib/agent';

const WINDOW_LABEL = { '5h': '5 jam', weekly: 'Mingguan' } as const;

const percent = (b: UsageBucket) => Math.round(b.remaining * 100);
// Colour is only a hint: the percentage is always written out next to the bar.
const tone = (b: UsageBucket) => (b.remaining < 0.15 ? 'bg-danger' : b.remaining < 0.35 ? 'bg-warning' : 'bg-primary');

export function resetIn(iso: string | null): string {
  const at = iso ? Date.parse(iso) : NaN;
  if (isNaN(at)) return '';
  const minutes = Math.round((at - Date.now()) / 60000);
  if (minutes <= 0) return 'segera pulih';
  if (minutes < 60) return `pulih ${minutes} menit lagi`;
  if (minutes < 48 * 60) return `pulih ${Math.round(minutes / 60)} jam lagi`;
  return `pulih ${new Date(at).toLocaleDateString('id-ID', { day: 'numeric', month: 'long' })}`;
}

/** The group that matters most: the one that is closest to running out. */
function tightest(usage: Usage | undefined, window: UsageBucket['window']): UsageBucket | undefined {
  return usage?.groups
    .flatMap((g) => g.buckets.filter((b) => b.window === window))
    .sort((a, b) => a.remaining - b.remaining)[0];
}

function Bar({ bucket, label }: { bucket: UsageBucket; label: string }) {
  return (
    <div
      role="meter"
      aria-label={`${label}, sisa ${percent(bucket)} persen`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent(bucket)}
      className="h-1.5 rounded-sm bg-muted-hover overflow-hidden"
    >
      <div className={`h-full ${tone(bucket)}`} style={{ width: `${Math.max(percent(bucket), 2)}%` }} />
    </div>
  );
}

/** Two thin bars under an assistant in the left column. */
export function UsageSummary({ usage }: { usage: Usage | undefined }) {
  const five = tightest(usage, '5h');
  const week = tightest(usage, 'weekly');
  if (!five && !week) return null;
  return (
    <span className="mt-1.5 grid grid-cols-[auto_1fr_auto] items-center gap-x-2 gap-y-1 text-[10px] text-dim tnum">
      {([['5 jam', five], ['Minggu', week]] as const).map(([label, bucket]) =>
        bucket ? (
          <span key={label} className="contents">
            <span>{label}</span>
            <Bar bucket={bucket} label={label} />
            <span className="text-right w-7">{percent(bucket)}%</span>
          </span>
        ) : null,
      )}
    </span>
  );
}

function Group({ group, mine }: { group: UsageGroup; mine: boolean }) {
  return (
    <section className={`rounded-lg border p-3 ${mine ? 'border-primary bg-primary-soft' : 'border-line'}`}>
      <h3 className="text-sm font-bold text-heading">
        {group.name}
        {mine && <span className="ml-2 text-[11px] font-semibold text-primary-text">model yang sedang dipakai</span>}
      </h3>
      {group.models && <p className="text-xs text-dim mt-0.5">{group.models}</p>}
      <div className="mt-3 space-y-3">
        {[...group.buckets].sort((a, b) => (a.window === b.window ? 0 : a.window === '5h' ? -1 : 1)).map((b) => (
          <div key={b.window}>
            <div className="flex items-baseline justify-between text-xs">
              <span className="font-semibold text-heading">Limit {WINDOW_LABEL[b.window]}</span>
              <span className="text-body tnum">
                sisa {percent(b)}%{resetIn(b.resets_at) && <span className="text-dim">, {resetIn(b.resets_at)}</span>}
              </span>
            </div>
            <div className="mt-1.5">
              <Bar bucket={b} label={`Limit ${WINDOW_LABEL[b.window]}`} />
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}

interface ModalProps {
  usage: Partial<Record<ProviderId, Usage>>;
  provider: ProviderId;
  /** Name of the model in use, to point out which group it belongs to. */
  modelLabel: string;
  refreshing: boolean;
  onRefresh: (p: ProviderId) => void;
  onClose: () => void;
}

export function UsageModal({ usage, provider, modelLabel, refreshing, onRefresh, onClose }: ModalProps) {
  const order = [provider, ...PROVIDER_IDS.filter((p) => p !== provider)];
  return (
    <Modal title="Pemakaian & limit" onClose={onClose} size="lg">
      <div className="space-y-5">
        {order.map((id) => {
          const u = usage[id];
          return (
            <div key={id} className="space-y-2">
              <div className="flex items-center gap-2">
                <h2 className="text-sm font-bold text-heading flex-1">{PROVIDERS[id].name}</h2>
                {u?.updated_at && (
                  <span className="text-[11px] text-dim">
                    dibaca {new Date(u.updated_at).toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' })}
                  </span>
                )}
                <Button variant="outline" size="sm" onClick={() => onRefresh(id)} loading={refreshing}>
                  <RefreshCw size={13} aria-hidden="true" /> Perbarui
                </Button>
              </div>
              {!u && <p className="text-xs text-dim">Memuat...</p>}
              {u && u.groups.length === 0 && <p className="text-xs text-dim">{u.note || 'Belum ada data.'}</p>}
              {u?.groups.map((g) => (
                <Group
                  key={g.name}
                  group={g}
                  mine={id === provider && !!modelLabel && g.models.toLowerCase().includes(modelLabel.toLowerCase())}
                />
              ))}
              {id === 'claude' && u && u.groups.length > 0 && (
                <p className="text-[11px] text-dim">Angka Claude diperbarui setiap kali menjawab. Tombol Perbarui mengirim satu pesan uji yang sangat kecil.</p>
              )}
            </div>
          );
        })}
      </div>
    </Modal>
  );
}
