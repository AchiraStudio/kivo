# Kivo Agent Workspace Overhaul — Architecture & Implementation Plan

> Status: **Planning only — no application code changes authorized**
>
> Target UX: **Chat-first** (Kivo Chat is the primary interface; native CLI remains persistent in the background; Terminal is optional and opened on demand)
>
> Provider scope: **Claude Code, Codex CLI, Antigravity CLI — all three**
>
> Repository audited: `AchiraStudio/kivo`
>
> Audit baseline: `main` at `1c4faf01bfae03132d4cc508144f471b83bb7bb2` (2026-12-12)
>
> This document is a plan, not an implementation. The initial source review was static and based on the GitHub repository. Runtime behavior, local build/test results, and the exact installed CLI versions have **not** been independently verified.

---

## Phase 0 results (2026-12-12): read this first

The audit is in [`docs/agent-workspace-audit.md`](docs/agent-workspace-audit.md). Where it disagrees with the text below, **the audit wins**:

- An optional PTY terminal already exists (`bc8ea7e`). Most of Phase 6 is built; finish the open items in audit section 6. It does not yet hand off a chat session.
- How each provider meets the section 4.4 runtime contract, and what is still unverified, is in audit section 12.
- Antigravity does not need global MCP config changes: use `<workspace>/.agents/mcp_config.json`, or `mcpServers` with `agy acp`.
- Antigravity has `agy acp` (cancel, permission requests, per-session MCP). Use it for the Developer Workspace only; the Business Assistant stays on print mode until deny rules can be enforced under ACP.
- Claude Code: keep the installed CLI as a persistent `-p` stream-json process with `--permission-prompt-tool`. Do not adopt the Agent SDK.
- The SQLite event store is not a prerequisite for persistent transports.
- Before Phase 1, fix the security findings the repository owner holds privately.
- Phase 1 has **not** been approved or started.

---

## 1. Executive Summary

Kivo already contains a substantial multi-provider AI integration. It detects Claude Code, Codex, and Antigravity; launches provider-specific headless commands; streams structured output; persists Kivo chat history; resumes provider conversations; integrates Kivo's MCP server; supports approvals, policies, attachments, usage reporting, scheduled tasks, and imported chats.

The core limitation is not that Kivo has no session support. It already stores a Kivo session ID and the provider's native conversation/thread ID, then resumes the provider conversation on later turns. The limitation is that **each chat turn is currently a new short-lived CLI process in a non-interactive/headless mode**. That prevents Kivo's chat surface from exposing the full interactive experience of each native agent and makes it difficult to support native terminal workflows, live steering, and provider-specific capabilities.

The overhaul must not replace the existing integration wholesale. It should evolve it into a **chat-first, provider-native agent workspace**:

1. **Kivo Chat Workspace (primary)** — the default and complete daily interface: conversational input, streaming, tool activity, approvals, interactive questions, file changes, diffs, session controls, and provider-specific capabilities exposed through supported APIs.
2. **Persistent Native Agent Runtime** — a long-lived provider process/session managed by Rust. Kivo sends turns and receives structured events without spawning a new CLI process for every message wherever the provider supports a persistent protocol.
3. **Optional Native Terminal** — an on-demand PTY view for workflows that genuinely require the provider's native TUI, keyboard shortcuts, slash commands, or interactive screens. It is not the default workspace and does not need to remain visible.
4. **Shared Session Registry** — one Kivo session identity linked to the provider's native thread/conversation identity, with explicit, capability-verified handoff between Chat and Terminal.
5. **Provider Adapters** — separate Claude Code, Codex, and Antigravity integrations. Normalize only common lifecycle concepts; do not erase provider-specific features.
6. **Setup & Diagnostics** — install detection, version checks, authentication status, upgrade guidance, and provider-specific diagnostics.
7. **Safety Boundaries** — preserve Kivo's existing POS/store-assistant policy and approval model. General coding-agent permissions must be a separate, explicit workspace profile; never silently turn the current store assistant into an unrestricted local coding agent.

The first deliverable is a verified audit. **Do not refactor or change production code until Phase 0 is complete and its findings are recorded.**

---

## 2. Product Goals and Non-Goals

### 2.1 Goals

- Preserve the existing Kivo POS/ERP application and its current AI business-assistant workflows.
- Support all three providers from the first planned rollout: Claude Code, Codex, and Antigravity.
- Make Kivo Chat the primary interaction surface while keeping the provider-native CLI session alive in the background.
- Offer the native terminal as an optional, on-demand tool rather than a mandatory or permanently visible workspace.
- Reuse native provider sessions wherever the provider supports reliable resume/handoff.
- Stream structured events, progress, tool calls, approvals, file changes, and errors into Chat Workspace.
- Expose provider-native capabilities when the provider protocol supports them.
- Keep provider-specific features discoverable (for example, slash commands, subagents, model/effort selection, context/usage, review/diff, and steering).
- Support multiple independent sessions, with explicit concurrency limits where a provider or shared resource requires them.
- Provide reliable cancellation, process supervision, crash recovery, and session persistence.
- Work on supported desktop targets first. Keep Android/mobile compatibility intact without pretending that desktop CLIs or PTYs are available on mobile.

### 2.2 Non-goals for this overhaul

- Rewriting the Kivo POS, inventory, accounting, sync, or MCP business logic.
- Replacing the providers' authentication systems or storing provider passwords.
- Implementing a new LLM runtime or proxying model API calls through Kivo.
- Reimplementing provider-native TUI screens in React.
- Promising that every provider exposes identical capabilities.
- Running native CLI agents on Android/iOS. Mobile can be considered later as a remote viewer/controller for an already-running desktop host.
- Automatically enabling unrestricted shell, file-system, browser, or network access for the existing Kivo business assistant.
- Replacing provider-native conversation storage with a Kivo-only transcript.

---

## 3. Repository Audit — Baseline Findings

### 3.1 Repository and application shape

The audited repository is `AchiraStudio/kivo`, default branch `main`. The audit baseline is commit `1c4faf01bfae03132d4cc508144f471b83bb7bb2`.

Observed stack:

- Frontend: React 19, TypeScript, Vite 7, Zustand 5, Tailwind CSS 4.
- Desktop/mobile shell: Tauri 2.
- Backend: Rust 2021, Tokio, Serde, SQLx/SQLite, Tauri commands/events.
- Existing desktop-only dependencies are already conditionally configured in `src-tauri/Cargo.toml`.
- The repository also builds Android artifacts. CLI execution and PTY support must therefore be gated to desktop targets.

Relevant files found:

