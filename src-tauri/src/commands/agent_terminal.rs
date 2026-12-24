//! The assistants' own CLIs, running for real inside Kivo.
//!
//! Each terminal is a pseudo console (ConPTY on Windows) with no window of its own: the CLI believes it runs in a
//! normal terminal, so every slash command, login screen and `--remote-control` works exactly as in a shell. Kivo is
//! only the screen and the keyboard. Owner only: this is the whole CLI, without the chat's read-only rules.

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct TermInfo {
    pub id: String,
    pub provider: String,
    /// `cli` (the assistant), `setup` (install and sign in) or `login`.
    pub mode: String,
    pub title: String,
    pub alive: bool,
    pub cwd: String,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use super::*;
    use base64::Engine;
    use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use tauri::{Emitter, Manager};

    /// What a reconnecting screen gets back: enough to redraw, not the whole history.
    const KEEP_BYTES: usize = 300_000;

    struct Term {
        info: TermInfo,
        writer: Box<dyn Write + Send>,
        master: Box<dyn MasterPty + Send>,
        child: Box<dyn Child + Send + Sync>,
        pid: u32,
        /// The latest output, and how many bytes there have been in all, so a redraw knows what it already holds.
        buffer: Arc<Mutex<(Vec<u8>, u64)>>,
        /// What this terminal was handed to reach the shop's data, taken back when it ends.
        grants: Grants,
    }

    #[derive(Default)]
    struct Grants {
        /// Its own write token.
        token: Option<String>,
        /// The config file that carries the token (Claude temp config or Antigravity `.agents/mcp_config.json`).
        file: Option<PathBuf>,
    }

    impl Grants {
        /// Safe to call more than once.
        fn revoke(&mut self, app: &AppHandle) {
            if let Some(token) = self.token.take() {
                super::super::agent_approval::release(app, &token);
            }
            if let Some(file) = self.file.take() {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    static TERMS: Mutex<Option<HashMap<String, Term>>> = Mutex::new(None);

    fn with_terms<R>(f: impl FnOnce(&mut HashMap<String, Term>) -> R) -> R {
        let mut guard = TERMS.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(HashMap::new))
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// Antigravity runs commands on its own unless told to ask. These rules last for that one session.
    pub(super) const AGY_ASKS_FIRST: &str = r#"{"permissions":{"ask":["command(*)","write_file(*)","execute_url(*)"]}}"#;

    /// What a new terminal starts on: the chat's model and effort, and a mode that asks before acting.
    /// The CLI's own settings would otherwise choose, including a mode that acts without asking.
    pub(super) fn start_flags(provider: &str, model: &str, effort: &str) -> Vec<String> {
        // These can end up on a `cmd /C` line (npm installs), so only the characters model names use.
        let safe = |v: &str| v.chars().all(|c| c.is_ascii_alphanumeric() || "-_.[]".contains(c)) && !v.starts_with('-');
        let model = if safe(model) { model } else { "" };
        let effort = if safe(effort) { effort } else { "" };
        let mut flags: Vec<String> = Vec::new();
        match provider {
            "claude" => {
                flags.extend(["--permission-mode", "default"].map(String::from));
                if !model.is_empty() {
                    flags.extend(["--model".into(), model.into()]);
                }
                if !effort.is_empty() {
                    flags.extend(["--effort".into(), effort.into()]);
                }
            }
            "codex" => {
                if !model.is_empty() {
                    flags.extend(["-m".into(), model.into()]);
                }
                if !effort.is_empty() {
                    flags.extend(["-c".into(), format!("model_reasoning_effort={effort}")]);
                }
            }
            "agy" => {
                flags.extend(["--settings", AGY_ASKS_FIRST].map(String::from));
                if !model.is_empty() {
                    // agy spells the effort as part of the model name.
                    let name = if effort.is_empty() { model.to_string() } else { format!("{model}-{effort}") };
                    flags.extend(["--model".into(), name]);
                }
            }
            _ => {}
        }
        flags
    }

    /// `.cmd` and `.bat` files (npm installs) cannot be started directly.
    fn builder_for(program: &Path) -> CommandBuilder {
        let is_script = program
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        if is_script {
            let mut cb = CommandBuilder::new("cmd.exe");
            cb.arg("/C");
            cb.arg(program);
            cb
        } else {
            CommandBuilder::new(program)
        }
    }

    /// Install and sign in, as the user would by hand. Fixed text, never built from user input.
    #[cfg(windows)]
    fn setup_script(provider: &str) -> Option<&'static str> {
        match provider {
            "claude" => Some(
                "irm https://claude.ai/install.ps1 | iex; $c = Join-Path $env:USERPROFILE '.local\\bin\\claude.exe'; \
                 if (Test-Path $c) { & $c auth login } else { Write-Host 'Pemasangan Claude Code belum selesai.' }",
            ),
            "codex" => Some(
                "if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { Write-Host 'Memasang Node.js dulu...'; \
                 winget install -e --id OpenJS.NodeJS.LTS --accept-source-agreements --accept-package-agreements; \
                 $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User') }; \
                 npm install -g @openai/codex; codex login",
            ),
            "agy" => Some(
                "irm https://antigravity.google/cli/install.ps1 | iex; $a = Join-Path $env:LOCALAPPDATA 'agy\\bin\\agy.exe'; \
                 if (Test-Path $a) { & $a login } else { Write-Host 'Pemasangan Antigravity belum selesai.' }",
            ),
            _ => None,
        }
    }

    fn login_args(provider: &str) -> &'static [&'static str] {
        match provider {
            "claude" => &["auth", "login"],
            _ => &["login"],
        }
    }

    fn resolve_cwd(app: &AppHandle, requested: Option<&str>) -> Result<PathBuf, String> {
        if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(raw);
            if p.is_dir() {
                return Ok(p);
            }
            return Err(format!("Folder tidak ditemukan: {}", raw));
        }
        if let Ok(home) = app.path().home_dir() {
            if home.is_dir() {
                return Ok(home);
            }
        }
        super::super::agent::ai_dir(app, "workspace")
    }

    async fn build(
        app: &AppHandle,
        id: &str,
        provider: &str,
        mode: &str,
        remote: bool,
        start: (&str, &str),
        cwd: Option<&str>,
        grants: &mut Grants,
    ) -> Result<(CommandBuilder, String, String), String> {
        let user_cwd = resolve_cwd(app, cwd)?;
        let mut launch_cwd = user_cwd.clone();
        let name = match provider {
            "claude" => "Claude Code",
            "codex" => "Codex",
            "agy" => "Antigravity",
            _ => return Err("Asisten tidak dikenal".into()),
        };
        let found = super::super::agent::find_binary(app, provider);

        let (mut cb, title) = match mode {
            "setup" => {
                #[cfg(windows)]
                {
                    let script = setup_script(provider).ok_or("Asisten tidak dikenal")?;
                    let mut cb = CommandBuilder::new("powershell.exe");
                    cb.args(["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-Command", script]);
                    (cb, format!("Pasang {}", name))
                }
                #[cfg(not(windows))]
                {
                    return Err("Pemasangan otomatis hanya tersedia di Windows".into());
                }
            }
            "login" => {
                let path = found.ok_or("Aplikasi CLI belum terpasang")?;
                let mut cb = builder_for(&path);
                cb.args(login_args(provider));
                (cb, format!("Masuk {}", name))
            }
            _ => {
                let path = found.ok_or("Aplikasi CLI belum terpasang")?;
                let mut cb = builder_for(&path);
                cb.args(start_flags(provider, start.0, start.1));
                // The Kivo tools, when the MCP server is on. Changes still wait for approval inside Kivo.
                if let Some(mcp) = super::super::mcp::agent_access(Some(&format!("terminal-{}", id))).await {
                    grants.token = Some(mcp.1.clone());
                    // The terminal is owner-only (see `term_open`).
                    super::super::agent_approval::allow_sale_delete(&mcp.1);
                    match provider {
                        "claude" => {
                            let file = super::super::agent::ai_dir(app, "tmp")?.join(format!("mcp-terminal-{}.json", id));
                            let body = serde_json::json!({ "mcpServers": { "kivo": {
                                "type": "http", "url": mcp.0,
                                "headers": { "Authorization": format!("Bearer {}", mcp.1) }
                            }}});
                            grants.file = Some(file.clone());
                            std::fs::write(&file, body.to_string()).map_err(|e| e.to_string())?;
                            cb.arg("--mcp-config");
                            cb.arg(file);
                            if remote {
                                cb.arg("--remote-control");
                            }
                        }
                        "codex" => {
                            cb.args(["-c", &format!("mcp_servers.kivo.url={}", mcp.0)]);
                            cb.args(["-c", "mcp_servers.kivo.bearer_token_env_var=KIVO_MCP_TOKEN"]);
                            cb.env("KIVO_MCP_TOKEN", &mcp.1);
                        }
                        _ => {
                            // Isolate agy's MCP config in a per-terminal workspace dir so Kivo never
                            // mutates the user's global `~/.gemini/config/mcp_config.json`, while
                            // registering the user's working folder (and home dir) via `--add-dir`.
                            let run_dir = super::super::agent::ai_dir(app, "runs")?.join(format!("terminal-{}", id));
                            let cfg = super::super::agent::write_agy_workspace_mcp(&run_dir, &mcp)?;
                            grants.file = Some(cfg);
                            launch_cwd = run_dir;
                            let perms = serde_json::json!({
                                "permissions": {
                                    "allow": [format!("mcp({}/*)", super::super::agent::AGY_MCP_SERVER)],
                                    "deny": ["mcp(kivo/*)"]
                                }
                            });
                            cb.args(["--settings", &perms.to_string()]);
                            cb.arg("--add-dir");
                            cb.arg(&user_cwd);
                            if let Ok(home) = app.path().home_dir() {
                                if home != user_cwd && home.is_dir() {
                                    cb.arg("--add-dir");
                                    cb.arg(&home);
                                }
                            }
                        }
                    }
                } else if remote && provider == "claude" {
                    cb.arg("--remote-control");
                }
                (cb, name.to_string())
            }
        };
        cb.cwd(&launch_cwd);
        cb.env("TERM", "xterm-256color");
        Ok((cb, title, user_cwd.to_string_lossy().into_owned()))
    }

    pub async fn open(
        app: AppHandle,
        provider: String,
        mode: String,
        remote: bool,
        start: (String, String),
        cwd: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<TermInfo, String> {
        let mut grants = Grants::default();
        let opened = spawn(&app, provider, mode, remote, start, cwd, cols, rows, &mut grants).await;
        if opened.is_err() {
            grants.revoke(&app);
        }
        opened
    }

    async fn spawn(
        app: &AppHandle,
        provider: String,
        mode: String,
        remote: bool,
        start: (String, String),
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        grants: &mut Grants,
    ) -> Result<TermInfo, String> {
        let app = app.clone();
        let id = uuid::Uuid::new_v4().simple().to_string();
        let (cb, title, shown_cwd) = build(&app, &id, &provider, &mode, remote, (&start.0, &start.1), cwd.as_deref(), grants).await?;
        let pair = native_pty_system()
            .openpty(PtySize { rows: rows.max(5), cols: cols.max(20), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| format!("Gagal membuat terminal: {}", e))?;
        let child = pair.slave.spawn_command(cb).map_err(|e| format!("Gagal menjalankan CLI: {}", e))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let pid = child.process_id().unwrap_or(0);
        let buffer = Arc::new(Mutex::new((Vec::new(), 0u64)));
        let info = TermInfo { id: id.clone(), provider, mode, title, alive: true, cwd: shown_cwd };

        with_terms(|t| {
            t.insert(
                id.clone(),
                Term {
                    info: info.clone(),
                    writer,
                    master: pair.master,
                    child,
                    pid,
                    buffer: buffer.clone(),
                    grants: std::mem::take(grants),
                },
            )
        });

        let emitter = app.clone();
        let tid = id.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut end = 0;
                        if let Ok(mut guard) = buffer.lock() {
                            let (buf, total) = &mut *guard;
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.len() > KEEP_BYTES {
                                let cut = buf.len() - KEEP_BYTES;
                                buf.drain(..cut);
                            }
                            *total += n as u64;
                            end = *total;
                        }
                        let _ = emitter.emit("kivo:term", serde_json::json!({ "id": tid, "data": b64(&chunk[..n]), "end": end }));
                    }
                }
            }
            let grants = with_terms(|t| {
                t.get_mut(&tid).map(|term| {
                    term.info.alive = false;
                    std::mem::take(&mut term.grants)
                })
            });
            if let Some(mut grants) = grants {
                grants.revoke(&emitter);
            }
            let _ = emitter.emit("kivo:term-exit", serde_json::json!({ "id": tid }));
        });
        Ok(info)
    }

    pub fn write(id: &str, data: &str) -> Result<(), String> {
        with_terms(|t| {
            let term = t.get_mut(id).ok_or("Terminal tidak ditemukan")?;
            term.writer.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
            term.writer.flush().map_err(|e| e.to_string())
        })
    }

    pub fn resize(id: &str, cols: u16, rows: u16) -> Result<(), String> {
        with_terms(|t| {
            let term = t.get(id).ok_or("Terminal tidak ditemukan")?;
            term.master
                .resize(PtySize { rows: rows.max(5), cols: cols.max(20), pixel_width: 0, pixel_height: 0 })
                .map_err(|e| e.to_string())
        })
    }

    pub fn attach(id: &str) -> Result<serde_json::Value, String> {
        with_terms(|t| {
            let term = t.get(id).ok_or("Terminal tidak ditemukan")?;
            let (buf, end) = term.buffer.lock().map(|b| b.clone()).unwrap_or_default();
            Ok(serde_json::json!({ "data": b64(&buf), "end": end }))
        })
    }

    pub fn list() -> Vec<TermInfo> {
        with_terms(|t| {
            let mut all: Vec<TermInfo> = t.values().map(|x| x.info.clone()).collect();
            all.sort_by(|a, b| a.id.cmp(&b.id));
            all
        })
    }

    pub fn close(app: &AppHandle, id: &str) {
        let term = with_terms(|t| t.remove(id));
        if let Some(mut term) = term {
            let _ = term.child.kill();
            super::super::agent::kill_tree(term.pid);
            term.grants.revoke(app);
        }
    }

    pub fn close_all() {
        let all: Vec<Term> = with_terms(|t| t.drain().map(|(_, v)| v).collect());
        for mut term in all {
            let _ = term.child.kill();
            super::super::agent::kill_tree(term.pid);
            // The tokens die with this process; the file that names one must not stay behind.
            if let Some(file) = term.grants.file.take() {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Token files left behind by a crash or a power cut. Their tokens no longer work; remove them anyway.
pub fn remove_stale_token_files(dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("mcp-") && name.ends_with(".json")
        })
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// App is closing: no CLI may outlive Kivo.
pub fn close_all() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::close_all();
}

#[tauri::command]
pub async fn term_open(
    app: AppHandle,
    token: String,
    provider: String,
    mode: String,
    remote: Option<bool>,
    model: Option<String>,
    effort: Option<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    state: State<'_, AppState>,
) -> Result<TermInfo, String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let mode = if ["setup", "login"].contains(&mode.as_str()) { mode } else { "cli".to_string() };
        let start = (model.unwrap_or_default(), effort.unwrap_or_default());
        desktop::open(app, provider, mode, remote.unwrap_or(false), start, cwd, cols, rows).await
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, provider, mode, remote, model, effort, cwd, cols, rows);
        Err("Terminal hanya tersedia di aplikasi desktop".into())
    }
}

