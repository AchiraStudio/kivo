// Asks the user before the assistant changes anything. One card holds everything that is waiting,
// so a bulk edit or several parallel changes are answered with one click.
import { ShieldCheck } from 'lucide-react';
import Button from '../../components/ui/Button';
import type { Approval, ApprovalScope } from '../../lib/agent';

export default function ApprovalCard({ items, onAnswer }: {
  items: Approval[];
  onAnswer: (ids: string[], approve: boolean, scope: ApprovalScope) => void;
}) {
  if (!items.length) return null;
  const ids = items.map((i) => i.id);
  const total = items.reduce((n, i) => n + i.count, 0);
  const canRemember = items.every((i) => !i.destructive);
  const sameTool = items.every((i) => i.tool === items[0].tool);
  return (
    <div role="alertdialog" aria-label="Persetujuan perubahan data" className="mb-2 rounded-2xl border border-primary/40 bg-card px-4 py-3 shadow-sm">
      <div className="flex items-center gap-2 text-sm font-bold text-heading">
        <ShieldCheck size={16} className="text-primary-text" aria-hidden="true" />
        AI ingin mengubah data{items.length > 1 || total > 1 ? ` (${total} perubahan)` : ''}
      </div>
      <ul className="mt-2 space-y-2 max-h-56 overflow-y-auto">
        {items.map((i) => (
          <li key={i.id} className="text-xs">
            <p className={`font-semibold ${i.destructive ? 'text-danger' : 'text-heading'}`}>{i.title}</p>
            {i.lines.length > 0 && (
              <ul className="mt-0.5 text-dim list-disc pl-4 space-y-0.5">
                {i.lines.map((l, n) => (
                  <li key={n} className="break-words">{l}</li>
                ))}
                {i.more > 0 && <li className="list-none -ml-4 italic">dan {i.more} lainnya…</li>}
              </ul>
            )}
          </li>
        ))}
      </ul>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button size="sm" onClick={() => onAnswer(ids, true, canRemember ? 'tool' : 'once')} autoFocus>
          {canRemember ? (sameTool ? 'Setujui' : 'Setujui semua ini') : 'Setujui'}
        </Button>
        {canRemember && (
          <Button size="sm" variant="outline" onClick={() => onAnswer(ids, true, 'all')}>
            Setujui semua di balasan ini
          </Button>
        )}
        <Button size="sm" variant="ghost" onClick={() => onAnswer(ids, false, 'once')}>
          Tolak
        </Button>
      </div>
      <p className="mt-2 text-[11px] text-dim">
        {canRemember
          ? 'Setuju sekali berlaku untuk perubahan sejenis sampai balasan ini selesai. Menghapus selalu ditanya.'
          : 'Penghapusan dan pembatalan selalu ditanya satu per satu.'}
      </p>
    </div>
  );
}