| File | Existing responsibility | Audit implication |
|---|---|---|
| `src-tauri/src/commands/agent.rs` | Main provider bridge, CLI discovery, session JSON, process launch, event parsing | Large central module; likely needs decomposition after behavior is captured in tests |
| `src-tauri/src/commands/agent_policy.rs` | User/role/provider/model/effort/mode policy | Preserve and extend carefully; do not bypass |
| `src-tauri/src/commands/agent_approval.rs` | Approval flow for Kivo store mutations | Must remain authoritative for business-data writes |
| `src-tauri/src/commands/agent_files.rs` | Attachment persistence and provider-specific file notes | Reuse where appropriate; audit path permissions and cleanup |
| `src-tauri/src/commands/agent_images.rs` | Image attachment persistence | Reuse; provider adapters must preserve image behavior |
| `src-tauri/src/commands/agent_usage.rs` | Usage collection | Provider-specific parsing should remain isolated |
| `src-tauri/src/commands/agent_import.rs` | Import of provider chats | Preserve compatibility with native provider history |
| `src-tauri/src/commands/agent_tasks.rs` | Scheduled headless tasks | Keep a distinct headless execution path |
| `src-tauri/src/commands/mcp.rs`, `mcp_ext.rs` | Kivo MCP server and tools | Preserve Kivo MCP as a separate capability and trust boundary |
| `src/lib/agent.ts` | Frontend types and Tauri invoke wrappers | Evolve types without breaking current chat consumers |
| `src/pages/ai/ChatMessages.tsx` | Chat transcript rendering | Extend with richer event parts; avoid provider-specific logic in UI |
| `src-tauri/src/lib.rs` | Tauri command registration and lifecycle setup | Register new commands/events and desktop-only services here |

The current tree also contains `src/pages/settings/McpSettings.tsx`; this is the Kivo MCP server management UI, not a general provider/CLI manager.

### 3.2 What already works in source

The following capabilities are present in the audited source. Their runtime reliability still needs verification:

- Provider identifiers: `claude`, `codex`, and `agy`.
- CLI discovery through PATH plus several known user install directories.
- Provider installation/sign-in/model discovery through provider-specific probes.
- Login opens the provider's own sign-in command in a separate Windows console. Non-Windows currently receives manual terminal instructions.
- Kivo session metadata is stored as JSON files under the app data directory (`ai/sessions`).
- Session records include `cli_id`, provider, messages, model, effort, mode, commands, context estimate, summary, and owner.
- Existing chats resume using native provider identifiers:
  - Claude Code: `--resume <session-id>`
  - Codex: `codex exec resume <thread-id>`
  - Antigravity: `--conversation <conversation-id>`
- Output is parsed from provider-specific JSONL/stream-json formats and emitted to React using `kivo:agent`.
- Session JSON is periodically saved while a turn is running.
- The backend tracks running child PIDs, supports stop/cancel, and attempts to kill process trees.
- Kivo MCP credentials are scoped per run and removed/released when the run finishes.
- Existing policy and approval modules are integrated into the send path.
- Attachments, image handling, usage reporting, context compaction, chat import, reports, and scheduled headless tasks already exist.

### 3.3 Confirmed architectural constraints in current source

1. **One process per turn.** `agent_send` reserves a run, builds a provider command, starts it, streams its output, waits for exit, saves the session, and removes the run. The next user message starts another process.
2. **Headless launch for every chat provider.**
   - Claude Code uses `-p`, `--output-format stream-json`, and partial-message streaming.
   - Codex uses `exec --json`, then `resume` for an existing thread.
   - Antigravity uses `--print=...` with `--output-format stream-json`.
3. **No managed PTY layer is present in the audited Cargo dependencies or agent module.** Standard piped stdin/stdout/stderr is used for headless runs.
4. **No long-lived native interactive TUI process is managed by Kivo.**
5. **Slash command support is partial, not equivalent to an interactive TUI.** The source detects Claude's reported `slash_commands`, and `with_instructions` passes slash-prefixed prompts without prepending Kivo instructions. However, the command is still launched through the headless path. A command that needs an interactive screen, keyboard input, or a persistent TUI cannot be assumed to work.
6. **The current tool permissions intentionally restrict local-machine capabilities.**
   - Claude is launched with a restricted tool set centered on `Read`, Kivo MCP, and optional web search; shell/write tools are not enabled.
   - Codex is configured with `--sandbox read-only` and `features.shell_tool=false`.
   - Antigravity denies `command(*)`, `write_file(*)`, and `execute_url(*)`, and blocks other configured MCP servers.
7. **Antigravity has a shared global MCP configuration mutation.** Kivo writes the Kivo MCP server entry before a run and restores read-only access afterward. Current source serializes concurrent Antigravity runs because they share this configuration. This must be redesigned or isolated before multi-session concurrency is expanded.
8. **Process lifecycle is tied to Kivo.** Existing shutdown handling stops active runs. A new design must define shutdown/restart semantics explicitly; do not promise a child process continues after Kivo exits unless detached-process supervision is deliberately implemented and tested.
9. **Provider detection is heuristic and uneven.** Antigravity sign-in is inferred from model listing; this can misclassify transient CLI/network errors as signed-out.
10. **The main agent implementation is concentrated in one large file.** Provider launch, session persistence, process supervision, event parsing, and UI events are tightly coupled.

### 3.4 Important product boundary discovered

Kivo is a POS/ERP application with a business-oriented AI assistant connected to store data through Kivo MCP. Its current security model deliberately prevents the assistant from executing arbitrary shell commands or modifying arbitrary local files.

The requested Developer Agent Workspace is a broader capability. Implement it as a **separate workspace/profile with explicit project-folder selection and its own permission policy**. Do not simply remove the current restrictions or reuse the store-assistant system prompt for coding tasks.

Recommended product separation:

- **Kivo Business Assistant:** existing role/branch-aware store assistant; Kivo MCP; current read/write approvals; no arbitrary local shell or project-file access.
- **Developer Workspace:** user-selected local project root; provider-native coding-agent permissions; explicit command/file/network approvals; Git and diff awareness; isolated from POS business permissions.

A user may access both from Kivo, but the trust boundaries and session metadata must be distinct.

### 3.5 Audit gaps — must be closed in Phase 0

The GitHub source review cannot establish the following. Verify locally before implementation:

- Exact current versions and command-line flags for all three installed CLIs.
- Whether the latest Claude Code version exposes a supported SDK/protocol for the required client workflow; compare the supported Agent SDK/programmatic interface with the native CLI TUI. Do not assume an undocumented protocol.
- Codex App Server protocol version and generated schema for the installed Codex CLI.
- Antigravity's current stream-json input support and interactive TUI behavior for the installed version.
- Whether each provider supports reliable session handoff between headless/programmatic and interactive modes, and what context is preserved.
- Windows PTY/ConPTY behavior, terminal resize, Unicode, alternate screen, Ctrl+C, and process-tree cleanup.
- macOS/Linux PTY behavior if those platforms are supported in the release matrix.
- Whether existing session JSON contains fields that would be lost by a new schema.
- Whether the Kivo MCP configuration mutation can be eliminated or isolated for Antigravity.
- Current automated tests, CI coverage, manual QA checklist, and any uncommitted local changes.

Record all results in `docs/agent-workspace-audit.md` before coding.

---

## 4. Target User Experience

