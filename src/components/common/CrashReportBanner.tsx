import { useEffect, useState } from 'react';
import { AlertTriangle } from 'lucide-react';
import Modal from '../ui/Modal';
import Button from '../ui/Button';
import { toast } from '../ui/Toast';
import { invoke } from '../../lib/api';
import { isTauri } from '../../lib/runtime';

/**
 * Shows the crash log the app wrote the last time it stopped unexpectedly. On a phone there is no
 * console and the app's folder cannot be opened, so this is the only way the real error can be
 * read, copied and sent to whoever fixes it.
 */
export default function CrashReportBanner() {
  const [log, setLog] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauri()) return;
    invoke<string | null>('get_crash_log')
      .then((text) => {
        if (typeof text === 'string' && text.trim()) setLog(text);
      })
      .catch(() => {
        // An older backend without the command, or no log: nothing to show.
      });
  }, []);

  if (!log) return null;

  const dismiss = () => {
    setLog(null);
    invoke('clear_crash_log').catch(() => {});
  };

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(log);
      toast.success('Laporan disalin', 'Tempel ke pesan untuk dikirim ke pengembang.');
    } catch {
      toast.error('Tidak bisa menyalin otomatis', 'Tekan lama pada teks laporan, lalu pilih Salin.');
    }
  };

  return (
    <Modal
      isOpen
      onClose={dismiss}
      size="lg"
      title="Kivo sempat berhenti mendadak"
      subtitle="Kirim laporan ini agar penyebabnya bisa diperbaiki"
      icon={AlertTriangle}
      iconBg="bg-danger-soft text-danger"
      footer={
        <>
          <Button variant="outline" onClick={copy}>
            Salin laporan
          </Button>
          <Button onClick={dismiss}>Tutup &amp; hapus</Button>
        </>
      }
    >
      <pre className="text-[11px] leading-relaxed font-mono text-body bg-muted/50 border border-line rounded-lg p-3 whitespace-pre-wrap break-words max-h-[50dvh] overflow-y-auto select-text">
        {log}
      </pre>
    </Modal>
  );
}
