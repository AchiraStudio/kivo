// Kivo AI workspace: types and calls for the Claude Code / Codex / Antigravity bridge.
// Always runs on this PC (the CLIs and the user's AI account live here), never on a LAN host.
import { invoke } from '@tauri-apps/api/core';
import { invoke as invokeOnMainPc } from './api';
import { isRemoteClient } from './runtime';

export type ProviderId = 'claude' | 'codex' | 'agy';
/** `store` changes data, but every change waits for the user's approval. */
export type Mode = 'read' | 'store';

export interface ModelInfo { id: string; label: string; efforts: string[] }
export interface ProviderInfo { id: ProviderId; installed: boolean; signed_in: boolean; account: string | null; models: ModelInfo[] }

export type Part =
  | { type: 'text'; text: string }
  | { type: 'tool'; id: string; name: string; detail: string; status: 'running' | 'done' | 'error' | 'denied' }
  | { type: 'error'; text: string }
  | { type: 'notice'; text: string }
  | { type: 'image'; name: string; file: string }
  | { type: 'file'; name: string; file: string };

export interface Message {
  role: 'user' | 'assistant';
  parts: Part[];
  /** The answer of a summarizing run, shown as a notice. */
  compact?: boolean;
  /** ISO time: sent (you) or finished (assistant). Empty for chats saved by an older version. */
  at?: string;
}

export interface Session {
  id: string;
  owner: string;
  provider: ProviderId;
  title: string;
  updated_at: string;
  messages: Message[];
  running: boolean;
  model: string;
  effort: string;
  mode: Mode | '';
  commands: string[];
  /** Size of the CLI's conversation in tokens, reported by the CLI or estimated. */
  context_tokens: number;
  /** The CLI's own conversation id; empty until the first answer, and after a summary. */
  cli_id: string | null;
}

export interface SessionSummary { id: string; provider: ProviderId; title: string; preview: string; updated_at: string; running: boolean }

/** `null` means no restriction. Model entries are `provider:model`. */
export interface Rule { models: string[] | null; efforts: string[] | null; modes: Mode[] | null }
export interface Choice { provider: ProviderId; model: string; effort: string; mode: Mode }
export interface Policy { defaults: Choice | null; device: Rule; users: Record<string, Rule> }
export interface Access {
  limits: Rule;
  defaults: Choice | null;
  deviceName: string;
  policy: Policy | null;
  users: { id: string; name: string; role: string }[];
}

export interface SendRequest {
  sessionId: string | null;
  token: string;
  provider: ProviderId;
  prompt: string;
  model: string;
  effort: string;
  mode: Mode;
  web: boolean;
  disabledTools: string[];
  /** Summarize first once the conversation reaches this many tokens. 0 turns it off. */
  compactAt: number;
  /** Only summarize this chat. */
  compact?: boolean;
  images?: { name: string; mime: string; data: string }[];
  /** Any other attached file, base64. */
  files?: { name: string; data: string }[];
}

/** Where a long conversation is summarized unless the user picks another number. */
export const DEFAULT_COMPACT_AT = 400_000;

export const PROVIDER_IDS: ProviderId[] = ['claude', 'codex', 'agy'];

export const PROVIDERS: Record<ProviderId, { name: string; account: string; install: string }> = {
  claude: { name: 'Claude Code', account: 'akun Claude (Anthropic)', install: 'irm https://claude.ai/install.ps1 | iex' },
  codex: { name: 'Codex', account: 'akun ChatGPT (OpenAI)', install: 'npm install -g @openai/codex' },
  agy: { name: 'Antigravity', account: 'akun Google', install: 'irm https://antigravity.google/cli/install.ps1 | iex' },
};

export const MODES: { id: Mode; label: string; hint: string }[] = [
  { id: 'read', label: 'Hanya lihat', hint: 'AI hanya membaca data toko.' },
  { id: 'store', label: 'Ubah data (dengan persetujuan)', hint: 'AI bisa mengubah data toko, setiap perubahan menunggu persetujuan Anda.' },
];

export const EFFORT_LABEL: Record<string, string> = {
  '': 'Bawaan',
  none: 'Tanpa',
  low: 'Rendah',
  medium: 'Sedang',
  high: 'Tinggi',
  xhigh: 'Sangat tinggi',
  max: 'Maksimal',
};

/**
 * What a chat starts with when nobody chose otherwise: the cheapest model of each assistant at medium effort.
 * Claude Code: Haiku. Antigravity: Hydrogen. Codex: its own default (the list is read from the CLI, so no cheaper one is known).
 */