### 4.1 Chat-first workspace (default)

Kivo Chat is the main product surface. A user should be able to complete normal agent work without ever opening a terminal. The native CLI is a background runtime, not a UI that must be kept visible.

**Primary Chat Workspace**
- Normal chat composer and message history; this is the default view whenever a session opens.
- Live streaming of assistant text and structured provider events.
- Rich activity timeline for tools, subagents, command execution, file reads/writes, and progress when the provider exposes them.
- Inline approval cards and interactive-question controls; responses are sent back into the same live provider session.
- File attachments and image support where the provider supports them.
- File-change summaries, reviewable diffs, and Git status where available.
- Session controls: stop, interrupt, steer, resume, fork, archive, and close runtime.
- Provider/model/effort selectors based on actual runtime capabilities.
- Context and usage display only when the provider reports reliable values.
- Capability-aware slash-command palette for commands that can be invoked through the provider's supported programmatic interface. Commands that require a native TUI can offer **Open in Terminal** instead.
- Clear runtime indicator (Starting / Ready / Working / Waiting for approval / Reconnecting / Stopped) without exposing terminal noise in the conversation.

**Optional Native Terminal (on demand)**
- Open from a session toolbar action such as **Open Terminal**; never force it at session startup.
- A real terminal emulator backed by a PTY, not a simulated terminal made from text blocks.
- Run or attach to the provider's native interactive command in the selected project directory only through a verified provider-supported resume/handoff path.
- Preserve alternate-screen applications, cursor movement, colors, Unicode, keyboard input, and terminal resize.
- Native slash commands, keyboard shortcuts, confirmation prompts, and provider-specific TUI screens remain owned by the provider.
- Terminal output is not parsed and re-rendered as a fake chat transcript.
- Closing the terminal panel must have an explicit policy: detach/close the terminal view without killing the Chat runtime unless the provider architecture requires a handoff or shutdown.

### 4.2 Optional Terminal invocation and handoff contract

Terminal is a secondary tool, not a second always-visible workspace. The Chat runtime remains the source of truth for the Kivo session unless a provider-specific handoff temporarily transfers control.

1. Opening the terminal must not silently start a second agent against the same native conversation.
2. If the provider supports attaching a terminal to the same live session, use that documented mechanism.
3. If it only supports resume after the Chat transport is closed, show a handoff confirmation and preserve the Kivo event history before transferring control.
4. If safe continuity is unavailable, clearly explain whether Terminal will open a separate session, fork, or resume with limited continuity. Never imply that it is the same live context when it is not.
5. Returning to Chat must reconnect/resume only through documented provider behavior. If Chat must restart its transport, restore the same native session ID where supported.
6. Closing the terminal panel should normally detach the view, not stop the background Chat runtime. Process shutdown and panel close are separate actions.
7. Never attach two independent writers to one provider session unless the provider explicitly supports concurrent clients.


### 4.4 Persistent background runtime — product contract

The user's mental model must be: **start an agent once, then keep talking to that same agent from Kivo Chat**. Do not expose process spawning as a per-message implementation detail.

- **Start Session** creates a provider runtime and waits for a verified ready/initialized state before enabling the composer.
- **Send Message** sends a new turn over the existing provider transport/session. It must not create a fresh CLI process for each message when the adapter supports persistence.
- **Working** streams events into the Chat timeline while the Rust supervisor owns the child process independently of React component mounting and route changes.
- **Follow-up messages** are routed to the same native session. If the provider does not permit sending while a turn is active, Kivo must queue, reject with a clear explanation, or use a supported steer operation; never silently start a parallel writer.
- **Interactive input** (approval, question, tool permission, clarification) is represented as a typed event and answered through the provider's protocol, not by typing into an invisible terminal.
- **Stop Agent** interrupts/stops the provider runtime. **Close Terminal** only closes/detaches the optional terminal surface.
- **App restart** uses persisted Kivo metadata and provider-native resume support. A persisted session record is not proof that an old OS process survived the app exit; the UI must distinguish resumed native context from a still-live process.
- **Provider limitation fallback:** if a provider has no supported persistent chat transport, keep its existing headless/resume path as a compatibility fallback and disclose that it is not a continuously running process. Do not simulate persistence with hidden per-turn process launches.

This contract is the primary acceptance target for the overhaul. Terminal parity is secondary and must not delay a working Chat-first experience.

### 4.3 Session lifecycle states

Use an explicit lifecycle state machine, not a boolean `running` alone:

- `created`
- `starting`
- `ready`
- `running_turn`
- `waiting_for_approval`
- `waiting_for_input`
- `handoff_to_terminal`
- `terminal_attached`
- `interrupting`
- `stopping`
- `stopped`
- `completed`
- `failed`
- `disconnected`
- `recoverable`
- `archived`

A provider adapter maps its native states into these common states while retaining the original provider event for diagnostics and future UI features.

---

## 5. Target Technical Architecture

### 5.1 High-level structure

```text
React 19 / TypeScript / Zustand
┌───────────────────────────────────────────────────────────────┐
│ Kivo Agent Workspace                                          │
│  PRIMARY: Chat UI                                             │
│  Timeline · Tool Activity · Approvals · Questions · Diffs     │
│  OPTIONAL: Terminal Drawer/Panel (opened on demand)           │
│  Session Sidebar · Provider Setup · Runtime Status            │
└──────────────────────────────┬────────────────────────────────┘
                               │ Tauri IPC + typed events
┌──────────────────────────────▼────────────────────────────────┐
│ Rust Agent Core (desktop only where required)                 │
│                                                               │
│  Workspace API / Command Facade                               │
│       │                                                       │
│  Session Registry ─── Persistence (SQLite metadata + events) │
│       │                                                       │
│  Session Orchestrator / Lifecycle State Machine               │
│       │                                                       │
│  Provider Adapter Trait                                       │
│   ├── Claude Code Adapter                                     │
│   ├── Codex App Server Adapter                                │
│   └── Antigravity Adapter                                     │
│       │                                                       │
│  Process Supervisor / PTY Manager / JSON-RPC Transport        │
│       │                                                       │
│  Permissions, Approval Broker, Workspace Scope, Audit Log     │
└──────────────────────────────┬────────────────────────────────┘
                               │ local child processes
        ┌──────────────────────┼───────────────────────┐
        ▼                      ▼                       ▼
 Claude Code              Codex App Server       Antigravity CLI
 Native TUI /             App-server protocol    Stream JSON /
 supported SDK            + optional native TUI  Native TUI
```

### 5.2 Rust module boundaries

Proposed module layout (adapt to the actual repository after Phase 0; do not create duplicate modules if equivalents already exist):

