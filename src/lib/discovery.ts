// Finds Kivo cashier PCs on the same Wi-Fi. Runs on this device itself, never through a main PC.
import { invoke } from '@tauri-apps/api/core';
import { isTauri } from './runtime';

export interface FoundHost {
  device_name: string;
  ip_address: string;
  http_port: number;
  role: string;
}

/** Empty in a plain browser (it cannot look around the network) or when nothing answers. */
export async function discoverHosts(): Promise<FoundHost[]> {
  if (!isTauri()) return [];
  try {
    const hosts = await invoke<FoundHost[] | null>('discover_kivo_hosts');
    return Array.isArray(hosts) ? hosts : [];
  } catch {
    return [];
  }
}

export const hostAddress = (h: FoundHost) => `http://${h.ip_address}:${h.http_port}`;
