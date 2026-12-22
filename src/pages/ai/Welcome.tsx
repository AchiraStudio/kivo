// What the middle of the AI window shows before a chat starts: connect an account, or pick a task.
import { ArrowUpRight, Copy, Loader2, RefreshCw } from 'lucide-react';
import Button from '../../components/ui/Button';
import { toast } from '../../components/ui/Toast';
import { greeting } from '../../lib/greeting';
import { useAuthStore } from '../../store/AuthStore';
import { login, PROVIDERS, ProviderId, ProviderInfo } from '../../lib/agent';

// Real things a shop owner asks. Text only: the words are what tells them apart.
const STARTERS = [
  { label: 'Ringkasan penjualan hari ini', prompt: 'Tampilkan ringkasan penjualan hari ini.' },
  { label: 'Barang yang stoknya menipis', prompt: 'Barang apa saja yang stoknya di bawah batas minimum? Sarankan jumlah pesan ulang.' },
  { label: 'Bandingkan harga dengan pasar', prompt: 'Cari di internet harga pasaran untuk 5 produk terlaris saya dan bandingkan dengan harga jual saya.' },
  { label: 'Tambah banyak barang sekaligus', prompt: 'Tambah barang baru:\n1. Paracetamol 500mg | harga 5000 | modal 3000 | stok 50 | kategori Obat' },
  { label: 'Cari data barang yang janggal', prompt: 'Cek data barang saya: harga jual di bawah HPP, barang tanpa harga, dan data ganda.' },
  { label: 'Laporkan masalah ke pengembang', prompt: 'Laporkan masalah ini ke pengembang Kivo: ' },
];

interface Props {
  providers: ProviderInfo[] | null;
  provider: ProviderId;
  checking: boolean;
  onRecheck: () => void;
  onPick: (prompt: string) => void;
}

export default function Welcome({ providers, provider, checking, onRecheck, onPick }: Props) {
  const name = useAuthStore((s) => s.user?.name?.split(' ')[0]);

  if (!providers) {
    return (
      <p className="flex items-center gap-2 text-sm text-dim" role="status">
        <Loader2 size={15} className="animate-spin" /> Memeriksa asisten AI di PC ini...
      </p>
    );
  }
  const meta = PROVIDERS[provider];
  const info = providers.find((p) => p.id === provider);

  if (!info?.installed) {
    return (
      <div className="w-full max-w-md space-y-3">
        <h2 className="text-xl font-bold text-heading">Pasang {meta.name}</h2>
        <p className="text-body">Buka PowerShell, tempel perintah ini, lalu tekan Enter.</p>
        <div className="flex items-center gap-2 bg-muted rounded-xl p-3 text-left">
          <code className="flex-1 text-xs font-mono text-heading break-all select-text">{meta.install}</code>
          <button
            type="button"
            className="p-2 rounded-lg text-dim hover:text-heading hover:bg-muted-hover cursor-pointer"
            aria-label="Salin perintah"
            onClick={() => {
              navigator.clipboard.writeText(meta.install);
              toast.success('Perintah disalin');
            }}
          >
            <Copy size={15} />
          </button>
        </div>
        <Button variant="outline" onClick={onRecheck} loading={checking}>
          <RefreshCw size={14} /> Sudah dipasang, cek lagi
        </Button>
      </div>
    );
  }

  if (!info.signed_in) {
    return (
      <div className="w-full max-w-md space-y-3">
        <h2 className="text-xl font-bold text-heading">Hubungkan {meta.name}</h2>
        <p className="text-body">
          Masuk dengan {meta.account} Anda sendiri. Jendela masuk akan terbuka; setelah selesai, tekan Cek lagi.
        </p>
        <div className="flex gap-2">
          <Button onClick={() => login(provider).catch((e) => toast.error(String(e)))}>Hubungkan akun</Button>
          <Button variant="outline" onClick={onRecheck} loading={checking}>
            <RefreshCw size={14} /> Cek lagi
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="w-full max-w-2xl">
      <h2 className="text-2xl font-extrabold text-heading tracking-tight">{greeting()}{name ? `, ${name}` : ''}</h2>
      <p className="mt-1 text-[13px] text-dim">
        Mau dibantu apa? {meta.name} tersambung{info.account ? ` sebagai ${info.account}` : ''}. Ada yang error? Ceritakan saja, AI bisa melaporkannya.
      </p>
      {/* The 1px gap over the line colour draws the dividers, in one column or two. */}
      <ul className="mt-5 grid gap-px sm:grid-cols-2 bg-line border-y border-line">
        {STARTERS.map(({ label, prompt }) => (
          <li key={label} className="bg-card min-w-0">
            <button
              type="button"
              onClick={() => onPick(prompt)}
              className="group w-full h-full flex items-center gap-3 px-3 py-3 text-left cursor-pointer transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary"
            >
              <span className="flex-1 min-w-0">
                <span className="block text-[13px] font-bold text-heading">{label}</span>
                <span className="block mt-0.5 text-xs text-dim truncate">{prompt.replace(/\n/g, ' ')}</span>
              </span>
              <ArrowUpRight size={15} className="shrink-0 text-dim transition-colors group-hover:text-primary" aria-hidden="true" />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