```text
src-tauri/src/agent/
  mod.rs
  api.rs                  # Tauri-facing command facade
  error.rs                # typed errors and provider error mapping
  model.rs                # shared domain types
  registry.rs             # provider and capability registry
  session/
    mod.rs
    manager.rs            # session lifecycle and handoff
    persistence.rs        # SQLite/JSON compatibility layer
    recovery.rs           # startup reconciliation
  runtime/
    mod.rs
    supervisor.rs         # child process lifecycle and process groups
    pty.rs                # PTY create/read/write/resize
    transport.rs          # stdio/JSONL framing and backpressure
  providers/
    mod.rs
    traits.rs
    claude/
      mod.rs
      interactive.rs
      protocol.rs
      capabilities.rs
    codex/
      mod.rs
      app_server.rs
      protocol.rs
      capabilities.rs
      terminal.rs
    antigravity/
      mod.rs
      stream_json.rs
      interactive.rs
      capabilities.rs
  permissions/
    mod.rs
    policy.rs
    approvals.rs
    workspace_scope.rs
  setup/
    mod.rs
    detection.rs
    install.rs
    diagnostics.rs
  events/
    mod.rs
    normalize.rs
```

The existing `commands/agent*.rs` files are live production code. Move behavior incrementally with tests; do not rename or delete the current modules in a single large refactor.

### 5.3 Core domain types

Use typed Rust enums/structs and serialize stable camelCase payloads to TypeScript. Avoid passing arbitrary provider JSON directly into business logic.

Suggested concepts:

- `ProviderId`: `ClaudeCode`, `Codex`, `Antigravity`.
- `WorkspaceKind`: `BusinessAssistant`, `DeveloperProject`.
- `InteractionMode`: `Chat`, `Terminal`.
- `SessionId`: Kivo UUID.
- `NativeSessionRef`: provider ID + provider-native thread/conversation ID + optional provider version/account scope.
- `SessionState`: lifecycle enum defined above.
- `ProviderCapabilities`: booleans/enums for chat protocol, interactive TUI, resume, fork, steer, interrupt, approvals, slash commands, subagents, file changes, MCP, model list, usage, images, and terminal handoff.
- `WorkspacePolicy`: allowed root(s), read/write policy, command policy, network policy, MCP allowlist, approval requirements.
- `AgentEvent`: normalized event plus `provider_payload` (redacted, bounded, optional) for debugging and provider-specific UI.
- `ApprovalRequest`: operation, scope, reason, command/file metadata, expiry, and decision.
- `ProcessHandle`: internal supervised process/PTY identity; never expose raw PIDs as the only session identity.

### 5.4 Provider adapter contract

The shared adapter should expose common lifecycle methods, while each adapter may expose provider-specific methods through a capability-checked extension.

Conceptual interface:

```rust
#[async_trait]
trait ProviderAdapter: Send + Sync {
    async fn detect(&self) -> ProviderDetection;
    async fn capabilities(&self, version: &ProviderVersion) -> ProviderCapabilities;
    async fn start_chat(&self, request: StartChatRequest) -> Result<ProviderSession>;
    async fn send_turn(&self, session: &ProviderSession, input: AgentInput) -> Result<TurnHandle>;
    async fn interrupt(&self, session: &ProviderSession, turn: &TurnHandle) -> Result<()>;
    async fn resume_chat(&self, native_ref: &NativeSessionRef) -> Result<ProviderSession>;
    async fn start_terminal(&self, request: StartTerminalRequest) -> Result<TerminalHandle>;
    async fn handoff(&self, session: &ProviderSession, target: InteractionMode) -> Result<HandoffResult>;
    async fn shutdown(&self, session: &ProviderSession) -> Result<()>;
}
```

This is a design sketch, not a mandate to force all providers into identical semantics. Optional operations should be capability-gated and return a typed `UnsupportedCapability` result. Do not emulate missing native capabilities by silently changing behavior.

### 5.5 Persistence

Use SQLite for queryable session metadata and lifecycle state, leveraging the existing SQLx/SQLite stack. Keep provider-native transcript/history as provider-owned data. Kivo should store its own event log and UI metadata without claiming to be the source of truth for the provider's internal context.

Suggested tables (final schema must follow the Phase 0 migration audit):

- `agent_workspaces`: workspace kind, display name, canonical root, owner, policy ID, created/updated.
- `agent_sessions`: Kivo ID, provider, workspace ID, native session ref, interaction mode, state, model, effort, timestamps, schema version.
- `agent_turns`: turn ID, session ID, provider turn ID, state, start/end, error.
- `agent_events`: ordered event sequence, session/turn ID, event type, normalized JSON, optional redacted provider JSON, timestamp.
- `agent_approvals`: request ID, session/turn, action, scope, decision, actor, timestamp.
- `agent_processes`: ephemeral process identity, transport, PID, start time, last heartbeat; reconcile on startup and never trust a stale PID without verifying process identity.
- `agent_provider_installations`: provider ID, executable path, version, detection timestamp, install source (detected/manual/managed), diagnostics.

Migration requirements:

- Existing `ai/sessions/*.json` files must remain readable.
- Add a one-time importer with idempotent migration markers.
- Preserve `owner`, `provider`, `cli_id`, messages, attachments, summaries, source/import metadata, and timestamps.
- Do not delete old JSON files during initial migration. Keep rollback/export support until the new store has passed release verification.
- Do not store provider access tokens or passwords in session rows or logs.

### 5.6 Event transport

- Use Tauri events for server-to-UI notifications, with a typed event envelope and monotonically increasing per-session sequence.
- Use commands for discrete requests (create session, send turn, interrupt, approve, open terminal, write terminal input, resize terminal).
- Add backpressure and bounded queues. The UI must not be able to make the backend buffer unbounded terminal output.
- Coalesce high-frequency terminal redraws where appropriate, but never corrupt PTY byte streams.
- For JSONL provider protocols, preserve raw line boundaries and handle partial lines, oversized events, invalid JSON, and stderr independently.
- Persist important state transitions and approval decisions; optionally sample or redact high-volume token deltas.

---

## 6. Provider-Specific Integration Strategy

### 6.1 Claude Code

**Current integration:** headless `claude -p` with stream-json output, Kivo MCP configuration, restricted tool allowlist, optional model/effort, and `--resume` for existing native sessions.

**Target:**
- Chat Workspace: evaluate the supported Claude Code programmatic integration/Agent SDK and the currently supported headless streaming interface. Select the officially supported path for long-lived, structured client sessions.
- Terminal Workspace: launch the native `claude` interactive TUI through the managed PTY in the selected project root.
- Preserve provider-native session IDs and use documented resume behavior.
- Expose slash commands only when supported by the selected interaction mode. The interactive TUI is the authoritative way to use commands requiring TUI state, keyboard input, or interactive prompts.
- Preserve subagent/tool activity where the provider protocol exposes it; do not flatten nested agent events into ordinary assistant text.
- Treat user settings/hooks/MCP configuration as a deliberate trust decision. The current code intentionally ignores personal settings for the business assistant; Developer Workspace may offer a separately reviewed configuration policy with visible disclosure.

