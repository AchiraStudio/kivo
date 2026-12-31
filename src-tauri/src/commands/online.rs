//! "Akses Online": reach the main PC from anywhere through a Cloudflare tunnel, and copy its whole
//! database to another PC.
//!
//! The tunnel never points at the Wi-Fi server (which trusts everyone on the network). It points at
//! a second listener on 127.0.0.1 that rejects every request without the secret key from the link.

use axum::{
    extract::{Request, State as AxumState},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use crate::commands::lan_auth::{self, Caller, Grant};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, BufReader};

pub const KEY_HEADER: &str = "x-kivo-key";
pub const GATEWAY_PORT: u16 = 3701;
/// A copied database waits under this name until the next start (see db/connection.rs).
pub const INCOMING_DB: &str = "kivo.incoming.db";
const COOKIE: &str = "kivo_key";
const EXPORTED_AT_HEADER: &str = "x-kivo-exported-at";
const VERSION_HEADER: &str = "x-kivo-version";
const CLOUDFLARED_URL: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";

/// global_settings rows that describe one particular PC. A database copy never carries them over,
/// so the receiving PC keeps its own connection, keys and AI locks.
const DEVICE_SETTINGS: &str = "substr(key, 1, 4) = 'lan_' OR substr(key, 1, 7) = 'online_' OR substr(key, 1, 5) = 'smtp_' \
    OR key IN ('mcp_api_token', 'ai_policy', 'active_host_token', 'openai_api_key')";

/// Settings another device may neither read nor change.
pub fn is_private_setting(key: &str) -> bool {
    key.starts_with("online_")
        || key.starts_with("smtp_")
        || matches!(key, "mcp_api_token" | "openai_api_key" | "active_host_token" | "lan_paired_parent_key" | "lan_access_key" | "ai_policy")
}