export function cheapestPick(provider: ProviderId, models: ModelInfo[] | undefined): { model: string; effort: string } {
  const list = models ?? [];
  const model =
    provider === 'claude'
      ? list.find((m) => m.id === 'haiku')
      : provider === 'agy'
        ? list.find((m) => m.id.includes('hydrogen'))
        : undefined;
  const chosen = model ?? (provider === 'agy' ? list.find((m) => m.id) : list[0]);
  const efforts = effortsFor(provider, chosen);
  return { model: chosen?.id ?? '', effort: efforts.includes('medium') ? 'medium' : efforts[0] ?? '' };
}

/** Efforts the cheapest-only lock leaves open. */
export const CHEAP_EFFORTS = ['medium', 'high'];

/**
 * Lock entries for the cheapest models only: every Haiku (Claude Code) and Hydrogen (Antigravity) the CLIs offer.
 * Codex is left out because its cheapest model is not known.
 */
export function cheapestModels(providers: ProviderInfo[]): string[] {
  return providers.flatMap((p) => {
    if (!p.installed) return [];
    const wanted = p.id === 'claude' ? (id: string) => id === 'haiku' : p.id === 'agy' ? (id: string) => id.includes('hydrogen') : () => false;
    return p.models.filter((m) => wanted(m.id)).map((m) => `${p.id}:${m.id}`);
  });
}

export const allows = (list: string[] | null | undefined, value: string) => !list || list.includes(value);

/** Effort choices for a model. Antigravity builds the effort into the model name, so it has no "default". */
export const effortsFor = (provider: ProviderId, model: ModelInfo | undefined): string[] => {
  if (!model) return [''];
  if (provider === 'agy') return model.efforts.length ? model.efforts : [''];
  return ['', ...model.efforts];
};

/** What is left of a limit, 0 to 1. `resets_at` is empty when the CLI did not say. */
export interface UsageBucket { window: '5h' | 'weekly'; remaining: number; resets_at: string | null }
export interface UsageGroup { name: string; models: string; buckets: UsageBucket[] }
export interface Usage { provider: ProviderId; updated_at: string; groups: UsageGroup[]; note: string }

export interface TermInfo { id: string; provider: ProviderId; mode: 'cli' | 'setup' | 'login'; title: string; alive: boolean; cwd?: string }
export const termOpen = (
  token: string, provider: ProviderId, mode: TermInfo['mode'], cols: number, rows: number, remote = false,
  start?: { model: string; effort: string },
  cwd?: string,
) => invoke<TermInfo>('term_open', { token, provider, mode, remote, cols, rows, model: start?.model, effort: start?.effort, cwd: cwd || undefined });
export const termWrite = (token: string, id: string, data: string) => invoke<void>('term_write', { token, id, data });
export const termResize = (token: string, id: string, cols: number, rows: number) => invoke<void>('term_resize', { token, id, cols, rows });
export const termAttach = (token: string, id: string) => invoke<{ data: string; end: number }>('term_attach', { token, id });
export const termList = (token: string) => invoke<TermInfo[]>('term_list', { token });
export const termClose = (token: string, id: string) => invoke<void>('term_close', { token, id });

export interface ImportCandidate { id: string; title: string; updated_at: string; messages: number; folder: string; imported: boolean }
export const listImportable = (token: string, provider: ProviderId) => invoke<ImportCandidate[]>('import_list', { token, provider });
export const importChats = (token: string, provider: ProviderId, ids: string[]) =>
  invoke<number>('import_chats', { token, provider, ids });

export interface Task {
  id: string;
  name: string;
  prompt: string;
  provider: ProviderId;
  model: string;
  effort: string;
  time: string;
  /** 0 = Monday ... 6 = Sunday; empty means every day. */
  days: number[];
  email_to: string;
  enabled: boolean;
  owner: string;
  branch_id: string;
  last_run_on: string;
  last_run_at: string;
  last_status: '' | 'ok' | 'warn' | 'error' | 'running';
  last_message: string;
  last_result: string;
}
export interface EmailSettings { host: string; port: number; username: string; from: string; security: 'starttls' | 'tls' | 'none'; hasPassword: boolean }
export const SALES_REPORT_PROMPT =
  'Buat laporan penjualan harian toko untuk hari ini. Pakai alat kivo: get_sales_summary untuk total penjualan dan jumlah transaksi, get_sales_by_payment_method untuk rincian pembayaran, get_top_selling_items untuk 5 barang terlaris, dan get_low_stock_alerts untuk barang yang hampir habis. Tulis ringkas dalam Bahasa Indonesia: total penjualan, jumlah transaksi, metode pembayaran, barang terlaris, lalu barang yang perlu dibeli lagi.';
