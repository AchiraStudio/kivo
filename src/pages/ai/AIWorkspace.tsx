// The Kivo AI window: chat with your own Claude Code, Codex or Antigravity account.
// Chats are run and saved by the backend, so this window can be closed and reopened at any time.
import { useCallback, useEffect, useRef, useState } from 'react';
import { Flag, Gauge, PanelLeft } from 'lucide-react';
import PopoutBar from '../../components/layout/PopoutBar';
import Select from '../../components/ui/Select';
import ConfirmModal from '../../components/ui/ConfirmModal';
import { toast } from '../../components/ui/Toast';
import { useAuthStore } from '../../store/AuthStore';
import { listen } from '../../lib/events';
import { getPopoutPage } from '../../lib/windowManager';
import {
  Access, allows, DEFAULT_COMPACT_AT, deleteSession, EFFORT_LABEL, effortsFor, getAccess, getProviders, getSession, listSessions,
  answerApprovals, Approval, ApprovalScope, cheapestPick, getApprovals, getUsage, Mode, PROVIDER_IDS, PROVIDERS, ProviderId, ProviderInfo, refreshUsage, renameSession, sendMessage, Session,
  SessionSummary, stopMessage, Usage,
} from '../../lib/agent';
import ApprovalCard from './ApprovalCard';
import AiMenu from './AiMenu';
import ChatMessages, { typedText } from './ChatMessages';
import ChatSidebar from './ChatSidebar';
import ContextMeter from './ContextMeter';
import Composer, { Attachment } from './Composer';
import LockModal from './LockModal';
import ReportsModal from './ReportsModal';
import TasksModal from './TasksModal';
import ImportModal from './ImportModal';
import TerminalModal from './TerminalModal';
import ToolsModal from './ToolsModal';
import { fiveHourLeft, UsageModal } from './Usage';
import Welcome from './Welcome';

const COMMANDS_KEY = 'kivo_ai_commands';

interface Pick { model: string; effort: string }
/** Remembered per user. Each assistant keeps its own model and effort. */
interface Prefs {
  provider?: ProviderId;
  picks?: Partial<Record<ProviderId, Pick>>;
  web?: boolean;
  disabledTools?: string[];
  /** Tokens at which a chat is summarized by itself. 0 is off. */
  compactAt?: number;
  /** 2: choices are made on purpose; older versions saved whatever happened to be on screen. */
  v?: number;
}

function readJson<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? '') as T;
  } catch {
    return fallback;
  }
}

function previewOf(s: Session): string {
  const texts = s.messages.flatMap((m) => m.parts).flatMap((p) => (p.type === 'text' && p.text.trim() ? [p.text] : []));
  return (texts[texts.length - 1] ?? '').replace(/\s+/g, ' ').trim().slice(0, 90);
}

// Same look as the window buttons next to them in the bar.
const barBase =
  'h-8 rounded-lg flex items-center justify-center text-dim hover:text-heading hover:bg-muted cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary aria-pressed:text-primary-text';
const barButton = `${barBase} w-8`;
const barLabel = `${barBase} gap-1.5 px-2.5 text-xs font-semibold tnum`;

const clip = (text: string, max: number) => (text.length > max ? `${text.slice(0, max)}…` : text);

/** A report about one answer, filled in from the chat for the user to check before sending. */
function reportDraft(session: Session, index: number) {
  const answer = session.messages[index];
  const asked = session.messages[index - 1]?.role === 'user' ? typedText(session.messages[index - 1].parts).trim() : '';
  const said = answer.parts.flatMap((p) => (p.type === 'text' ? [p.text] : [])).join('\n').trim();
  const problems = answer.parts.flatMap((p) =>
    p.type === 'error' ? [p.text] : p.type === 'tool' && p.status === 'error' ? [`Alat gagal: ${p.name.replace('mcp__kivo__', '')}`] : [],
  );
  const lines = [
    '', '--- Dari chat ---',
    `Asisten: ${PROVIDERS[session.provider].name}${session.model ? ` (${session.model})` : ''}`,
    asked && `Pertanyaan: ${clip(asked, 600)}`,
    said && `Jawaban: ${clip(said, 1500)}`,
    problems.length > 0 && `Error: ${clip(problems.join('; '), 600)}`,
  ];
  return {
    title: clip(`Jawaban AI bermasalah: ${asked.split('\n')[0] || session.title}`, 119),
    details: lines.filter((l) => typeof l === 'string').join('\n'),
  };
}