**Must verify in Phase 0:**
- Current Claude Code CLI version and supported command flags.
- Official Agent SDK/programmatic support, session lifecycle, resume, cancellation, and permission callbacks.
- Whether Remote Control is available only through native interactive session or can be controlled through a supported API.
- How to map native session history and tool events without scraping undocumented output.

### 6.2 Codex

**Current integration:** `codex exec --json`, optional `resume`, read-only sandbox, shell tool disabled, Kivo MCP configuration passed through CLI config overrides, and JSON event parsing.

**Target:**
- Use **Codex App Server** as the primary Chat Workspace integration. It is purpose-built as the rich-client protocol.
- Start `codex app-server` as a supervised child process using stdio JSON-RPC.
- Follow the required `initialize` → `initialized` handshake.
- Implement request IDs, response correlation, notifications, timeouts, reconnect policy, and bounded queues.
- Use native thread/turn APIs for start/resume/fork/archive, turn start/steer/interrupt, approval events, command execution, file changes, and other supported capabilities.
- Generate or obtain schemas from the exact installed CLI version; do not hard-code a stale schema.
- Terminal Workspace: provide native `codex` TUI through PTY, or use documented remote-terminal connection only if its support/stability is verified. Keep the first version local.
- Keep the current `codex exec` route for scheduled/headless tasks and as a fallback until App Server parity is demonstrated.

**Must verify in Phase 0:**
- Installed Codex version and App Server schema.
- Supported methods and approval semantics for that version.
- Local stdio transport behavior and process shutdown.
- Native thread handoff between App Server and CLI TUI.
- Sandbox/approval behavior under Developer Workspace vs Business Assistant.

### 6.3 Antigravity

**Current integration:** `agy --print=...` with stream-json output, provider conversation ID, model/effort selection, Kivo MCP added to a global Antigravity MCP configuration, and a serialized single-run restriction because the MCP configuration is shared.

**Target:**
- Chat Workspace: first test Antigravity's documented persistent stream-json mode. The current official CLI documentation describes `--input-format stream-json` together with `--output-format stream-json`, where one process accepts multiple user turns through stdin and emits a result per turn. This may provide a persistent non-TUI Chat Workspace without requiring a speculative protocol.
- Terminal Workspace: launch `agy` interactive TUI via PTY, preserving native slash commands such as `/resume`, `/rewind`, `/model`, `/context`, `/tasks`, `/usage`, and `/diff` where supported by the installed version.
- Prefer project-scoped MCP configuration if officially supported. If the CLI only supports global configuration, implement safe config snapshot/merge/restore with a cross-process lock and crash recovery; never overwrite unrelated user MCP settings.
- Do not mutate global user config concurrently without a lock.
- Remove the hard-coded single-session restriction only after MCP isolation and per-session permissions are proven safe.

**Must verify in Phase 0:**
- Current CLI version and exact stream-json request/event schema.
- Multi-turn process behavior and result boundaries.
- Session resume/handoff between stream-json and interactive TUI.
- Config file location, project-scoped settings support, and safe MCP registration.
- Permission precedence and execution-mode semantics.

### 6.4 Provider capability matrix

Maintain a runtime capability matrix instead of assuming feature parity:

| Capability | Claude Code | Codex | Antigravity |
|---|---|---|---|
| Chat protocol | Verify supported SDK/streaming path | App Server | Persistent stream-json |
| Native interactive TUI | Yes; verify version | Yes; verify version | Yes |
| Provider-native session ID | Yes | Yes | Yes |
| Resume | Verify | App Server thread resume + CLI support | Verify |
| Steer active turn | Verify supported API | App Server `turn/steer` | Verify |
| Interrupt | Verify | App Server `turn/interrupt` | Verify |
| Slash commands | TUI-native; partial in headless | Provider-specific; verify | TUI-native |
| Structured approvals | Verify | App Server events | Verify |
| Tool/subagent events | Structured stream/SDK dependent | App Server items/events | Stream-json events |
| PTY terminal | Yes | Yes | Yes |
| MCP integration | Supported; config strategy to verify | Supported; config strategy to verify | Current implementation uses global config; isolation required |

The matrix is intentionally conservative. Phase 0 must update it from actual official documentation and installed-version probes.

---

## 7. Setup, Installation, and Diagnostics

Create an Agent Manager separate from MCP Server Settings.

### 7.1 Provider cards

Each provider card should show:

- Detected / not detected / unsupported platform.
- Executable path (with a reveal/copy action).
- Installed version.
- Authentication state: signed in / signed out / unknown / probe failed.
- Available models and supported effort levels, if reliably discoverable.
- Last diagnostics result.
- Update availability, when the provider exposes a reliable version source.
- Actions: Install, Sign in, Recheck, Open native terminal, View diagnostics.

### 7.2 Installation policy

- Prefer official provider installation instructions and official distribution channels.
- Do not silently pipe remote scripts into a shell without showing the source and obtaining user confirmation.
- Provide manual install instructions when managed installation is not officially supported.
- Never require Kivo to read provider passwords or browser cookies.
- Authentication should happen through the provider's own login flow.
- Detect installer type and executable path after install; do not assume PATH is refreshed in an already-running Kivo process.
- Verify the installed executable by running a bounded version/help probe.
- Avoid automatic upgrades that can break the user's current workflow. Offer update and recheck actions with a visible version delta.

### 7.3 Diagnostics bundle

Collect, redact, and export:

- Kivo version/build/platform.
- Provider executable path and version.
- Authentication probe status (never auth secrets).
- Protocol handshake result.
- PTY capability check.
- Relevant process exit code and bounded stderr tail.
- Session state and provider-native ID (allow user to redact ID).
- Provider adapter version/schema version.
- Kivo MCP health state, without bearer token.
- Timestamp and correlation ID.

---

## 8. Permissions and Security Model

This is a release-blocking area.

### 8.1 Separate trust profiles

**Business Assistant profile**
- Preserve existing `agent_policy`, branch/owner scope, Kivo MCP token scoping, and `agent_approval`.
- Keep current restrictions on local shell and arbitrary local files.
- Store mutations remain approval-gated.
- Scheduled tasks remain read-only and headless.

**Developer Project profile**
- User must explicitly select and confirm a project root.
- Default file access is scoped to the selected project.
- Default command policy is ask-before-run for commands that can modify state or access network.
- Show the exact command, working directory, and reason before approval.
- Separate approvals for file write, shell command, network access, external MCP tool, Git mutation, and destructive operation.
- Make provider execution mode and sandbox visible; never imply Kivo's UI approval is a substitute for the provider's own sandbox.
- Provide an emergency stop that terminates the supervised process tree and revokes temporary credentials.
- Do not inherit the Business Assistant's Kivo store-write token.
- Kivo MCP access in Developer Workspace must be opt-in and read-only by default, with a distinct token and explicit branch/workspace context.

### 8.2 Secrets