#[tauri::command]
pub async fn term_write(token: String, id: String, data: String, state: State<'_, AppState>) -> Result<(), String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return desktop::write(&id, &data);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (id, data);
        Err("Terminal hanya tersedia di aplikasi desktop".into())
    }
}

#[tauri::command]
pub async fn term_resize(token: String, id: String, cols: u16, rows: u16, state: State<'_, AppState>) -> Result<(), String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return desktop::resize(&id, cols, rows);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (id, cols, rows);
        Ok(())
    }
}

/// Everything the terminal printed so far (base64), to redraw it after the window was closed and opened again.
#[tauri::command]
pub async fn term_attach(token: String, id: String, state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return desktop::attach(&id);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = id;
        Ok(serde_json::Value::Null)
    }
}

#[tauri::command]
pub async fn term_list(token: String, state: State<'_, AppState>) -> Result<Vec<TermInfo>, String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return Ok(desktop::list());
    #[cfg(any(target_os = "android", target_os = "ios"))]
    Ok(Vec::new())
}

#[tauri::command]
pub async fn term_close(app: AppHandle, token: String, id: String, state: State<'_, AppState>) -> Result<(), String> {
    super::agent_import::owner_only(token, &state).await?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::close(&app, &id);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (app, id);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_token_files_are_swept() {
        let dir = std::env::temp_dir().join(format!("kivo-sweep-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["mcp-terminal-1.json", "mcp-chat.json", "notes.json", "mcp-readme.txt"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        assert_eq!(super::remove_stale_token_files(&dir), 2);
        assert!(dir.join("notes.json").exists() && dir.join("mcp-readme.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod flag_tests {
    use super::desktop::{start_flags, AGY_ASKS_FIRST};

    #[test]
    fn a_terminal_starts_on_the_chats_model_and_asks_first() {
        assert_eq!(start_flags("claude", "haiku", "medium"), ["--permission-mode", "default", "--model", "haiku", "--effort", "medium"]);
        assert_eq!(start_flags("agy", "gemini-4-hydrogen", "medium"), ["--settings", AGY_ASKS_FIRST, "--model", "gemini-4-hydrogen-medium"]);
        assert_eq!(start_flags("codex", "", ""), Vec::<String>::new());
        // Nothing that cmd.exe or the CLI would read as more than a name.
        assert_eq!(start_flags("claude", "haiku & calc", "--dangerously-skip-permissions"), ["--permission-mode", "default"]);
    }
}
