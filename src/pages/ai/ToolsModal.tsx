import { useEffect, useState } from 'react';
import Modal from '../../components/ui/Modal';
import Button from '../../components/ui/Button';
import { listMcpTools } from '../../lib/api';
import type { Mode } from '../../lib/agent';

export const QUICK_COMMANDS = [
  { label: 'Ringkasan penjualan hari ini', prompt: 'Tampilkan ringkasan penjualan hari ini.' },
  { label: 'Cek stok menipis', prompt: 'Barang apa saja yang stoknya di bawah batas minimum? Sarankan jumlah pesan ulang.' },
  { label: 'Barang hampir kedaluwarsa', prompt: 'Barang apa saja yang akan kedaluwarsa dalam 60 hari?' },
  { label: 'Ide promo bundle', prompt: 'Rekomendasikan promo bundle dari produk terlaris.' },
  { label: 'Cek harga pasar', prompt: 'Cari di internet harga pasaran untuk 5 produk terlaris saya dan bandingkan dengan harga jual saya.' },
  { label: 'Input banyak barang', prompt: 'Tambah barang baru:\n1. Paracetamol 500mg | harga 5000 | modal 3000 | stok 50 | kategori Obat' },
];

interface Props {
  initialTab: 'commands' | 'tools';
  /** Slash commands the chosen CLI reported. */
  commands: string[];
  mode: Mode;
  disabledTools: string[];
  onDisabledToolsChange: (tools: string[]) => void;
  onPick: (prompt: string) => void;
  onClose: () => void;
}

const isReadTool = (name: string) => /^(get|search|list)_/.test(name);

export default function ToolsModal({ initialTab, commands, mode, disabledTools, onDisabledToolsChange, onPick, onClose }: Props) {
  const [tab, setTab] = useState(initialTab);
  const [tools, setTools] = useState<{ name: string; description: string }[]>([]);
  const [filter, setFilter] = useState('');
  const canWrite = mode === 'store' || mode === 'full';

  useEffect(() => {
    listMcpTools().then(setTools).catch(console.error);
  }, []);

  const match = (s: string) => s.toLowerCase().includes(filter.toLowerCase());
  const toggle = (name: string) =>
    onDisabledToolsChange(
      disabledTools.includes(name) ? disabledTools.filter((t) => t !== name) : [...disabledTools, name],
    );

  const row = 'w-full text-left px-2.5 py-2 rounded-lg hover:bg-muted cursor-pointer';

  return (
    <Modal title="Alat & perintah" onClose={onClose} size="lg">
      <div className="space-y-3">
        <div className="flex gap-1 bg-muted p-1 rounded-lg" role="tablist">
          {(['commands', 'tools'] as const).map((t) => (
            <button
              key={t}
              type="button"
              role="tab"
              aria-selected={tab === t}
              onClick={() => setTab(t)}
              className={`flex-1 h-8 rounded-md text-xs font-semibold cursor-pointer ${tab === t ? 'bg-card text-heading' : 'text-dim hover:text-heading'}`}
            >
              {t === 'commands' ? 'Perintah' : `Alat toko (${tools.length - disabledTools.length} aktif)`}
            </button>
          ))}
        </div>
        <input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Cari..."
          aria-label="Cari alat atau perintah"
          className="w-full h-9 bg-input border border-line rounded-lg px-3 text-sm text-heading focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20"
        />

        <div className="h-80 overflow-y-auto custom-scrollbar space-y-0.5">
          {tab === 'commands' ? (
            <>
              {QUICK_COMMANDS.filter((c) => match(c.label)).map((c) => (
                <button key={c.label} type="button" className={row} onClick={() => onPick(c.prompt)}>
                  <span className="text-sm font-medium text-heading">{c.label}</span>
                </button>
              ))}
              {commands.filter(match).length > 0 && (
                <p className="px-2.5 pt-3 pb-1 text-xs font-semibold text-dim">Perintah dari CLI</p>
              )}
              {commands.filter(match).map((c) => (
                <button key={c} type="button" className={row} onClick={() => onPick(`/${c} `)}>
                  <span className="text-sm font-mono text-heading">/{c}</span>
                </button>
              ))}
              {commands.length === 0 && (
                <p className="px-2.5 pt-3 text-xs text-dim">Perintah garis miring (/) muncul setelah chat pertama dengan Claude Code.</p>
              )}
            </>
          ) : (
            tools
              .filter((t) => match(t.name) || match(t.description))
              .map((t) => {
                const locked = !canWrite && !isReadTool(t.name);
                return (
                  <label key={t.name} className={`flex gap-2.5 items-start px-2.5 py-2 rounded-lg ${locked ? 'opacity-40' : 'hover:bg-muted cursor-pointer'}`}>
                    <input
                      type="checkbox"
                      disabled={locked}
                      checked={!locked && !disabledTools.includes(t.name)}
                      onChange={() => toggle(t.name)}
                      className="mt-0.5 accent-primary"
                    />
                    <span className="min-w-0">
                      <span className="block text-sm font-medium text-heading">
                        {t.name.replace(/_/g, ' ')}
                        {!isReadTool(t.name) && <span className="ml-1.5 text-[11px] font-semibold text-warning">mengubah data</span>}
                      </span>
                      <span className="block text-xs text-dim line-clamp-2">{t.description}</span>
                    </span>
                  </label>
                );
              })
          )}
        </div>

        {tab === 'tools' && disabledTools.length > 0 && (
          <Button variant="outline" size="sm" onClick={() => onDisabledToolsChange([])}>
            Aktifkan semua
          </Button>
        )}
      </div>
    </Modal>
  );
}