pub async fn setting(pool: &SqlitePool, key: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT value FROM global_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

async fn save_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), String> {
    sqlx::query("INSERT INTO global_settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn new_key() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

pub(crate) async fn access_key(pool: &SqlitePool) -> Result<String, String> {
    let key = setting(pool, "online_access_key").await;
    if !key.is_empty() {
        return Ok(key);
    }
    let key = new_key();
    save_setting(pool, "online_access_key", &key).await?;
    Ok(key)
}

// ---------------------------------------------------------------------------
// Gatekeeper
// ---------------------------------------------------------------------------

/// Compares without stopping at the first different character.
pub fn same_key(given: Option<&str>, key: &str) -> bool {
    match given {
        Some(g) if !key.is_empty() && g.len() == key.len() => {
            g.bytes().zip(key.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
        }
        _ => false,
    }
}

fn header_key(headers: &HeaderMap) -> Option<&str> {
    headers.get(KEY_HEADER).and_then(|v| v.to_str().ok())
}

fn cookie_key(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| part.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn query_key(query: Option<&str>) -> Option<&str> {
    query?.split('&').find_map(|part| part.strip_prefix("key="))
}

/// Guards everything the tunnel can reach.
pub async fn require_key(AxumState(pool): AxumState<SqlitePool>, req: Request, next: Next) -> Response {
    let grant = match lan_auth::grant_for(&pool, header_key(req.headers())).await {
        Some(grant) => Some(grant),
        None => lan_auth::grant_for(&pool, cookie_key(req.headers())).await,
    };
    if let Some(grant) = grant {
        if lan_auth::needs_replica(req.uri().path()) && grant != Grant::Replica {
            return (StatusCode::FORBIDDEN, "Hanya untuk PC kasir.").into_response();
        }
        // Every tunnel request arrives from this PC; the visitor's own address is in this header.
        let ip = req.headers().get("cf-connecting-ip").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let mut req = req;
        req.extensions_mut().insert(Caller { ip });
        return next.run(req).await;
    }
    // Opening the link in a browser: remember the key in a cookie and drop it from the address bar.
    let in_link = query_key(req.uri().query()).map(str::to_string);
    if req.method() == Method::GET && !req.uri().path().starts_with("/api/") && lan_auth::grant_for(&pool, in_link.as_deref()).await.is_some() {
        let key = in_link.unwrap_or_default();
        let cookie = format!("{COOKIE}={key}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=31536000");
        return (StatusCode::SEE_OTHER, [(header::LOCATION, "/".to_string()), (header::SET_COOKIE, cookie)]).into_response();
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<meta name=viewport content='width=device-width'><p style='font-family:sans-serif;padding:2rem'>Link Kivo ini tidak lengkap atau sudah diganti. Minta link terbaru dari PC utama.</p>",
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Tunnel
// ---------------------------------------------------------------------------

struct Tunnel {
    /// "off" | "downloading" | "starting" | "on"
    phase: &'static str,
    url: String,
    error: String,
    pid: u32,
    /// Goes up on every start and stop, so an old process can't overwrite the newer state.
    run: u64,
}

static TUNNEL: Mutex<Tunnel> = Mutex::new(Tunnel { phase: "off", url: String::new(), error: String::new(), pid: 0, run: 0 });

fn update(app: &AppHandle, run: u64, change: impl FnOnce(&mut Tunnel)) -> bool {
    let current = match TUNNEL.lock() {
        Ok(mut t) if t.run == run => {
            change(&mut t);
            true
        }
        _ => false,
    };
    if current {
        let _ = app.emit("kivo:online", ());
    }
    current
}

pub fn stop() {
    let pid = match TUNNEL.lock() {
        Ok(mut t) => {
            t.run += 1;
            t.phase = "off";
            t.url.clear();
            t.error.clear();
            std::mem::take(&mut t.pid)
        }
        Err(_) => 0,
    };
    crate::commands::agent::kill_tree(pid);
}

/// Starts the tunnel in the background. Does nothing if it is already running.
pub fn start(app: AppHandle) {
    let run = match TUNNEL.lock() {
        Ok(mut t) if t.phase == "off" => {
            t.run += 1;
            t.phase = "starting";
            t.error.clear();
            t.run
        }
        _ => return,
    };
    let _ = app.emit("kivo:online", ());
    tauri::async_runtime::spawn(async move {
        if let Err(error) = run_tunnel(&app, run).await {
            update(&app, run, |t| {
                t.phase = "off";
                t.url.clear();
                t.pid = 0;
                t.error = error;
            });
        }
    });
}

fn quick_tunnel_url(line: &str) -> Option<String> {
    line.split(|c: char| c.is_whitespace() || c == '|')
        .find(|w| w.starts_with("https://") && w.ends_with(".trycloudflare.com") && *w != "https://api.trycloudflare.com")
        .map(String::from)
}

async fn run_tunnel(app: &AppHandle, run: u64) -> Result<(), String> {
    let pool = app.state::<crate::AppState>().db_pool.clone();
    access_key(&pool).await?;
    crate::commands::lan::start_gateway(pool.clone(), app.clone()).await?;
    let binary = cloudflared(app, run).await?;
    let token = setting(&pool, "online_tunnel_token").await;
    let fixed_url = setting(&pool, "online_fixed_url").await;

    let mut cmd = tokio::process::Command::new(binary);
    cmd.args(["tunnel", "--no-autoupdate"]);
    if token.is_empty() {
        cmd.args(["--url", &format!("http://127.0.0.1:{GATEWAY_PORT}")]);
    } else {
        // A named tunnel from the user's Cloudflare account: the address never changes.
        cmd.arg("run").env("TUNNEL_TOKEN", &token);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // no console window

    let mut child = cmd.spawn().map_err(|e| format!("Gagal menjalankan cloudflared: {e}"))?;
    let pid = child.id().unwrap_or(0);
    if !update(app, run, |t| {
        t.phase = "starting";
        t.pid = pid;
    }) {
        return Ok(()); // stopped while we were preparing; dropping the child kills it
    }

    let stderr = child.stderr.take().ok_or("cloudflared tidak memberi keluaran")?;
    let mut lines = BufReader::new(stderr).lines();
    let mut last_error = String::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(url) = quick_tunnel_url(&line) {
            update(app, run, |t| t.url = url);
        }
        if line.contains("Registered tunnel connection") {
            update(app, run, |t| {
                t.phase = "on";
                if !token.is_empty() {
                    t.url = fixed_url.trim_end_matches('/').to_string();
                }
            });
        }
        if line.contains(" ERR ") {
            last_error = line;
        }
    }
    let _ = child.wait().await;
    Err(format!("Tunnel berhenti. Periksa koneksi internet lalu coba lagi. {last_error}"))
}

async fn cloudflared(app: &AppHandle, run: u64) -> Result<PathBuf, String> {
    if let Some(found) = crate::commands::agent::find_binary(app, "cloudflared") {
        return Ok(found);
    }
    let dir = crate::db::connection::data_dir(app).map_err(|e| e.to_string())?.join("bin");
    let target = dir.join("cloudflared.exe");
    if target.is_file() {
        return Ok(target);
    }
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("Pasang cloudflared dulu di komputer ini.".into());
    }

    update(app, run, |t| t.phase = "downloading");
    let fail = |e: reqwest::Error| format!("Gagal mengunduh cloudflared: {e}");
    let bytes = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(fail)?
        .get(CLOUDFLARED_URL)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(fail)?
        .bytes()
        .await
        .map_err(fail)?;
    if !bytes.starts_with(b"MZ") {
        return Err("File cloudflared yang diunduh rusak. Coba lagi.".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let part = dir.join("cloudflared.part");
    std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

// ---------------------------------------------------------------------------
// Copying the database
// ---------------------------------------------------------------------------

async fn open_file(path: &Path) -> Result<SqlitePool, String> {
    let options = SqliteConnectOptions::new().filename(path).journal_mode(SqliteJournalMode::Delete);
    SqlitePoolOptions::new().max_connections(1).connect_with(options).await.map_err(|e| e.to_string())
}

/// Writes a complete copy of the database to `path`: every table, minus sign-in sessions and this
/// PC's own secrets.
async fn write_export(pool: &SqlitePool, path: &Path) -> Result<(), String> {
    sqlx::query("VACUUM INTO ?")
        .bind(path.to_string_lossy().to_string())
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    let copy = open_file(path).await?;
    let forget_settings = format!("DELETE FROM global_settings WHERE {DEVICE_SETTINGS}");
    // The final VACUUM wipes the deleted secrets from the file's free pages.
    for sql in ["DELETE FROM local_sessions", "DELETE FROM sync_queue", forget_settings.as_str(), "VACUUM"] {
        if let Err(e) = sqlx::query(sql).execute(&copy).await {
            copy.close().await;
            return Err(e.to_string());
        }
    }
    copy.close().await;
    Ok(())
}

/// `GET /api/lan/export_database`. Both servers let only a cashier PC's key get here.
pub async fn export_database(pool: &SqlitePool, app: &AppHandle) -> Response {
    let dir = match crate::db::connection::data_dir(app) {
        Ok(d) => d,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let path = dir.join(format!("export-{}.db", uuid::Uuid::new_v4().simple()));
    let exported_at = chrono::Utc::now().to_rfc3339();
    let result = match write_export(pool, &path).await {
        Ok(()) => std::fs::read(&path).map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&path);
    match result {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE.as_str(), "application/octet-stream".to_string()),
                (EXPORTED_AT_HEADER, exported_at),
                (VERSION_HEADER, env!("CARGO_PKG_VERSION").to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Debug, Serialize)]
pub struct CopyResult {
    pub items: i64,
    pub sales: i64,
}

/// Checks a downloaded database and gives it this PC's own settings.
async fn prepare_incoming(local: &SqlitePool, path: &Path, exported_at: &str) -> Result<CopyResult, String> {
    let incoming = open_file(path).await?;
    let result = async {
        let err = |e: sqlx::Error| format!("Database yang diterima tidak bisa dipakai: {e}");
        let check: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&incoming).await.map_err(err)?;
        if check != "ok" {
            return Err("Database yang diterima rusak. Coba salin lagi.".to_string());
        }
        let mine: Vec<(String, String)> =
            sqlx::query_as(&format!("SELECT key, COALESCE(value, '') FROM global_settings WHERE {DEVICE_SETTINGS}"))
                .fetch_all(local)
                .await
                .map_err(err)?;
        sqlx::query(&format!("DELETE FROM global_settings WHERE {DEVICE_SETTINGS}"))
            .execute(&incoming)
            .await
            .map_err(err)?;
        for (key, value) in &mine {
            save_setting(&incoming, key, value).await?;
        }
        if !exported_at.is_empty() {
            save_setting(&incoming, "lan_last_pull_at", exported_at).await?;
        }
        let items = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE deleted_at IS NULL").fetch_one(&incoming).await.map_err(err)?;
        let sales = sqlx::query_scalar("SELECT COUNT(*) FROM sales WHERE deleted_at IS NULL").fetch_one(&incoming).await.map_err(err)?;
        Ok(CopyResult { items, sales })
    }
    .await;
    incoming.close().await;
    result
}

fn version_parts(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

async fn require_manager(token: String, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    let user = crate::commands::auth::get_current_user(token, state).await?;
    match user.role.as_str() {
        "owner" | "admin" | "sysadmin" => Ok(()),
        _ => Err("Hanya pemilik atau admin yang bisa mengatur akses online.".into()),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineStatus {
    phase: String,
    /// Link to share while the tunnel is on, empty otherwise.
    link: String,
    /// Same key, for a PC on the same Wi-Fi.
    wifi_link: String,
    /// For phones and browsers: opens the app but cannot copy or sync the database.
    phone_link: String,
    error: String,
    fixed_url: String,
    has_tunnel_token: bool,
    auto_start: bool,
}

#[tauri::command]
pub async fn online_status(token: String, state: tauri::State<'_, crate::AppState>) -> Result<OnlineStatus, String> {
    require_manager(token, state.clone()).await?;
    let pool = &state.db_pool;
    let key = access_key(pool).await?;
    let phone_key = lan_auth::client_key(pool).await?;
    let (phase, url, error) = {
        let t = TUNNEL.lock().map_err(|e| e.to_string())?;
        (t.phase, t.url.clone(), t.error.clone())
    };
    Ok(OnlineStatus {
        link: if phase == "on" && !url.is_empty() { format!("{url}/?key={key}") } else { String::new() },
        wifi_link: format!("http://{}:3699/?key={key}", crate::commands::lan::get_local_ip()),
        phone_link: if phase == "on" && !url.is_empty() { format!("{url}/?key={phone_key}") } else { String::new() },
        phase: phase.to_string(),
        error,
        fixed_url: setting(pool, "online_fixed_url").await,
        has_tunnel_token: !setting(pool, "online_tunnel_token").await.is_empty(),
        auto_start: setting(pool, "online_autostart").await == "true",
    })
}

#[tauri::command]
pub async fn online_start(token: String, app: AppHandle, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    require_manager(token, state).await?;
    start(app);
    Ok(())
}

#[tauri::command]
pub async fn online_stop(token: String, app: AppHandle, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    require_manager(token, state).await?;
    stop();
    let _ = app.emit("kivo:online", ());
    Ok(())
}

/// Replaces the key, which cuts off everyone who has the old link.
#[tauri::command]
pub async fn online_new_key(token: String, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    require_manager(token, state.clone()).await?;
    save_setting(&state.db_pool, "online_access_key", &new_key()).await
}

/// `tunnel_token`: None keeps the saved one, an empty string removes it.
#[tauri::command]
pub async fn online_save_settings(
    token: String,
    auto_start: bool,
    fixed_url: String,
    tunnel_token: Option<String>,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    require_manager(token, state.clone()).await?;
    let pool = &state.db_pool;
    let fixed_url = fixed_url.trim();
    if !fixed_url.is_empty() && !fixed_url.starts_with("https://") {
        return Err("Alamat tetap harus diawali https://".into());
    }
    save_setting(pool, "online_autostart", if auto_start { "true" } else { "false" }).await?;
    save_setting(pool, "online_fixed_url", fixed_url).await?;
    if let Some(t) = tunnel_token {
        save_setting(pool, "online_tunnel_token", t.trim()).await?;
    }
    Ok(())
}

/// Splits a shared link into (address, port, key).
fn parse_link(link: &str) -> Result<(String, u16, String), String> {
    let bad = || "Link tidak lengkap. Salin seluruh link dari PC utama, termasuk bagian ?key=".to_string();
    let url = reqwest::Url::parse(link.trim()).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad());
    }
    let key = url
        .query_pairs()
        .find(|(k, _)| k == "key")
        .map(|(_, v)| v.to_string())
        .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()))
        .ok_or_else(bad)?;
    let port = url.port_or_known_default().ok_or_else(bad)?;
    Ok((url.origin().ascii_serialization(), port, key))
}

/// Makes this PC a branch of the PC behind `link`.
#[tauri::command]
pub async fn online_connect(
    token: String,
    link: String,
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::commands::lan::LanConnectionTestResult, String> {
    require_manager(token, state.clone()).await?;
    let (address, port, key) = parse_link(&link)?;
    let probe = crate::commands::lan::probe_parent(&address, port, &key).await?;
    if !probe.success {
        return Err(probe.error.unwrap_or_else(|| "PC utama tidak merespons.".into()));
    }
    let pool = state.db_pool.clone();
    save_setting(&pool, "lan_paired_parent_key", &key).await?;
    save_setting(&pool, "lan_role", "child").await?;
    save_setting(&pool, "lan_auto_connect", "true").await?;
    crate::commands::lan::connect_lan_parent(address, Some(port), None, app, state).await
}

/// Downloads the main PC's whole database. It takes effect on the next start; the current database
/// is kept as a backup file.
#[tauri::command]
pub async fn online_copy_database(
    token: String,
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<CopyResult, String> {
    require_manager(token, state.clone()).await?;
    copy_from_main(&app, &state.db_pool).await
}

async fn copy_from_main(app: &AppHandle, pool: &SqlitePool) -> Result<CopyResult, String> {
    let address = setting(pool, "lan_paired_parent_ip").await;
    let key = setting(pool, "lan_paired_parent_key").await;
    if address.is_empty() || key.is_empty() {
        return Err("Hubungkan dulu PC ini dengan link dari PC utama.".into());
    }
    let port = setting(pool, "lan_paired_parent_port").await.parse().unwrap_or(3699);
    let url = format!("{}/api/lan/export_database", crate::commands::lan::parent_url(&address, port));

    let fail = |e: reqwest::Error| format!("Gagal mengunduh database: {e}");
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(fail)?
        .get(url)
        .header(KEY_HEADER, key)
        .send()
        .await
        .map_err(fail)?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err("Kunci ditolak. Minta link terbaru dari PC utama.".into()),
        code => return Err(format!("PC utama menolak (HTTP {code}). Pastikan Kivo di sana sudah versi terbaru.")),
    }
    let text = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let (exported_at, version) = (text(EXPORTED_AT_HEADER), text(VERSION_HEADER));
    if version_parts(&version) > version_parts(env!("CARGO_PKG_VERSION")) {
        return Err(format!("PC utama memakai Kivo {version}. Perbarui Kivo di PC ini dulu."));
    }
    let bytes = response.bytes().await.map_err(fail)?;
    if !bytes.starts_with(b"SQLite format 3\0") {
        return Err("Yang diterima bukan database Kivo.".into());
    }

    let dir = crate::db::connection::data_dir(app).map_err(|e| e.to_string())?;
    let part = dir.join("kivo.incoming.part");
    std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
    match prepare_incoming(pool, &part, &exported_at).await {
        Ok(result) => {
            let target = dir.join(INCOMING_DB);
            let _ = std::fs::remove_file(&target);
            std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
            Ok(result)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

/// The setup screen of a new PC: connect to a main PC on this Wi-Fi with the code on its screen and
/// the owner's sign-in, then copy its database. No local account exists yet, so none is asked for:
/// the main PC is the one that decides. Takes effect on the next start.
#[tauri::command]
pub async fn setup_join_lan(
    address: String,
    code: String,
    username: String,
    password: String,
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<CopyResult, String> {
    let (address, port) = parse_lan_address(&address)?;
    let key = request_cashier_key(&address, &code, &username, &password).await?;
    let pool = state.db_pool.clone();
    save_setting(&pool, "lan_paired_parent_key", &key).await?;
    save_setting(&pool, "lan_role", "child").await?;
    save_setting(&pool, "lan_auto_connect", "true").await?;
    crate::commands::lan::connect_lan_parent(address, Some(port), None, app.clone(), state).await?;
    copy_from_main(&app, &pool).await
}

/// "192.168.1.8", "192.168.1.8:3699" or "http://192.168.1.8:3699" as (address, port).
fn parse_lan_address(raw: &str) -> Result<(String, u16), String> {
    let bad = || "Alamat tidak valid. Contoh: 192.168.1.8".to_string();
    let raw = raw.trim();
    let url = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    let url = reqwest::Url::parse(&url).map_err(|_| bad())?;
    let host = url.host_str().filter(|_| url.scheme() == "http").ok_or_else(bad)?;
    let port = url.port().unwrap_or(3699);
    Ok((format!("http://{host}:{port}"), port))
}

async fn request_cashier_key(address: &str, code: &str, username: &str, password: &str) -> Result<String, String> {
    let fail = |_: reqwest::Error| "PC utama tidak merespons. Pastikan Kivo di sana menyala dan satu Wi-Fi.".to_string();
    let response = reqwest::Client::builder()
        // The main PC may check the account online first.
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(fail)?
        .post(format!("{address}/api/lan/pair_cashier"))
        .json(&lan_auth::PairCashierRequest { code: code.into(), username: username.into(), password: password.into() })
        .send()
        .await
        .map_err(fail)?;
    match response.status().as_u16() {
        200 => response.json::<serde_json::Value>().await.map_err(fail)?["key"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "Jawaban PC utama tidak dikenali.".into()),
        403 => Err(response.text().await.map_err(fail)?),
        _ => Err("Perbarui Kivo di PC utama ke versi terbaru, lalu coba lagi.".into()),
    }
}

#[tauri::command]
pub async fn restart_app(app: AppHandle) {
    stop();
    crate::commands::agent::stop_all();
    let pool = app.state::<crate::AppState>().db_pool.clone();
    let _ = tokio::time::timeout(Duration::from_secs(5), pool.close()).await;
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_address_cloudflared_prints() {
        let line = "2026-12-12T00:00:00Z INF |  https://quiet-river-sun-moon.trycloudflare.com                 |";
        assert_eq!(quick_tunnel_url(line).as_deref(), Some("https://quiet-river-sun-moon.trycloudflare.com"));
        assert_eq!(quick_tunnel_url("ERR failed to request https://api.trycloudflare.com/tunnel"), None);
        assert_eq!(quick_tunnel_url("INF Requesting new quick Tunnel on trycloudflare.com..."), None);
    }

    #[test]
    fn shared_links_need_a_key() {
        assert_eq!(
            parse_link(" https://abc.trycloudflare.com/?key=k123 ").unwrap(),
            ("https://abc.trycloudflare.com".into(), 443, "k123".into())
        );
        assert_eq!(
            parse_link("http://192.168.1.8:3699/?key=k1").unwrap(),
            ("http://192.168.1.8:3699".into(), 3699, "k1".into())
        );
        assert!(parse_link("https://abc.trycloudflare.com/").is_err());
        assert!(parse_link("192.168.1.8").is_err());
    }

    #[test]
    fn typed_wifi_addresses_are_understood() {
        let expected = ("http://192.168.1.8:3699".to_string(), 3699);
        for typed in ["192.168.1.8", " 192.168.1.8:3699 ", "http://192.168.1.8:3699/"] {
            assert_eq!(parse_lan_address(typed).unwrap(), expected, "{typed}");
        }
        assert_eq!(parse_lan_address("10.0.0.2:4000").unwrap().1, 4000);
        assert!(parse_lan_address("").is_err());
        assert!(parse_lan_address("https://abc.trycloudflare.com").is_err());
    }

    #[test]
    fn only_the_exact_key_passes() {
        assert!(same_key(Some("abc"), "abc"));
        assert!(!same_key(Some("abd"), "abc"));
        assert!(!same_key(Some("ab"), "abc"));
        assert!(!same_key(None, "abc"));
        assert!(!same_key(Some(""), ""));
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, "a=1; kivo_key=abc; b=2".parse().unwrap());
        assert_eq!(cookie_key(&headers), Some("abc"));
        assert_eq!(query_key(Some("x=1&key=abc")), Some("abc"));
    }

    /// The online gateway, which the tunnel points at. A phone's key must not copy the database there either.
    #[tokio::test]
    async fn the_gateway_needs_a_key_and_keeps_phones_out_of_the_database() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE global_settings (key TEXT PRIMARY KEY, value TEXT)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO global_settings VALUES ('online_access_key','replica'), ('lan_access_key','phone')")
            .execute(&pool)
            .await
            .unwrap();
        let router = axum::Router::new()
            .fallback(|| async { "ok" })
            .layer(axum::middleware::from_fn_with_state(pool, require_key));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.ok() });
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let status = |path: &'static str, name: &'static str, value: &'static str| {
            let request = client.get(format!("{base}{path}")).header(name, value);
            async move { request.send().await.unwrap().status().as_u16() }
        };
        for path in ["/", "/api/lan/rpc", "/api/lan/export_database"] {
            assert_eq!(status(path, KEY_HEADER, "").await, 401, "{path}");
            assert_eq!(status(path, KEY_HEADER, "wrong").await, 401, "{path}");
        }
        for (name, value) in [(KEY_HEADER, "phone"), ("cookie", "kivo_key=phone")] {
            assert_eq!(status("/api/lan/rpc", name, value).await, 200);
            assert_eq!(status("/api/lan/export_database", name, value).await, 403);
            assert_eq!(status("/api/lan/queue/push", name, value).await, 403);
        }
        assert_eq!(status("/api/lan/export_database", KEY_HEADER, "replica").await, 200);
        assert_eq!(status("/?key=phone", "accept", "*/*").await, 303, "opening the link remembers the key");
        assert_eq!(status("/?key=nope", "accept", "*/*").await, 401);
    }

    #[tokio::test]
    async fn a_copy_has_every_table_but_not_this_pcs_secrets() {
        let dir = std::env::temp_dir().join(format!("kivo-copy-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let schema = [
            "CREATE TABLE global_settings (key TEXT PRIMARY KEY, value TEXT)",
            "CREATE TABLE local_sessions (token TEXT)",
            "CREATE TABLE sync_queue (id TEXT)",
            "CREATE TABLE items (id TEXT, deleted_at TEXT)",
            "CREATE TABLE sales (id TEXT, deleted_at TEXT)",
            "CREATE TABLE item_price_tiers (id TEXT)",
        ];
        let main = open_file_create(&dir.join("main.db")).await;
        let branch = open_file_create(&dir.join("branch.db")).await;
        for sql in schema {
            sqlx::query(sql).execute(&main).await.unwrap();
            sqlx::query(sql).execute(&branch).await.unwrap();
        }
        for sql in [
            "INSERT INTO global_settings VALUES ('company_name', 'Toko Utama'), ('online_access_key', 'secret-main'), ('mcp_api_token', 'secret-mcp'), ('lan_role', 'parent')",
            "INSERT INTO local_sessions VALUES ('session-main')",
            "INSERT INTO items VALUES ('a', NULL), ('b', NULL)",
            "INSERT INTO item_price_tiers VALUES ('t1')",
        ] {
            sqlx::query(sql).execute(&main).await.unwrap();
        }
        sqlx::query("INSERT INTO global_settings VALUES ('lan_role', 'child'), ('lan_paired_parent_key', 'k')")
            .execute(&branch)
            .await
            .unwrap();

        let copy = dir.join("copy.db");
        write_export(&main, &copy).await.unwrap();
        let raw = std::fs::read(&copy).unwrap();
        for secret in ["secret-main", "secret-mcp", "session-main"] {
            assert!(!raw.windows(secret.len()).any(|w| w == secret.as_bytes()), "{secret} leaked");
        }

        let result = prepare_incoming(&branch, &copy, "2026-12-12T00:00:00Z").await.unwrap();
        assert_eq!(result.items, 2);
        let received = open_file(&copy).await.unwrap();
        assert_eq!(setting(&received, "company_name").await, "Toko Utama");
        assert_eq!(setting(&received, "lan_role").await, "child");
        assert_eq!(setting(&received, "lan_paired_parent_key").await, "k");
        assert_eq!(setting(&received, "online_access_key").await, "");
        let tiers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item_price_tiers").fetch_one(&received).await.unwrap();
        assert_eq!(tiers, 1);

        received.close().await;
        main.close().await;
        branch.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn open_file_create(path: &Path) -> SqlitePool {
        let options = SqliteConnectOptions::new().filename(path).create_if_missing(true);
        SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap()
    }
}