- Never place bearer tokens in command-line arguments if environment variables or protected temporary files are supported.
- Ensure temporary secret files have restrictive permissions and are removed on success, error, cancellation, and crash recovery.
- Redact tokens, auth headers, environment values, and sensitive file paths from logs.
- Do not log full prompts by default in diagnostics.
- Do not store provider auth credentials in Kivo's SQLite database.
- Use OS-native credential storage only if Kivo itself must store a Kivo-owned secret; provider login remains provider-owned.

### 8.3 Process and filesystem safety

- Validate executable path and working directory.
- Canonicalize project roots and reject path traversal/symlink escapes where policy requires confinement.
- Avoid shell string concatenation. Pass argument arrays to process creation.
- Track process identity, not only PID; protect against PID reuse during recovery/termination.
- Use process groups/job objects for complete termination.
- Set limits for output size, event size, queue depth, and attachment size.
- Keep provider stdout protocol separate from stderr diagnostics.
- Never execute a provider-supplied command from the React frontend.
- Do not expose arbitrary local filesystem APIs to the Business Assistant.

---

## 9. Frontend Architecture

### 9.1 Suggested React structure

Adapt to current conventions after audit; avoid introducing a second state library if Zustand is already used.

```text
src/
  features/agent-workspace/
    components/
      WorkspaceShell.tsx
      WorkspaceModeSwitch.tsx
      SessionSidebar.tsx
      SessionHeader.tsx
      ProviderPicker.tsx
      ModelPicker.tsx
      Chat/
        ChatTimeline.tsx
        ChatComposer.tsx
        AgentEventCard.tsx
        ToolActivity.tsx
        ApprovalCard.tsx
        FileChangeCard.tsx
        DiffReview.tsx
      Terminal/
        TerminalPanel.tsx
        TerminalToolbar.tsx
        TerminalStatus.tsx
      Setup/
        AgentManager.tsx
        ProviderCard.tsx
        DiagnosticsPanel.tsx
    stores/
      agentWorkspaceStore.ts
    hooks/
      useAgentEvents.ts
      useSessionLifecycle.ts
      useTerminal.ts
    api/
      agentWorkspace.ts
    types/
      agent.ts
```

### 9.2 Chat-first UI behavior

- Opening or creating a session always lands in Chat, not Terminal or a split-screen layout.
- The chat timeline is the primary representation of the agent's work. Render provider events as typed UI components rather than dumping raw CLI output into message bubbles.
- Keep a compact runtime status indicator visible while the provider process runs in the background.
- Tool activity should expose provider-native tool name, state, duration, and bounded details. Expand raw diagnostic details only on demand.
- Interactive questions and permission requests must appear inline and route the user's answer/decision to the same provider session.
- File diffs should be explicit and reviewable; no hidden file writes.
- Provide an **Open Terminal** action only when the provider's terminal capability is available and the current session can be safely handed off or attached.
- Terminal opens in an optional drawer/panel/modal; it must not replace the chat as the persistent home of the session.
- Closing the terminal view does not equal stopping the agent. Provide separate **Close Terminal** and **Stop Agent** actions.
- Preserve current ChatMessages rendering until the new event model has parity.
- Session state must remain accurate when the user changes routes or closes/reopens the AI window.
- Support keyboard navigation and accessibility without intercepting provider terminal keystrokes.

### 9.3 Terminal technology decision

During Phase 0, evaluate a maintained cross-platform terminal emulator for the frontend and a Rust PTY implementation that supports Windows ConPTY and Unix PTYs. Record the selected libraries, licenses, maintenance status, resize semantics, Unicode behavior, and Tauri integration.

Do not choose a terminal library solely because it renders text. It must support alternate screen buffers, cursor positioning, ANSI color, keyboard input, resize, and long-running interactive TUIs.

---

## 10. Implementation Roadmap

**Implementation starts only after Phase 0 audit approval.** Every phase should land as a small, independently testable change. Keep existing chat and scheduled-task behavior working throughout.

### Phase 0 — Audit, baseline, and design freeze (P0, no code changes)

Tasks:
1. Checkout the exact baseline commit and confirm the working tree is clean. Preserve any user changes.
2. Run current frontend build/typecheck and Rust tests; record failures before making changes.
3. Map every agent-related Tauri command, event, store, component, and file dependency.
4. Trace one complete new-chat turn and one resumed turn for each provider.
5. Trace Kivo MCP token creation, approval, release, and Antigravity global config mutation.
6. Inspect all existing agent-related tests and add no production changes during this phase.
7. Probe actual installed CLI versions and collect `--version` and relevant `--help` output.
8. Verify official provider documentation for interactive mode, persistent protocol, resume, interrupt, approval, and handoff.
9. Test PTY feasibility on every target platform in the intended release matrix.
10. Write `docs/agent-workspace-audit.md` with file map, call graph, test baseline, provider capability matrix, security risks, migration risks, and a list of code paths to preserve.
11. Update this plan if findings contradict assumptions.

Exit criteria:
- All three providers have a verified integration strategy.
- Existing business-assistant behavior and security invariants are documented.
- Session migration strategy is tested against copies of existing session JSON.
- PTY and terminal emulator choices are justified.
- Baseline tests/build results are recorded.
- No production code changed in Phase 0.

### Phase 1 — Characterization tests and stable domain model (P0)

Tasks:
1. Add tests around current provider argument construction and event parsers before moving code.
2. Add golden fixtures for Claude, Codex, and Antigravity events from supported versions.
3. Define typed provider IDs, workspace kind, interaction mode, lifecycle states, capabilities, and normalized events.
4. Add schema versioning to Kivo session metadata.
5. Preserve existing TypeScript interfaces through a compatibility adapter.
6. Add tests for owner isolation, provider mismatch, branch scope, approval release, and cancellation.

Exit criteria:
- Existing provider tests pass unchanged or have an explicitly reviewed equivalent.
- Old session JSON deserializes without data loss.
- Business Assistant policy tests prove no permission broadening.

### Phase 2 — Refactor backend into provider adapters (P0)

Tasks:
1. Extract current Claude/Codex/Antigravity launch builders and event parsers into provider modules without changing behavior.
2. Extract session persistence and process supervision behind interfaces.
3. Replace stringly typed provider/state logic with typed enums and errors.
4. Keep the existing one-process-per-turn headless path as a compatibility mode.
5. Keep `run_headless` for scheduled tasks independent of interactive session services.
6. Add protocol-version metadata to provider diagnostics.

Exit criteria:
- No intended behavior change.
- All three existing providers still answer, resume, stream, stop, and persist.
- Scheduled tasks continue to run read-only.
- No regression in MCP approval behavior.

### Phase 3 — Agent Setup & Diagnostics (P0)

Tasks:
1. Implement a provider installation registry and reliable executable detection.
2. Separate authentication states: signed in, signed out, unknown, probe failed.
3. Add provider version/help probes with timeouts.
4. Add official install guidance and explicit user-confirmed managed install only where appropriate.
5. Add provider-owned login flow without exposing credentials to Kivo.
6. Add diagnostics export with redaction.
7. Add re-detection after installation and update.

