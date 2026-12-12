// Online access: open this PC to the internet, or connect to a main PC by its link.
// Runs on this PC only (never forwarded to a main PC).
import { invoke } from '@tauri-apps/api/core';
import type { LanConnectionTestResult } from './api';

export type TunnelPhase = 'off' | 'downloading' | 'starting' | 'on';

export interface OnlineStatus {
  phase: TunnelPhase;
  /** Link to share; empty until the tunnel is on. */
  link: string;
  /** Same key, for a PC on the same Wi-Fi. */
  wifiLink: string;
  /** For phones and browsers: no right to copy or sync the database. */
  phoneLink: string;
  error: string;
  fixedUrl: string;
  hasTunnelToken: boolean;
  autoStart: boolean;
}

export const getOnlineStatus = (token: string) => invoke<OnlineStatus>('online_status', { token });
export const startOnline = (token: string) => invoke<void>('online_start', { token });
export const stopOnline = (token: string) => invoke<void>('online_stop', { token });
export const newOnlineKey = (token: string) => invoke<void>('online_new_key', { token });
/** `tunnelToken`: undefined keeps the saved one, an empty string removes it. */
export const saveOnlineSettings = (token: string, autoStart: boolean, fixedUrl: string, tunnelToken?: string) =>
  invoke<void>('online_save_settings', { token, autoStart, fixedUrl, tunnelToken: tunnelToken ?? null });
export const connectByLink = (token: string, link: string) =>
  invoke<LanConnectionTestResult>('online_connect', { token, link });
export const copyMainDatabase = (token: string) => invoke<{ items: number; sales: number }>('online_copy_database', { token });
export const restartApp = () => invoke<void>('restart_app');