export const listTasks = (token: string) => invoke<Task[]>('task_list', { token });
export const saveTask = (token: string, task: Partial<Task>) => invoke<Task>('task_save', { token, task });
export const deleteTask = (token: string, id: string) => invoke<void>('task_delete', { token, id });
export const runTaskNow = (token: string, id: string) => invoke<void>('task_run_now', { token, id });
export const getEmailSettings = (token: string) => invoke<EmailSettings>('task_email_get', { token });
export const saveEmailSettings = (
  token: string,
  settings: { host: string; port: number; username: string; password: string; from: string; security: string },
) => invoke<void>('task_email_save', { token, settings });
export const testEmail = (token: string, to: string) => invoke<void>('task_email_test', { token, to });

export type ReportKind = 'bug' | 'feature' | 'fix';
export interface Report {
  id: string;
  kind: ReportKind;
  title: string;
  details: string;
  status: 'open' | 'done';
  source: 'agent' | 'auto' | 'user';
  reporter: string;
  provider: string;
  app_version: string;
  created_at: string;
  updated_at: string;
  count: number;
  /** Empty until the developers have received it. */
  sent_at?: string;
}
export const REPORT_KINDS: { id: ReportKind; label: string }[] = [
  { id: 'bug', label: 'Bug' },
  { id: 'feature', label: 'Permintaan fitur' },
  { id: 'fix', label: 'Perbaikan' },
];
export const REPORT_SOURCE: Record<Report['source'], string> = { agent: 'Dilaporkan AI', auto: 'Otomatis', user: 'Pengguna' };
/** A desktop keeps its own reports. A phone or browser has none, so it files them on the main PC. */
const reportCall = <T>(command: string, args: Record<string, unknown>) =>
  isRemoteClient() ? invokeOnMainPc<T>(command, args) : invoke<T>(command, args);
export const addReport = (token: string, kind: ReportKind, title: string, details: string) =>
  reportCall<Report>('report_add', { token, kind, title, details });
/** Works without an account or a sign-in. */
export const submitReport = (kind: ReportKind, title: string, details: string) =>
  invoke<void>('report_submit', { kind, title, details });
export const openReportOnGithub = (token: string, id: string) => invoke<void>('report_open_github', { token, id });
export const listReports = (token: string) => reportCall<Report[]>('report_list', { token });
export const setReportStatus = (token: string, id: string, status: 'open' | 'done') =>
  reportCall<void>('report_set_status', { token, id, status });
export const deleteReport = (token: string, id: string) => reportCall<void>('report_delete', { token, id });

export const getUsage = (provider: ProviderId) => invoke<Usage>('agent_usage', { provider });
/** Claude Code has to send one tiny test message to give a current number. */
export const refreshUsage = (provider: ProviderId) => invoke<Usage>('agent_usage_refresh', { provider });

/** A picture of a chat as a data: URL. */
export const getImage = (sessionId: string, file: string) => invoke<string>('agent_image', { sessionId, file });
/** Download a picture from a web link. */
export const fetchImage = (url: string) => invoke<{ name: string; mime: string; data: string }>('agent_fetch_image', { url });

export const getProviders = () => invoke<ProviderInfo[]>('agent_providers');
export const login = (provider: ProviderId) => invoke<void>('agent_login', { provider });
export const getAccess = (token: string) => invoke<Access>('agent_access', { token });
export const setPolicy = (token: string, policy: Policy) => invoke<void>('agent_set_policy', { token, policy });
export const listSessions = (owner: string) => invoke<SessionSummary[]>('agent_list_sessions', { owner });
export const getSession = (id: string) => invoke<Session>('agent_get_session', { id });
export const renameSession = (id: string, title: string) => invoke<void>('agent_rename_session', { id, title });
export const deleteSession = (id: string) => invoke<void>('agent_delete_session', { id });
export const sendMessage = (request: SendRequest) => invoke<Session>('agent_send', { request });
export const stopMessage = (id: string) => invoke<void>('agent_stop', { id });

/** A change the assistant wants to make and is waiting for an answer on. */
export interface Approval {
  id: string;
  sessionId: string;
  tool: string;
  title: string;
  /** Rows this one call touches. */
  count: number;
  lines: string[];
  more: number;
  /** Deleting or cancelling: never remembered, always asked. */
  destructive: boolean;
}
export type ApprovalScope = 'once' | 'tool' | 'all';
export const getApprovals = () => invoke<Approval[]>('agent_approvals');
export const answerApprovals = (ids: string[], approve: boolean, scope: ApprovalScope = 'once') =>
  invoke<number>('agent_approval_resolve', { ids, approve, scope });
