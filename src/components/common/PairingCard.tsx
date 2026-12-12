// Main PC: the code a phone or browser types to be let in, and the switch that cuts everyone off.
import { useCallback, useEffect, useState } from 'react';
import { KeyRound, Smartphone } from 'lucide-react';
import { getLanPairing, Pairing, revokeLanDevices } from '../../lib/api';
import { isRemoteClient } from '../../lib/runtime';
import { useAuthStore } from '../../store/AuthStore';
import Button from '../ui/Button';
import ConfirmModal from '../ui/ConfirmModal';
import { toast } from '../ui/Toast';

export default function PairingCard({ revocable = false, onRevoked }: { revocable?: boolean; onRevoked?: () => void }) {
  const token = useAuthStore((s) => s.token);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [left, setLeft] = useState(0);
  const [confirm, setConfirm] = useState(false);

  const load = useCallback(async () => {
    if (!token || isRemoteClient()) return;
    try {
      const next = await getLanPairing(token);
      setPairing(next);
      setLeft(next.secondsLeft);
    } catch {
      setPairing(null); // only the owner or an admin may connect devices
    }
  }, [token]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!pairing) return;
    const id = setInterval(() => setLeft((s) => Math.max(0, s - 1)), 1000);
    return () => clearInterval(id);
  }, [pairing]);

  useEffect(() => {
    if (pairing && left === 0) load();
  }, [pairing, left, load]);

  if (!pairing) return null;

  const revoke = async () => {
    setConfirm(false);
    try {
      await revokeLanDevices(token!);
      toast.success('Semua perangkat diputus', 'Sambungkan lagi perangkat yang masih dipakai.');
      await load();
      onRevoked?.();
    } catch (e) {
      toast.error('Gagal memutus perangkat', String(e));
    }
  };

  return (
    <section className="bg-card rounded-xl border border-line p-5 space-y-3">
      <div className="flex items-start gap-3">
        <div className="w-9 h-9 rounded-lg bg-primary-soft text-primary flex items-center justify-center shrink-0">
          <Smartphone size={18} />
        </div>
        <div className="min-w-0">
          <h2 className="text-sm font-bold text-heading">Sambungkan HP atau browser</h2>
          <p className="text-xs text-dim mt-0.5">
            Buka <span className="font-mono text-heading">{pairing.address}</span> di perangkat itu, lalu ketik kode ini. Setelah itu tetap harus masuk dengan akun.
          </p>
        </div>
      </div>
      <p className="text-center font-mono text-3xl font-bold tracking-[0.2em] text-heading bg-muted/60 border border-line rounded-lg py-3 select-all">
        {pairing.code.slice(0, 4)} {pairing.code.slice(4)}
      </p>
      <p className="text-[11px] text-dim text-center tnum">
        Kode berganti dalam {Math.floor(left / 60)}:{String(left % 60).padStart(2, '0')}
      </p>
      {revocable && (
        <Button type="button" variant="outline" size="sm" onClick={() => setConfirm(true)}>
          <KeyRound size={13} /> Cabut semua perangkat
        </Button>
      )}
      {confirm && (
        <ConfirmModal
          title="Cabut semua perangkat?"
          message="Semua HP, browser, dan PC kasir lain langsung terputus sampai disambungkan lagi dengan kode atau link baru."
          confirmLabel="Cabut semua"
          variant="danger"
          onConfirm={revoke}
          onCancel={() => setConfirm(false)}
        />
      )}
    </section>
  );
}
