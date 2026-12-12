# Agent Workspace: Phase 0 Audit

- Date: 2026-12-12
- Plan audited against: `agent-workspace-overhaul-plan.md`, including the chat-first revision `d68c83d` (see section 12)
- Code audited: `main` at `d26998d` (the plan's baseline `1c4faf0` plus `bc8ea7e` "Terminal CLI" and `d26998d` cashier changes)
- Production code changed during this phase: **none**
- Security findings that are not yet fixed are kept outside this public repository. See section 8.

## 1. Headline corrections to the plan

| # | Plan says | Verified |
|---|---|---|
| 1 | No managed PTY layer, no interactive TUI | `bc8ea7e` already ships it: `portable-pty` + xterm.js, owner only, with setup and login. Phase 6 is largely built. |
| 2 | Antigravity only reads MCP from the global config | `agy` 1.5.29 loads `<cwd>/.agents/mcp_config.json`, and `agy acp` takes `mcpServers` per session. The global mutation and the one-run-at-a-time limit can both go. |
| 3 | Antigravity chat should use persistent stream-json | That works, but `agy acp` (Agent Client Protocol, not mentioned in the plan) also gives cancel, permission requests, resume, fork and list. |
| 4 | Claude Code: evaluate the Agent SDK | The SDK is Python/TypeScript only and Anthropic restricts claude.ai login for third-party SDK products. A persistent `claude -p --input-format stream-json` process works and needs neither. |
| 5 | New SQLite event store is P0 | Not needed for persistent transports. If added, its tables must be excluded from database export and device sync. |

## 2. Baseline

| Check | Result |
|---|---|
| `npx tsc --noEmit -p .` | clean |
| `npx vite build` | succeeds |
| `cargo test --lib` | 134 passed, 0 failed, 4 ignored |
| GitHub `Build` workflow on `d26998d` | success |
| Android build | not run locally (no SDK); covered by CI |
| Release targets | Windows (NSIS, MSI) and Android. No macOS or Linux desktop builds, so PTY work only has to be verified on Windows. |

## 3. Code map

### 3.1 Backend (`src-tauri/src/commands`)

| File | Lines | Role |
|---|---|---|
| `agent.rs` | ~1800 | discovery, probes, session JSON, launch builders, process supervision, event parsers, headless runs |
| `agent_terminal.rs` | ~380 | PTY terminals: CLI, setup, login |
| `agent_approval.rs` | ~540 | per-run MCP tokens and approval queue |
| `agent_policy.rs` | ~240 | role/user/provider/model/effort policy |
| `agent_files.rs`, `agent_images.rs` | ~630 | attachments |
| `agent_usage.rs` | ~370 | plan usage |
| `agent_import.rs` | ~490 | import of native chat history |
| `agent_tasks.rs` | ~480 | scheduled headless tasks, e-mail |
| `agent_reports.rs` | ~450 | issue reports |
| `mcp.rs`, `mcp_ext.rs` | ~4000 | Kivo MCP server and tools |

### 3.2 Tauri commands and events

- Chat: `agent_providers`, `agent_login`, `agent_list_sessions`, `agent_get_session`, `agent_rename_session`, `agent_delete_session`, `agent_send`, `agent_stop`
- Terminal: `term_open`, `term_write`, `term_resize`, `term_attach`, `term_list`, `term_close`
- Policy, approvals, files: `agent_access`, `agent_set_policy`, `agent_approvals`, `agent_approval_resolve`, `agent_image`, `agent_fetch_image`
- Other: `agent_usage`, `agent_usage_refresh`, `import_list`, `import_chats`, `task_*`, `report_*`, MCP server commands
- Events: `kivo:agent` (whole session), `kivo:approval`, `kivo:term`, `kivo:term-exit`
- None of the agent or terminal commands is served by the LAN/online RPC dispatcher.

### 3.3 One chat turn (all providers)

`agent_send` → resolve user and policy → find binary → load or create session JSON → reserve a slot in `RUNNING` → `mcp::agent_access` mints a per-run token → optional summarize-first turn → `start()` builds the provider command, spawns it, parses JSONL, emits `kivo:agent`, saves periodically → on exit: remove secret file, restore read-only agy config, release token.

| | New chat | Resume |
|---|---|---|
| Claude | `-p --output-format stream-json`, restricted tools, `--mcp-config` temp file, `--permission-mode dontAsk`, `--setting-sources ""`, `--strict-mcp-config` | adds `--resume <id>` |
| Codex | `exec --json --ignore-user-config --sandbox read-only`, shell tool off, token in env | adds `resume <thread-id>` |
| Antigravity | `agy mcp add` into the global config, then `--print=... --output-format stream-json --settings <allow/deny>` | adds `--conversation <id>` |

Verified live earlier in this project: new and resumed turns for Claude and Antigravity, including imported chats. Codex turns have never been run (not installed).

### 3.4 Session JSON (`<app data>/ai/sessions/<id>.json`)

Fields: `id, owner, provider, title, cli_id, created_at, updated_at, messages, running, model, effort, mode, commands, context_tokens, summary, source`. Part types seen: `text, tool, notice` (the code also has `error, image, file`).

All 11 local files checked (4 real, 7 test copies) parse as JSON and carry `cli_id`. Fields added later have `#[serde(default)]`; some real files lack `source` and still load. Any new store must keep every field above.

## 4. Provider verification

Versions: Claude Code 2.1.346, Antigravity 1.5.29, Codex not installed (0.177.3 fetched into a temporary folder for protocol checks only), Node 26.12.1, rustc 1.100.1.

Probes used an empty folder, the cheapest Claude model with tools off (except the approval test), and a local stub MCP server.

### 4.1 Claude Code

| Capability | Result |
|---|---|
| Several turns in one process (`--input-format stream-json`) | **Verified.** Context kept, same session ID. |
| Resume in a new process | **Verified.** Same session ID. |
| Interrupt over stdin (`control_request` / `interrupt`) | Works, but **not documented** at CLI level. The documented routes are a signal or the SDK. |
| Approval of tool use (`--permission-prompt-tool`) | **Verified** and documented: the CLI asked a local MCP tool, the deny was honoured, nothing was written. |
| Handoff: headless → TUI (`--resume` in ConPTY) → headless | **Verified** both ways, same session ID. |
| Remote Control | Interactive only, no programmatic API. Needs a claude.ai login on a paid plan; API keys cannot use it. |
| Concurrency | Two writers on one session lose messages (documented). Handoff must be exclusive. |

Stdin message shape used: `{"type":"user","message":{"role":"user","content":...}}` (documented only through the SDK examples).

### 4.2 Antigravity

| Capability | Result |
|---|---|
| Persistent stream-json (`{"event":"user","message":{"content":...}}`) | **Verified** and documented. Control events and slash commands are rejected, so no interrupt or approval channel. |
| `agy acp`: initialize, `session/new`, models, modes | **Verified.** Modes include `default` (ask before edits and commands), `accept-edits`, `auto`. |
| `agy acp`: `session/cancel` | **Verified** (`stopReason: cancelled`). |
| `agy acp`: `session/request_permission` | **Verified**: asked before a shell command, `reject_once` blocked it. |
| `agy acp`: per-session HTTP MCP server | **Verified.** |
| `agy acp`: advertised resume, load, fork, list | Advertised in capabilities, not exercised. |
| ACP session → `agy --conversation <id>` (print mode) | **Verified**, same ID, context kept. TUI resume not exercised. |
| Workspace `.agents/mcp_config.json` in print mode | **Verified** (documented). |
| Per-run permission rules under ACP | **Gap.** `agy acp` has no `--settings` flag. |

### 4.3 Codex

| Capability | Result |
|---|---|
| `app-server` handshake, `account/read`, `thread/start` while signed out | **Verified** (stdio JSONL, 0.177.3). |
| `app-server generate-json-schema` | **Verified**: includes `thread/{start,resume,fork,list,archive,compact}`, `turn/{start,steer,interrupt}`, command, file-change and permission approval requests. |
| Turns, approvals, handoff to `codex resume` | **Not verified.** Needs a signed-in account. |
| Stability | The CLI itself labels `app-server` experimental. Pin and check the version at runtime. |

### 4.4 Terms to confirm before building on them

- Anthropic (Agent SDK overview): "Unless previously approved, Anthropic does not allow third party developers to offer claude.ai login or rate limits for their products, including agents built on the Claude Agent SDK." Whether this covers an app that launches the user's own signed-in CLI is not addressed.
- OpenAI (App Server page, via a summarizing fetch): "App-server authentication has never been permitted for commercial or hosted services."

Kivo is a commercial-style POS. The owner should read both pages, or ask the vendors, before Phase 4.

## 5. PTY (Windows ConPTY, `portable-pty` 0.9)

| Check | Result |
|---|---|
| Unicode round trip | pass |
| Resize seen by the child | pass |
| Ctrl+C from a normal GUI-launched process | pass (fails when the host was started from Git Bash, which is not how Kivo runs) |
| `taskkill /T` removes the child tree | pass |
| Terminal emulator | xterm.js 6 renders Claude Code's TUI, slash menu and trust dialog |
| **Nobody answering terminal queries** | **fail**: ConPTY asks for the cursor position (`ESC[6n`) and the child waits. A terminal started without an attached screen stalls. The backend must answer when no screen is attached. |

## 6. Terminal workspace: open items in the shipped code

1. No automatic reply to terminal queries without a screen (section 5).
2. Replaying the buffer on reattach replays old queries, so xterm.js sends a second reply into the CLI's input.
3. Antigravity terminals write the MCP entry into agy's global config and do not restore it; a chat run can overwrite it mid-session. Fix by moving to a workspace `.agents/mcp_config.json`.
4. There is no project-root selection; every terminal starts in Kivo's `ai/workspace`.
5. The "Pasang dan masuk" button runs the vendor's install script without first showing it and asking (plan section 7.2).
6. The CLI runs as the same operating-system user as Kivo with its own permission settings. In-app approval covers Kivo MCP tools only; it cannot constrain what a shell command does on the machine. The plan's Developer Workspace boundary therefore needs to be stated to the user as a trust decision, not as a sandbox.
7. Unlike plan section 8.1, the terminal receives a Kivo MCP token that may request writes (still approval gated). Decide whether it should be read only.

## 7. Recommended strategy

| Provider | Business Assistant (chat) | Developer Workspace (chat) | Terminal |
|---|---|---|---|
| Claude | persistent `-p` stream-json, `--permission-prompt-tool`; interrupt by restarting and resuming unless the control message is documented | same | built |
| Codex | keep `exec --json` | app-server, behind a version check | built |
| Antigravity | persistent stream-json **with `--settings` deny rules** and workspace MCP config | `agy acp` | built |

Do not move the Business Assistant's Antigravity chat to ACP until the current deny rules (`command(*)`, `write_file(*)`, `execute_url(*)`) can be enforced there. A user's global allow rules could otherwise skip the permission request.

Order of work:

1. Fix the privately recorded security findings.
2. Terminal items 1 to 3.
3. Phase 1 characterization tests (138 `#[test]` functions exist; 14 are in `agent.rs`; add launch-argument and parser fixtures).
4. Antigravity workspace MCP config (small, removes a shared-state hazard).
5. Claude persistent transport.

## 8. Security

Security findings are recorded in a local file that is not committed, because this repository is public and they are not fixed yet. Ask the repository owner. Publish details after the fix is released.

## 9. Migration risks and code paths to preserve

- `run_headless` and `agent_tasks`: scheduled tasks stay headless and read only.
- `agent_approval` release on every run end, including failure and stop.
- `agent_policy::permit` before any launch, including any new transport.
- Owner and provider checks on an existing session.
- `agent_import` dedupe through `Session.source`.
- Summarize-and-continue (`compact_at`).
- Mobile builds: all process and PTY code stays behind the desktop `cfg`.
- Database export and device sync copy `kivo.db`: any new `agent_*` tables must be scrubbed like the private settings.

## 10. Not verified

- Codex: turns, approvals, resume, handoff, terminal.
- Antigravity: TUI resume of a session; ACP resume, load and fork; permission precedence under ACP.
- Claude: which slash commands work in persistent headless mode (the CLI reports 55 names).
- Behaviour on force-closing Kivo with a run in progress.
- Long-running process resource use and idle timeouts.

## 11. Side effects of the probes

A few short test conversations now exist in the Claude Code and Antigravity history of the machine used, Claude Code has trusted one temporary folder, and one temporary Antigravity project entry was created.

## 12. The chat-first revision (`d68c83d`)

The revision makes "start an agent once, then keep talking to it from Chat" the primary target (plan section 4.4). Findings against that contract:

| Contract item | Claude | Antigravity | Codex |
|---|---|---|---|
| Several messages over one process | verified | verified (stream-json and ACP) | protocol supports it; no turn run |
| Stop one turn, keep the runtime | only through the undocumented control message | ACP `session/cancel` verified; stream-json has none | `turn/interrupt` in schema |
| Approval answered inside the live session | `--permission-prompt-tool` verified | ACP verified; stream-json has none | in schema |
| Interactive question answered from Chat | **not verified** | **not verified** | in schema (`item/tool/requestUserInput`), not run |
| Follow-up while a turn is active | **not verified** | **not verified** | `turn/steer` in schema |
| Resume after an app restart | verified (new process, same ID) | verified (print mode) | not verified |

Consequences:

- For the Business Assistant, Antigravity on persistent stream-json keeps the deny rules but cannot stop a turn without ending the process. Stop must restart and resume with `--conversation`.
- The shipped terminal is already optional and closed by default, and closing its window leaves the process running. It starts its own conversation and is not attached to a chat session, so there is no handoff yet and no second writer either.
- The delivery order in the revision (chat transports first, terminal last) fits the audit: the terminal work that remains is small fixes, not a blocker.