export default function AIWorkspace() {
  const { user, token } = useAuthStore();
  const prefsKey = `kivo_ai_prefs_${user?.id}`;
  const lastKey = `kivo_ai_last_chat_${user?.id}`;
  const draftKey = useCallback((id: string | null | undefined) => `kivo_ai_draft_${user?.id}_${id ?? 'new'}`, [user?.id]);
  const [saved] = useState(() => {
    const prefs = readJson<Prefs>(prefsKey, {});
    // Before v2 the picks were saved automatically, so they cannot be told apart from real choices.
    return prefs.v === 2 ? prefs : { ...prefs, picks: {} };
  });
  const [providers, setProviders] = useState<ProviderInfo[] | null>(null);
  const [access, setAccess] = useState<Access | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [session, setSession] = useState<Session | null>(null);
  const [chosenProvider, setProvider] = useState<ProviderId | undefined>(saved.provider);
  const [picks, setPicks] = useState(saved.picks ?? {});
  /** Settings of the chat that is open; null for a new chat. */
  const [chatPick, setChatPick] = useState<Pick | null>(null);
  const [web, setWeb] = useState(saved.web ?? true);
  const [disabledTools, setDisabledTools] = useState<string[]>(saved.disabledTools ?? []);
  const [compactAt, setCompactAt] = useState(saved.compactAt ?? DEFAULT_COMPACT_AT);
  const [listLoading, setListLoading] = useState(true);
  const [draft, setDraftState] = useState(() => localStorage.getItem(draftKey(null)) ?? '');
  const [attachments, setAttachments] = useState<Attachment[]>([]);
  const [search, setSearch] = useState('');
  const [showSide, setShowSide] = useState(() => window.innerWidth >= 720);
  const [sending, setSending] = useState(false);
  const [checking, setChecking] = useState(false);
  const [toDelete, setToDelete] = useState<SessionSummary | null>(null);
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const [toolsTab, setToolsTab] = useState<'commands' | 'tools' | null>(null);
  const [showLocks, setShowLocks] = useState(false);
  /** The report window: closed, open, or open with text from a chat answer. */
  const [report, setReport] = useState<{ draft?: { title: string; details: string } } | null>(null);
  const [showTasks, setShowTasks] = useState(false);
  const [showImport, setShowImport] = useState(false);
  const [showTerminal, setShowTerminal] = useState(false);
  const [usage, setUsage] = useState<Partial<Record<ProviderId, Usage>>>({});
  const [showUsage, setShowUsage] = useState(false);
  const [usageBusy, setUsageBusy] = useState(false);

  const currentId = useRef<string | null>(null);
  const latest = useRef<Record<string, Session>>({});
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const setDraft = (text: string) => {
    setDraftState(text);
    localStorage.setItem(draftKey(currentId.current), text);
  };

  const refreshList = useCallback(() => {
    if (user) {
      listSessions(user.id)
        .then(setSessions)
        .catch((e) => toast.error(String(e)))
        .finally(() => setListLoading(false));
    }
  }, [user]);

  const refreshProviders = useCallback(() => {
    setChecking(true);
    getProviders()
      .then(setProviders)
      .catch((e) => toast.error(String(e)))
      .finally(() => setChecking(false));
  }, []);

  const refreshAccess = useCallback(() => {
    if (token) getAccess(token).then(setAccess).catch((e) => toast.error(String(e)));
  }, [token]);

  const loadUsage = useCallback((ids: ProviderId[]) => {
    ids.forEach((id) =>
      getUsage(id)
        .then((u) => setUsage((all) => ({ ...all, [id]: u })))
        .catch(() => {}),
    );
  }, []);

  const refreshOneUsage = async (id: ProviderId) => {
    setUsageBusy(true);
    try {
      const fresh = await refreshUsage(id);
      setUsage((all) => ({ ...all, [id]: fresh }));
    } catch (e) {
      toast.error(String(e));
    } finally {
      setUsageBusy(false);
    }
  };

  const openSession = useCallback(async (id: string) => {
    const s = await getSession(id);
    currentId.current = s.id;
    localStorage.setItem(lastKey, s.id);
    setSession(s);
    setProvider(s.provider);
    // Full access has to be chosen again, even when continuing a chat that used it.
    setChatPick({ model: s.model, effort: s.effort });
    setDraftState(localStorage.getItem(draftKey(s.id)) ?? '');
    setAttachments([]);
  }, [lastKey, draftKey]);

  useEffect(() => {
    refreshProviders();
    refreshAccess();
    refreshList();
    const last = localStorage.getItem(lastKey);
    if (last) openSession(last).catch(() => localStorage.removeItem(lastKey));
  }, [refreshProviders, refreshAccess, refreshList, openSession, lastKey]);

  // Read the limits of every connected assistant once they are known, and again after each answer.
  const connectedIds = (providers ?? []).filter((p) => p.installed && p.signed_in).map((p) => p.id).join(',');
  useEffect(() => {
    if (connectedIds) loadUsage(connectedIds.split(',') as ProviderId[]);
  }, [connectedIds, loadUsage]);
  const runningNow = !!session?.running;
  const wasRunning = useRef(false);
  useEffect(() => {
    if (wasRunning.current && !runningNow) loadUsage(PROVIDER_IDS.filter((id) => connectedIds.includes(id)));
    wasRunning.current = runningNow;
  }, [runningNow, connectedIds, loadUsage]);

  // Changes the assistant is waiting on: the backend sends the whole list whenever it changes.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    getApprovals().then((list) => !gone && setApprovals(list)).catch(() => {});
    listen<Approval[]>('kivo:approval', ({ payload }) => setApprovals(payload)).then((fn) =>
      gone ? fn() : (unlisten = fn),
    );
    return () => {
      gone = true;
      unlisten?.();
    };
  }, []);

  const answer = async (ids: string[], approve: boolean, scope: ApprovalScope) => {
    setApprovals((list) => list.filter((a) => !ids.includes(a.id)));
    try {
      await answerApprovals(ids, approve, scope);
    } catch (e) {
      toast.error(String(e));
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    listen<Session>('kivo:agent', ({ payload: s }) => {
      if (s.owner !== user?.id) return;
      latest.current[s.id] = s;
      if (currentId.current === s.id) setSession(s);
      if (s.commands.length) localStorage.setItem(COMMANDS_KEY, JSON.stringify(s.commands));
      setSessions((list) => {
        const row: SessionSummary = {
          id: s.id,
          provider: s.provider,
          title: s.title,
          preview: previewOf(s),
          updated_at: s.updated_at,
          running: s.running,
        };
        return list.some((x) => x.id === s.id) ? list.map((x) => (x.id === s.id ? row : x)) : [row, ...list];
      });
    }).then((fn) => (gone ? fn() : (unlisten = fn)));
    return () => {
      gone = true;
      unlisten?.();
    };
  }, [user]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        e.stopPropagation();
        setShowSide(true);
        setTimeout(() => searchRef.current?.focus(), 30);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, []);

  useEffect(() => {
    const prefs: Prefs = { provider: chosenProvider, picks, web, disabledTools, compactAt, v: 2 };
    localStorage.setItem(prefsKey, JSON.stringify(prefs));
  }, [prefsKey, chosenProvider, picks, web, disabledTools, compactAt]);

  // ── what is picked, after applying the owner's locks ──
  const defaults = access?.defaults;
  const provider: ProviderId = chosenProvider ?? defaults?.provider ?? 'claude';
  const fallback: Pick =
    defaults?.provider === provider
      ? { model: defaults.model, effort: defaults.effort }
      : cheapestPick(provider, providers?.find((p) => p.id === provider)?.models);
  const picked = chatPick ?? picks[provider] ?? fallback;
  const { model, effort } = picked;
  const choose = (patch: Partial<Pick>) => {
    const next = { ...picked, ...patch };
    setPicks((all) => ({ ...all, [provider]: next }));
    if (chatPick) setChatPick(next);
  };
  const info = providers?.find((p) => p.id === provider);
  const limits = access?.limits;
  const modelAllowed = (p: ProviderId, id: string) => allows(limits?.models, `${p}:${id}`);
  const activeModel =
    info?.models.find((m) => m.id === model && modelAllowed(provider, m.id)) ??
    info?.models.find((m) => m.id === access?.defaults?.model && modelAllowed(provider, m.id)) ??
    info?.models.find((m) => modelAllowed(provider, m.id));
  const efforts = effortsFor(provider, activeModel);
  const effortAllowed = (e: string) => (provider === 'agy' && e === '') || allows(limits?.efforts, e);
  const activeEffort = [effort, access?.defaults?.effort ?? '', 'medium', ...efforts].find(
    (e) => efforts.includes(e) && effortAllowed(e),
  );
  // A terminal opens on what a new chat with that assistant would use, within the same locks.
  const terminalStart = (p: ProviderId) => {
    const models = providers?.find((x) => x.id === p)?.models ?? [];
    const want = picks[p] ?? (defaults?.provider === p ? defaults : cheapestPick(p, models));
    const m = models.find((x) => x.id === want.model && modelAllowed(p, x.id)) ?? models.find((x) => modelAllowed(p, x.id));
    const choices = effortsFor(p, m);
    const e = [want.effort, 'medium', ...choices].find((v) => choices.includes(v) && ((p === 'agy' && v === '') || allows(limits?.efforts, v)));
    return { model: m?.id ?? '', effort: e ?? '' };
  };
  // No picker: the assistant can change data (with approval) unless the owner locked this user to reading.
  const activeMode: Mode = allows(limits?.modes, 'store') ? 'store' : 'read';
  const ready = !!info?.installed && info.signed_in;
  const locked = ready && !!access && (!activeModel || activeEffort === undefined);
  const running = !!session?.running;
  const images = attachments.flatMap((a) => (a.image ? [{ name: a.name, ...a.image }] : []));
  const files = attachments.flatMap((a) => (a.file ? [{ name: a.name, data: a.file.data }] : []));
  const prompt = draft.trim();
  const canSend = ready && !!access && !locked && !running && !sending && (!!prompt || images.length > 0 || files.length > 0);

  const commands: string[] =
    provider !== 'claude' ? [] : session?.commands.length ? session.commands : readJson(COMMANDS_KEY, []);
  const slash = /^\/(\S*)$/.exec(draft);
  const suggestions = slash ? commands.filter((c) => c.startsWith(slash[1])).slice(0, 6) : [];

  const newChat = (next: ProviderId = provider) => {
    currentId.current = null;
    localStorage.removeItem(lastKey);
    setSession(null);
    setChatPick(null);
    setProvider(next);
    setDraftState(localStorage.getItem(draftKey(null)) ?? '');
    setAttachments([]);
    inputRef.current?.focus();
  };

  const send = async () => {
    if (!canSend || !token || !activeModel || activeEffort === undefined) return;
    setSending(true);
    try {
      const result = await sendMessage({
        sessionId: session?.id ?? null,
        token,
        provider,
        prompt,
        model: activeModel.id,
        effort: activeEffort,
        mode: activeMode,
        web,
        disabledTools,
        compactAt,
        images,
        files,
      });
      localStorage.removeItem(draftKey(session?.id));
      setDraftState('');
      setAttachments([]);
      currentId.current = result.id;
      localStorage.setItem(lastKey, result.id);
      setProvider(provider);
      setPicks((all) => ({ ...all, [provider]: picked }));
      setChatPick(picked);
      // The answer may already have streamed further than the reply to this call.
      const streamed = latest.current[result.id];
      setSession(streamed && streamed.messages.length >= result.messages.length ? streamed : result);
      refreshList();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setSending(false);
    }
  };

  /** Summarize this chat now instead of waiting for the limit. */
  const compactNow = async () => {
    if (!session || !token || !activeModel || activeEffort === undefined || running || sending) return;
    setSending(true);
    try {
      const result = await sendMessage({
        sessionId: session.id,
        token,
        provider,
        prompt: '',
        model: activeModel.id,
        effort: activeEffort,
        mode: activeMode,
        web,
        disabledTools,
        compactAt: 0,
        compact: true,
      });
      const streamed = latest.current[result.id];
      setSession(streamed && streamed.messages.length >= result.messages.length ? streamed : result);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setSending(false);
    }
  };

  const insert = (text: string) => {
    setDraft(text);
    setToolsTab(null);
    setTimeout(() => inputRef.current?.focus(), 30);
  };

  const rename = async (id: string, title: string) => {
    try {
      await renameSession(id, title);
      refreshList();
    } catch (e) {
      toast.error(String(e));
    }
  };

  const remove = async () => {
    if (!toDelete) return;
    try {
      await deleteSession(toDelete.id);
      localStorage.removeItem(draftKey(toDelete.id));
      if (currentId.current === toDelete.id) newChat(provider);
      refreshList();
    } catch (e) {
      toast.error(String(e));
    }
    setToDelete(null);
  };

  const query = search.toLowerCase();
  const shown = sessions.filter((s) => `${s.title} ${s.preview}`.toLowerCase().includes(query));
  const footnote = !ready
    ? 'Chat tersimpan otomatis. Menutup jendela tidak menghentikan jawaban.'
    : activeMode === 'store'
      ? 'AI bisa keliru, periksa angka penting. Perubahan data selalu minta persetujuan.'
      : 'Hanya lihat: AI tidak mengubah data. Periksa angka penting.';

  // The assistant of a chat is fixed, so picking another one while a chat is open starts a new chat.
  const pickProvider = (id: ProviderId) => {
    if (id === provider) return;
    if (session) newChat(id);
    else {
      setChatPick(null);
      setProvider(id);
    }
  };
  const providerNote = (id: ProviderId) => {
    const p = providers?.find((x) => x.id === id);
    if (!p) return '';
    if (!p.installed) return ' · belum terpasang';
    if (!p.signed_in) return ' · belum masuk';
    return p.models.some((m) => modelAllowed(id, m.id)) ? '' : ' · dikunci';
  };

  const pickers = (
    <>
      <Select
        size="sm"
        pill
        ariaLabel="Asisten"
        className="max-w-40"
        value={provider}
        onChange={(v) => pickProvider(v as ProviderId)}
        options={PROVIDER_IDS.map((id) => ({
          value: id,
          label: `${PROVIDERS[id].name}${providerNote(id)}`,
          disabled: providerNote(id) === ' · dikunci',
        }))}
      />
      <Select
        size="sm"
        pill
        ariaLabel="Model"
        className="max-w-44"
        value={activeModel?.id}
        placeholder="Model"
        disabled={!ready}
        onChange={(v) => choose({ model: v })}
        options={(info?.models ?? []).map((m) => ({
          value: m.id,
          label: m.id ? m.label : 'Model bawaan',
          disabled: !modelAllowed(provider, m.id),
        }))}
      />
      <Select
        size="sm"
        pill
        ariaLabel="Effort"
        className="max-w-40"
        value={activeEffort}
        placeholder="Effort"
        disabled={!ready || (efforts.length === 1 && efforts[0] === '')}
        onChange={(v) => choose({ effort: v })}
        options={efforts.map((e) => ({ value: e, label: `Effort: ${EFFORT_LABEL[e] ?? e}`, disabled: !effortAllowed(e) }))}
      />
    </>
  );

  const openUsage = () => {
    loadUsage(PROVIDER_IDS);
    setShowUsage(true);
  };
  const left = fiveHourLeft(usage[provider]);

  // In its own window this header is the window bar itself, so there is a single bar on top.
  const windowed = getPopoutPage() === 'ai';
  const headerContent = (
    <>
      <button type="button" className={barButton} aria-pressed={showSide} onClick={() => setShowSide((v) => !v)} title="Riwayat chat" aria-label="Riwayat chat">
        <PanelLeft size={15} strokeWidth={1.75} aria-hidden="true" />
      </button>
      <h1 className="text-[13px] font-bold text-heading truncate min-w-0">{session?.title ?? 'Chat baru'}</h1>
    </>
  );
  const headerActions = (
    <>
      {left !== null && (
        <button type="button" className={barLabel} onClick={openUsage} title={`Sisa limit 5 jam ${PROVIDERS[provider].name}`}>
          <Gauge size={14} strokeWidth={1.75} aria-hidden="true" /> {left}%<span className="sr-only"> sisa limit</span>
        </button>
      )}
      <button type="button" className={barLabel} onClick={() => setReport({})} title="Lapor bug, permintaan fitur, atau perbaikan">
        <Flag size={14} strokeWidth={1.75} aria-hidden="true" /> Lapor
      </button>
      <AiMenu
        buttonClass={barButton}
        onCommands={() => setToolsTab('commands')}
        onTools={() => setToolsTab('tools')}
        onUsage={openUsage}
        onRecheck={refreshProviders}
        onTasks={access?.policy ? () => setShowTasks(true) : undefined}
        onImport={access?.policy ? () => setShowImport(true) : undefined}
        onTerminal={access?.policy ? () => setShowTerminal(true) : undefined}
        onLocks={access?.policy ? () => setShowLocks(true) : undefined}
      />
    </>
  );

  return (
    <div className="flex flex-col h-full min-h-0 w-full text-body">
      {windowed ? (
        <PopoutBar title="Kivo AI" actions={headerActions}>
          {headerContent}
        </PopoutBar>
      ) : (
        <header className="relative z-30 h-11 shrink-0 flex items-center gap-2 px-2.5">
          {headerContent}
          <span className="flex-1" />
          <div className="flex items-center gap-0.5 h-full shrink-0">{headerActions}</div>
        </header>
      )}

      {/* One panel divided by hairlines, the same shape as the dashboard. */}
      <div className="flex flex-1 min-h-0 mx-2.5 mb-2.5 bg-card border border-line rounded-xl overflow-hidden">
        {showSide && (
          <ChatSidebar
            sessions={shown}
            activeId={session?.id ?? null}
            loading={listLoading}
            search={search}
            onSearch={setSearch}
            searchRef={searchRef}
            onNewChat={() => newChat()}
            onOpen={(id) => openSession(id).catch((e) => toast.error(String(e)))}
            onRename={rename}
            onDelete={setToDelete}
          />
        )}

        <section className="flex-1 min-w-0 flex flex-col min-h-0" aria-label="Percakapan">
          {session ? (
            <ChatMessages
              key={session.id}
              sessionId={session.id}
              messages={session.messages}
              running={running}
              onReport={(index) => setReport({ draft: reportDraft(session, index) })}
              onOpenReports={access?.policy ? () => setReport({}) : undefined}
              // Never overwrite something half typed.
              onRetry={(text) => insert(draft.trim() ? `${draft}\n${text}` : text)}
            />
          ) : (
            <div className="flex-1 min-h-0 overflow-y-auto custom-scrollbar flex p-6">
              <div className="m-auto w-full flex justify-center">
                <Welcome providers={providers} provider={provider} checking={checking} onRecheck={refreshProviders} onPick={insert} />
              </div>
            </div>
          )}

          <div className="shrink-0 px-4 pb-2.5 pt-1">
            <div className="max-w-3xl mx-auto relative">
              {suggestions.length > 0 && (
                <div className="absolute bottom-full mb-2 left-0 w-72 bg-elevated border border-line rounded-xl shadow-lg p-1 z-20">
                  {suggestions.map((c) => (
                    <button key={c} type="button" onClick={() => insert(`/${c} `)} className="w-full text-left px-2.5 py-1.5 rounded-md text-xs font-mono text-heading hover:bg-muted cursor-pointer">
                      /{c}
                    </button>
                  ))}
                </div>
              )}
              {locked && (
                <p className="mb-1.5 text-xs text-warning">Pemilik mengunci semua pilihan untuk asisten ini. Pilih asisten lain.</p>
              )}
              <ApprovalCard items={approvals.filter((a) => a.sessionId === session?.id)} onAnswer={answer} />
              {approvals.some((a) => a.sessionId.startsWith('terminal-')) && !showTerminal && (
                <p className="mb-1.5 text-xs text-warning flex items-center gap-2">
                  <span>Terminal CLI sedang menunggu persetujuan perubahan data Kivo.</span>
                  {access?.policy && (
                    <button type="button" onClick={() => setShowTerminal(true)} className="underline font-semibold cursor-pointer">
                      Buka Terminal CLI
                    </button>
                  )}
                </p>
              )}
              {approvals.some((a) => a.sessionId !== session?.id && !a.sessionId.startsWith('terminal-')) && (
                <p className="mb-1.5 text-xs text-warning">Chat lain sedang menunggu persetujuan Anda. Buka riwayat untuk melihatnya.</p>
              )}
              <Composer
                inputRef={inputRef}
                draft={draft}
                onDraft={setDraft}
                attachments={attachments}
                onAttachments={setAttachments}
                ready={ready}
                canSend={canSend}
                sending={sending}
                running={running}
                onSend={send}
                onStop={() => session && stopMessage(session.id)}
                onCommands={() => setToolsTab('commands')}
                web={web}
                onToggleWeb={() => setWeb((v) => !v)}
                pickers={pickers}
                meter={
                  <ContextMeter
                    tokens={session ? session.context_tokens : null}
                    compactAt={compactAt}
                    onCompactAt={setCompactAt}
                    onCompactNow={session?.cli_id && !running && ready ? compactNow : undefined}
                    busy={sending}
                  />
                }
              />
              <p className="mt-1.5 text-center text-[11px] text-dim">{footnote}</p>
            </div>
          </div>
        </section>

      </div>

      {toDelete && (
        <ConfirmModal
          title="Hapus chat?"
          message={`"${toDelete.title}" akan dihapus dari PC ini.`}
          confirmLabel="Hapus"
          onConfirm={remove}
          onCancel={() => setToDelete(null)}
        />
      )}
      {showUsage && (
        <UsageModal
          usage={usage}
          provider={provider}
          modelLabel={activeModel?.id ? activeModel.label : ''}
          refreshing={usageBusy}
          onRefresh={refreshOneUsage}
          onClose={() => setShowUsage(false)}
        />
      )}
      {toolsTab && (
        <ToolsModal
          initialTab={toolsTab}
          commands={commands}
          mode={activeMode}
          disabledTools={disabledTools}
          onDisabledToolsChange={setDisabledTools}
          onPick={insert}
          onClose={() => setToolsTab(null)}
        />
      )}
      {showTerminal && access?.policy && token && (
        <TerminalModal
          token={token}
          providers={providers ?? []}
          startFor={terminalStart}
          approvals={approvals}
          onAnswer={answer}
          onRefreshProviders={refreshProviders}
          onClose={() => setShowTerminal(false)}
        />
      )}
      {showImport && access?.policy && token && (
        <ImportModal
          token={token}
          providers={providers ?? []}
          onClose={() => setShowImport(false)}
          onImported={() => {
            setShowImport(false);
            setShowSide(true);
            refreshList();
          }}
        />
      )}
      {showTasks && access?.policy && token && <TasksModal token={token} providers={providers ?? []} onClose={() => setShowTasks(false)} />}
      {report && token && <ReportsModal token={token} owner={!!access?.policy} draft={report.draft} onClose={() => setReport(null)} />}
      {showLocks && access?.policy && token && (
        <LockModal
          access={access}
          providers={providers ?? []}
          token={token}
          onClose={() => setShowLocks(false)}
          onSaved={(newDefaults) => {
            refreshAccess();
            // New defaults take effect right away; other remembered choices are left alone.
            if (newDefaults) {
              const { provider: id, ...pick } = newDefaults;
              setPicks((all) => ({ ...all, [id]: pick }));
              setProvider(id);
              setChatPick(null);
              if (session) newChat(id);
            }
          }}
        />
      )}
    </div>
  );
}