Exit criteria:
- All three providers are visible in Agent Manager.
- Missing CLI, invalid PATH, signed-out, outdated, and probe-failure states are distinguishable.
- Setup never silently executes untrusted installer commands.
- Credentials are not captured or logged.

### Phase 4 — Persistent Chat transports (P0)

Tasks:
1. Implement Codex App Server adapter over supervised stdio JSON-RPC.
2. Implement Antigravity persistent stream-json process if Phase 0 confirms the documented schema/version.
3. Implement Claude Code's verified supported programmatic/streaming integration.
4. Maintain a long-lived transport per provider session or provider server process according to the provider's documented lifecycle.
5. Implement turn start, streamed deltas, tool events, approvals, interrupt, resume, and error recovery.
6. Add request/response correlation, bounded event queues, heartbeats, and reconnect behavior.
7. Keep old headless adapters as fallback until parity and reliability are demonstrated.

Exit criteria:
- Chat no longer needs to spawn a fresh CLI process for every turn on supported persistent adapters.
- A session can handle multiple sequential turns without losing native context.
- Interrupt and error states are deterministic.
- Provider-specific events are retained.
- Existing chat history and attachment behavior still work.

### Phase 5 — Session Registry, persistence, and recovery (P0)

Tasks:
1. Implement the session lifecycle state machine.
2. Add SQLite metadata tables using the repository's migration conventions.
3. Import existing JSON sessions idempotently; preserve original files initially.
4. Store provider-native IDs and protocol/version metadata.
5. Add startup reconciliation for stale process records and interrupted turns.
6. Add explicit resume, fork, archive, and delete semantics only where provider support is verified.
7. Add session event sequence numbers and recovery from the last persisted event.
8. Define Kivo shutdown behavior: gracefully interrupt or close active processes by default; detached/background persistence is a later opt-in feature.

Exit criteria:
- Kivo restart does not corrupt session history.
- A stale `running` state is repaired and presented honestly.
- Native sessions can be resumed when supported.
- Existing imported chats remain visible.

### Phase 6 — Optional Native Terminal (P1, secondary to Chat)

Tasks:
1. Add Rust PTY creation/read/write/resize/close commands and typed terminal events behind a desktop-only service.
2. Integrate the selected terminal emulator into an optional drawer/panel that is closed by default.
3. Implement terminal resize, Unicode, ANSI, alternate screen, keyboard input, paste, and Ctrl+C.
4. Add provider-specific terminal launch profiles and working-directory selection.
5. Implement only the verified provider-specific attach/resume/handoff path; document providers that require a separate/forked terminal session.
6. Ensure **Close Terminal** detaches/closes the terminal surface without implicitly stopping the background Chat runtime, unless a provider limitation makes that impossible and the user explicitly confirms.
7. Add emergency stop and process-tree cleanup as a separate agent/session action.
8. Ensure terminal output is not persisted as if it were structured chat text; optionally persist bounded terminal scrollback separately with user controls.

Exit criteria:
- The optional terminal launches native TUIs for providers verified in Phase 0 on supported desktop targets.
- Native slash commands and interactive prompts work in terminal mode.
- Chat remains the default interface before and after terminal use wherever supported.
- Handoff limitations are explicit and no duplicate concurrent writers are created.
- Closing the terminal panel has predictable behavior and does not unexpectedly kill the agent.

### Phase 7 — Developer Workspace security and project integration (P1)

Tasks:
1. Add explicit Developer Project workspace creation and canonical project-root selection.
2. Implement a separate permission profile from Business Assistant.
3. Add approval UI for file writes, shell commands, external MCP, network, and Git mutations.
4. Integrate Git status, diff, changed files, and branch information.
5. Add provider capability-aware file-change/review cards in Chat Workspace.
6. Keep store data and store-write tokens unavailable to Developer Project sessions by default.
7. Add tests for path traversal, symlink escapes, command argument injection, and approval bypass attempts.

Exit criteria:
- The user sees exactly which project a session can access.
- Business Assistant security tests remain unchanged and passing.
- Developer Workspace approvals are enforced in the backend, not just in React.
- Git operations are visible and destructive operations require confirmation.

### Phase 8 — Unified UI, parity, and advanced capabilities (P1/P2)

Tasks:
1. Complete the chat-first workspace UI and runtime status experience; keep terminal access optional.
2. Add capability-aware slash command palette and provider-specific command help.
3. Add subagent visibility, model/effort settings, context/usage, review/diff, and other features only where exposed by the provider.
4. Add multi-session sidebar, search, archive, fork, and session recovery UX.
5. Add keyboard shortcuts and accessibility.
6. Add per-provider troubleshooting and update workflow.
7. Consider mobile as a remote viewer/controller only after desktop session security and transport are stable.

Exit criteria:
- All three providers have a clear, honest capability matrix in the UI.
- Provider-specific features remain accessible without false parity.
- The user can switch between Chat and Terminal with a clear, safe handoff.
- No regression in POS, sync, MCP, or scheduled AI tasks.

---


### Delivery priority clarification — Chat-first

The phases above are dependency-oriented, but implementation priority must follow this product order:

1. **First usable release:** audit, characterization tests, provider adapters, setup/diagnostics, persistent Chat transports, session registry/recovery, inline approvals/questions, and chat event rendering.
2. **Second release:** richer provider-native capability exposure in Chat (tool/subagent detail, steering, slash-command palette where supported, file-change/diff review, context/usage).
3. **Optional terminal release:** PTY + terminal emulator + verified provider handoff/attach. This is deliberately not a blocker for the first Chat-first release unless a provider capability has no supported programmatic alternative and is essential to safe interaction.

Do not build a permanent split view. Do not make terminal visibility a prerequisite for agent startup, follow-up messages, approval handling, or session recovery.

## 11. Test Strategy and Acceptance Criteria

### 11.1 Automated tests

**Unit**
- Provider detection and version parsing.
- Command/argument construction.
- Protocol framing and request correlation.
- Event normalization for every provider.
- Session state transitions.
- Persistence serialization/migration.
- Capability gating.
- Redaction.
- Permission evaluation and approval decisions.

**Integration**
- Spawn a fake provider executable that emits known JSONL events.
- Simulate delayed output, partial lines, invalid JSON, large events, stderr output, non-zero exit, and early process death.
- Verify interrupt and process-tree cleanup.
- Verify session resume and handoff with provider test doubles.
- Verify Kivo restart reconciliation.
- Verify Antigravity config lock/restore/recovery.
- Verify Codex App Server handshake and notification flow using fixtures or a local supported binary.
- Verify PTY resize, Unicode, ANSI, alternate screen, and Ctrl+C.

**Regression**
- Existing Kivo chat history.
- Attachments and images.
- Usage reporting.
- Context compaction.
- Chat import.
- Approval queue.
- Store data read/write policy.
- Scheduled tasks remain headless/read-only.
- MCP server remains localhost-bound and token-protected.
- POS, inventory, purchasing, accounting, LAN sync, cloud sync, Windows installer, and Android build.

### 11.2 Manual acceptance scenarios

1. Install each provider from a clean Windows account and confirm Kivo detects it.
2. Sign in through the provider's own flow and verify Kivo never sees the password.
3. Start a Chat session, send multiple turns, close/reopen Kivo, and resume.
4. Run a long task, inspect live events, and interrupt it.
5. Switch Chat → Terminal → Chat for each provider and verify native context continuity or the expected explicit fallback.
6. Use native slash commands and interactive prompts in Terminal mode.
7. Run two independent sessions for each provider within documented concurrency limits.
8. Disconnect network during a turn and verify a recoverable error rather than a stuck session.
9. Force-close Kivo and verify startup reconciliation.
10. Confirm a Business Assistant cannot execute local shell or write arbitrary local files.
11. Confirm Developer Workspace cannot access outside its selected root without the configured approval.
12. Confirm Kivo MCP write actions still require the existing approval flow.
13. Confirm the Antigravity user's pre-existing MCP configuration is preserved exactly.
14. Confirm a scheduled task still uses the headless read-only path.
15. Build and test the supported desktop installers; ensure Android compilation remains unaffected.

### 11.3 Release gates

Do not release unless:
- All P0 acceptance criteria pass.
- No critical/high security finding remains open.
- Existing Business Assistant and POS regression suites pass.
- Provider capability limitations are disclosed in the UI.
- Session migration has backup/rollback evidence.
- Windows process cleanup and PTY behavior pass manual QA.
- Diagnostics do not contain secrets.
- The release notes distinguish supported native features from planned/unsupported ones.

---

## 12. Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Provider CLI flags/protocols change | Chat integration breaks | Version probes, adapter version gates, fixtures, compatibility fallback |
| Native TUI and chat cannot share a live session | Lost context or duplicate turns | Explicit handoff; provider-native resume; fork/new-session fallback |
| PTY behavior differs by OS | Terminal instability | Phase 0 platform spike; target only verified desktop OSes |
| Antigravity global MCP config is modified | User config corruption or cross-session permission leak | Project scope if supported; otherwise lock, snapshot, merge, restore, crash recovery |
| Existing JSON sessions are migrated incorrectly | Lost history | Idempotent importer, backups, compatibility reader, rollback |
| Developer permissions broaden the current POS assistant | Local file/data compromise | Separate workspace kind, policy engine, tokens, and regression tests |
| Long-lived processes leak resources | Performance and stability | Supervisor, idle timeout policy, explicit close, metrics and recovery |
| Provider-native event schema changes | Broken UI state | Schema/version negotiation and provider fixtures |
| Frontend terminal rendering drops control sequences | TUI unusable | Use a real terminal emulator; never parse TUI output as chat |
| Multiple sessions mutate shared provider config | Race conditions | Per-session isolation or provider-wide lock and capability-aware concurrency |

---

## 13. Engineering Rules — Must Follow

1. **Audit first. No production code changes during Phase 0.**
2. Do not rewrite `agent.rs` in one pass. Extract tested behavior incrementally.
3. Do not remove the existing headless path; scheduled tasks and fallback workflows depend on it.
4. Do not relax Business Assistant permissions to make Developer Workspace work.
5. Do not invent provider capabilities. Detect, document, and gate them.
6. Do not rely on undocumented CLI output or scrape terminal UI text to infer structured events.
7. Do not pass secrets in command-line arguments where safer supported channels exist.
8. Do not let React own child process lifecycle.
9. Do not persist raw terminal escape streams in the chat event model.
10. Do not claim a Chat/Terminal handoff preserves context until it has been verified for that provider/version.
11. Preserve current POS, MCP, scheduled-task, attachment, import, and approval behavior.
12. Make each phase independently buildable and testable.
13. Before each phase, inspect the current branch and working tree; never overwrite uncommitted user work.
14. Record architectural decisions and provider capability changes in documentation.

---

## 14. Phase 0 Audit Checklist

Use this checklist before writing implementation code:

- [ ] Confirm repository HEAD and clean working tree.
- [ ] Record frontend build/typecheck baseline.
- [ ] Record Rust test/build baseline.
- [ ] Map all agent commands and event listeners.
- [ ] Map all session JSON fields and migration consumers.
- [ ] Trace new/resumed turns for Claude Code.
- [ ] Trace new/resumed turns for Codex.
- [ ] Trace new/resumed turns for Antigravity.
- [ ] Verify actual CLI versions and flags.
- [ ] Verify official Claude programmatic/interactive integration path.
- [ ] Verify Codex App Server schema and supported methods.
- [ ] Verify Antigravity persistent stream-json and TUI behavior.
- [ ] Verify provider-native session handoff for all three.
- [ ] Verify PTY feasibility and terminal emulator choice.
- [ ] Audit Antigravity MCP global config mutation and concurrency.
- [ ] Audit current Kivo MCP token/approval lifecycle.
- [ ] Audit Windows process tree shutdown and restart behavior.
- [ ] Confirm desktop/mobile build boundaries.
- [ ] Write `docs/agent-workspace-audit.md`.
- [ ] Update this plan from verified findings.
- [ ] Obtain approval before Phase 1 implementation begins.

---

## 15. Official Documentation References

Use the provider's current documentation and the installed CLI's own versioned help/schema as the source of truth. Re-check these links during Phase 0 because CLI capabilities and protocol schemas evolve.

- OpenAI Codex App Server: https://learn.chatgpt.com/docs/app-server
- OpenAI Codex App Server architecture: https://openai.com/index/unlocking-the-codex-harness/
- Codex App Server source/README: https://github.com/openai/codex/tree/main/codex-rs/app-server
- Google Antigravity CLI getting started: https://antigravity.google/docs/cli/getting-started
- Google Antigravity CLI features: https://antigravity.google/docs/cli/features/
- Google Antigravity headless mode and stream-json: https://antigravity.google/docs/cli/headless/
- Google Antigravity slash commands: https://antigravity.google/docs/slash-commands/
- Anthropic Claude Code documentation: https://docs.anthropic.com/en/docs/claude-code/overview
- Anthropic Claude Agent SDK documentation: https://docs.anthropic.com/en/docs/claude-code/sdk

---

## 16. Definition of Done

The overhaul is complete when Kivo provides a reliable **chat-first agent workspace** backed by persistent, provider-native sessions for Claude Code, Codex, and Antigravity; users can complete normal agent workflows entirely in Kivo Chat with live structured events, approvals, interactive questions, file changes, and session recovery; the native terminal is available only as an optional on-demand surface for provider-native TUI workflows; provider-native session identity and context are preserved wherever officially supported; permissions are enforced in Rust; the Business Assistant remains isolated from arbitrary developer-machine access; and the existing Kivo POS/ERP, MCP, approvals, scheduled tasks, and mobile build continue to work.

**Immediate next action:** execute Phase 0 only. Produce `docs/agent-workspace-audit.md` with verified runtime findings, then revise this plan before touching production code.
