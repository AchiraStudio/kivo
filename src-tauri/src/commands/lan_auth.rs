//! Who may use the servers other devices talk to.
//!
//! Being on the same Wi-Fi proves nothing. Every `/api/` request is refused unless it carries a
//! device key, and every remote command also needs a signed-in user with the right permission.
//!
//! * **Phone or browser** ([`Grant::Client`]): gets `lan_access_key` by typing a short code shown
//!   on the main PC.
//! * **Second cashier PC** ([`Grant::Replica`]): uses the key inside the owner's link
//!   (`online_access_key`), and may also copy and sync the database. A new PC on the same Wi-Fi can
//!   also earn it with the code plus the owner's or an admin's sign-in ([`handle_pair_cashier`]).

use crate::commands::online::{same_key, setting, KEY_HEADER};
use axum::{
    extract::{ConnectInfo, Request, State as AxumState},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use lazy_static::lazy_static;
use serde::Serialize;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Shown as-is by old app versions, so it has to say what to do.
pub const UNPAIRED: &str = "Perangkat ini belum tersambung ke PC utama. Perbarui Kivo di perangkat ini, lalu sambungkan lagi dengan kode atau link dari PC utama.";
pub const SIGN_IN: &str = "Sesi berakhir. Silakan masuk lagi.";
const FORBIDDEN: &str = "Akun Anda tidak punya izin untuk ini.";
const LOCAL: &str = "Hanya bisa dilakukan di PC utama.";
const TOO_MANY: &str = "Terlalu banyak percobaan. Coba lagi beberapa menit lagi.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grant {
    Client,
    Replica,
}

/// Attached to every request that passed the gate.
#[derive(Debug, Clone)]
pub struct Caller {
    pub ip: String,
}

fn new_secret() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

async fn save(pool: &SqlitePool, key: &str, value: &str) -> Result<(), String> {
    sqlx::query("INSERT INTO global_settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The key phones and browsers are given. Created the first time it is needed.
pub async fn client_key(pool: &SqlitePool) -> Result<String, String> {
    let key = setting(pool, "lan_access_key").await;
    if !key.is_empty() {
        return Ok(key);
    }
    let key = new_secret();
    save(pool, "lan_access_key", &key).await?;
    Ok(key)
}

pub async fn grant_for(pool: &SqlitePool, key: Option<&str>) -> Option<Grant> {
    if same_key(key, &setting(pool, "online_access_key").await) {
        Some(Grant::Replica)
    } else if same_key(key, &setting(pool, "lan_access_key").await) {
        Some(Grant::Client)
    } else {
        None
    }
}

/// Copying or changing the database directly is for cashier PCs only.
pub fn needs_replica(path: &str) -> bool {
    path == "/api/lan/export_snapshot"
        || path == "/api/lan/export_database"
        || path.starts_with("/api/lan/queue/")
        || path.starts_with("/api/lan/remote/")
}

fn peer_ip(req: &Request) -> String {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default()
}

pub fn denied(status: StatusCode, message: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], message.to_string()).into_response()
}

/// The gate of the Wi-Fi server. The bundled web app, the hello and pairing are open; every other
/// `/api/` path, including ones added later, needs a key.
pub async fn guard(AxumState(pool): AxumState<SqlitePool>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let ip = peer_ip(&req);
    let public = !path.starts_with("/api/")
        || (req.method() == Method::GET && path == "/api/lan/info")
        || (req.method() == Method::POST && (path == "/api/lan/pair" || path == "/api/lan/pair_cashier"));
    let grant = grant_for(&pool, req.headers().get(KEY_HEADER).and_then(|v| v.to_str().ok())).await;
    match grant {
        Some(grant) if !needs_replica(&path) || grant == Grant::Replica => {
            req.extensions_mut().insert(Caller { ip });
        }
        _ if public => {}
        Some(_) => return denied(StatusCode::FORBIDDEN, LOCAL),
        None => return denied(StatusCode::UNAUTHORIZED, UNPAIRED),
    }
    next.run(req).await
}

// ─── signed-in users and what they may do ─────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// Signing in and out: a paired device, no session yet.
    Open,
    /// Any signed-in user.
    User,
    /// A user holding at least one of these.
    Any(&'static [&'static str]),
    /// Never over the network.
    Never,
}

/// What each remote command asks of the caller. A command that is not listed is refused.
pub fn rule(command: &str) -> Option<Rule> {
    use Rule::*;
    Some(match command {
        "login" | "get_current_user" | "logout" => Open,

        "sysadmin_get_workspaces" | "sysadmin_delete_workspace" | "sysadmin_create_workspace"
        | "assign_user_workspace" | "leave_workspace" | "receive_cloud_sync" => Never,

        // What the till and the home screen read for every user, as on the desktop.
        "get_items_filtered" | "get_item" | "get_item_price_tiers" | "get_categories" | "get_brands" | "get_banks"
        | "get_settings" | "get_next_transaction_no" | "get_customers" | "get_promos" | "get_promo_detail"
        | "calculate_discounts" | "get_sales" | "get_sales_history" | "get_sale_detail" | "get_sales_summary" | "get_top_selling_items"
        | "get_sales_by_payment_method" | "get_low_stock_alerts" | "get_expiring_items" | "get_stock_valuation"
        | "get_stock_overview" | "get_users" | "get_permission_definitions" | "get_role_default_permissions"
        | "get_user_permissions" | "get_sync_status" | "get_lan_status" | "get_lan_peers" | "get_available_workspaces"
        | "list_printers" | "print_raw_receipt" | "lan_remote_print_receipt" => User,

        "create_sale" => Any(&["sales.create"]),
        "create_sale_return" => Any(&["sales.return"]),
        "delete_sale" => Any(&["sales.delete"]),
        "correct_sale_hpp" => Any(&["accounting.manage", "sales.delete"]),
        "kick_cash_drawer" | "lan_remote_kick_drawer" => Any(&["sales.cash_drawer", "sales.create"]),

        "add_item" => Any(&["items.create"]),
        "update_item" | "toggle_item_active" | "bulk_update_category" => Any(&["items.edit"]),
        "delete_item" => Any(&["items.delete"]),
        "add_item_unit" | "update_item_unit" | "delete_item_unit" | "add_category" | "update_category"
        | "delete_category" | "add_brand" | "update_brand" | "delete_brand" => Any(&["items.edit", "items.create"]),
        "set_item_price" | "set_item_cost_price" | "update_item_wholesale_price" | "save_item_price_tiers" => {
            Any(&["items.change_price"])
        }

        "get_stock_movements" => Any(&["inventory.view"]),
        "adjust_stock" | "bulk_add_stock" => Any(&["inventory.adjust"]),
        "set_initial_stock" => Any(&["inventory.adjust", "items.create"]),
        "create_opname_session" | "submit_opname_lines" | "finalize_opname" => Any(&["inventory.opname"]),
        "apply_hpp_retroactive" => Any(&["settings.general"]),

        "add_customer" | "update_customer" | "toggle_customer_active" | "get_health_records" | "save_health_record"
        | "delete_health_record" | "get_medicine_presets" | "save_medicine_preset" | "delete_medicine_preset" => {
            Any(&["crm.customers"])
        }
        "get_suppliers" => Any(&["purchasing.view", "purchasing.create", "crm.suppliers"]),
        "add_supplier" | "update_supplier" | "toggle_supplier_active" => Any(&["crm.suppliers"]),
        "create_promo" | "update_promo" | "delete_promo" | "toggle_promo_active" => Any(&["promos.manage"]),

        "get_purchases" | "get_purchase_detail" | "get_purchase_orders" | "get_po_lines" => Any(&["purchasing.view"]),
        "create_purchase_order" | "cancel_purchase_order" => Any(&["purchasing.create"]),
        "receive_goods" | "receive_goods_direct" => Any(&["purchasing.receive"]),
        "add_purchase_payment" => Any(&["purchasing.payment"]),
        "create_purchase_return" => Any(&["purchasing.return"]),

        "get_outstanding_payables" | "get_purchase_summary" | "get_supplier_price_comparison" | "get_customer_report" | "get_sales_recap_report"
        | "get_detailed_sales_lines" | "get_sales_by_cashier_summary" | "get_daily_sales_recap"
        | "get_trial_balance" | "get_profit_loss" | "get_balance_sheet" => Any(&["reports.view", "accounting.manage"]),
        "get_accounts" | "get_journal_entries" | "get_journal_detail" => Any(&["accounting.manage", "reports.view"]),
        "create_account" | "update_account" | "delete_account" | "create_manual_journal" | "cash_in" | "cash_out" => {
            Any(&["accounting.manage"])
        }

        "set_setting" => Any(&["settings.general", "settings.hardware"]),
        // Anyone signed in may report; the commands themselves keep the list for the owner.
        "report_add" | "report_list" | "report_set_status" | "report_delete" => User,
        _ => return None,
    })
}

struct User {
    permissions: Vec<String>,
}

async fn session_user(pool: &SqlitePool, token: &str) -> Option<User> {
    let row = sqlx::query(
        "SELECT u.role, u.permissions FROM local_sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token = ? AND datetime(s.expires_at) > datetime('now') AND u.active = 1",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;
    let role: String = row.get("role");
    let raw: String = row.get::<Option<String>, _>("permissions").unwrap_or_else(|| "default".into());
    let (_, permissions) = crate::commands::auth::resolve_effective_permissions(pool, &role, &raw).await;
    Some(User { permissions })
}

pub fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
}

/// May this request run `command`? `Err` carries the message and whether the caller must sign in.
pub async fn authorize(
    pool: &SqlitePool,
    command: &str,
    params: &serde_json::Value,
    headers: &HeaderMap,
) -> Result<(), (&'static str, bool)> {
    let needed = match rule(command) {
        None | Some(Rule::Never) => return Err((LOCAL, false)),
        Some(Rule::Open) => return Ok(()),
        Some(rule) => rule,
    };
    let Some(user) = session_user(pool, bearer(headers)).await else {
        return Err((SIGN_IN, true));
    };
    let has = |p: &str| user.permissions.iter().any(|mine| mine == "*" || mine == p);
    if let Rule::Any(wanted) = needed {
        if !wanted.iter().any(|p| has(p)) {
            return Err((FORBIDDEN, false));
        }
    }
    // A remote device may not move this PC to another network, workspace or set of keys.
    if command == "set_setting" {
        let key = params["key"].as_str().unwrap_or_default();
        if key.starts_with("lan_") || key.starts_with("workspace_") || key == "has_completed_setup" {
            return Err((LOCAL, false));
        }
    }
    Ok(())
}

// ─── slowing down guessing ────────────────────────────────────────────────────

const WINDOW: Duration = Duration::from_secs(5 * 60);

lazy_static! {
    static ref FAILURES: Mutex<HashMap<String, (u32, Instant)>> = Mutex::new(HashMap::new());
    static ref CODE: Mutex<Option<(String, Instant)>> = Mutex::new(None);
}

fn blocked(bucket: &str, limit: u32) -> bool {
    FAILURES
        .lock()
        .ok()
        .and_then(|f| f.get(bucket).map(|(n, since)| *n >= limit && since.elapsed() < WINDOW))
        .unwrap_or(false)
}

fn failed(bucket: &str) -> u32 {
    let Ok(mut failures) = FAILURES.lock() else { return 0 };
    let entry = failures.entry(bucket.to_string()).or_insert((0, Instant::now()));
    if entry.1.elapsed() >= WINDOW {
        *entry = (0, Instant::now());
    }
    entry.0 += 1;
    entry.0
}

const LOGIN_TRIES: u32 = 10;

pub fn login_blocked(ip: &str) -> Option<&'static str> {
    blocked(&format!("login {ip}"), LOGIN_TRIES).then_some(TOO_MANY)
}

pub fn login_failed(ip: &str) {
    failed(&format!("login {ip}"));
}

// ─── pairing codes ────────────────────────────────────────────────────────────

pub const CODE_LIFE: Duration = Duration::from_secs(10 * 60);
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

fn new_code() -> String {
    uuid::Uuid::new_v4().as_bytes().iter().take(8).map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect()
}

/// The code on screen and how long it still works, replaced once it has been used or has run out.
pub fn current_code() -> (String, u64) {
    let mut slot = CODE.lock().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some((code, since)) if since.elapsed() < CODE_LIFE => (code.clone(), (CODE_LIFE - since.elapsed()).as_secs()),
        _ => {
            let code = new_code();
            *slot = Some((code.clone(), Instant::now()));
            (code, CODE_LIFE.as_secs())
        }
    }
}

pub fn forget_code() {
    if let Ok(mut slot) = CODE.lock() {
        *slot = None;
    }
}

/// `use_up`: false only looks, so a mistyped password does not cost the owner the code.
fn check_code(ip: &str, given: &str, use_up: bool) -> Result<(), &'static str> {
    let bucket = format!("pair {ip}");
    if blocked(&bucket, 5) {
        return Err(TOO_MANY);
    }
    let given: String = given.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    // Checked and used up under one lock, so two devices cannot both get in with it.
    if let Ok(mut slot) = CODE.lock() {
        if slot.as_ref().is_some_and(|(code, since)| since.elapsed() < CODE_LIFE && same_key(Some(&given), code)) {
            if use_up {
                *slot = None;
            }
            return Ok(());
        }
    }
    failed(&bucket);
    // Many wrong guesses from many addresses: the code is no longer worth trusting.
    if failed("pair *") % 20 == 0 {
        forget_code();
    }
    Err("Kode salah atau sudah kedaluwarsa. Lihat kode terbaru di PC utama.")
}

#[derive(Debug, serde::Deserialize)]
pub struct PairRequest {
    pub code: String,
}

#[derive(Debug, Serialize)]
pub struct PairResponse {
    pub key: String,
}

/// `POST /api/lan/pair`: trades the code on the main PC's screen for the phone and browser key.
pub async fn handle_pair(pool: &SqlitePool, ip: &str, request: PairRequest) -> Response {
    if let Err(message) = check_code(ip, &request.code, true) {
        return denied(StatusCode::UNAUTHORIZED, message);
    }
    match client_key(pool).await {
        Ok(key) => axum::Json(PairResponse { key }).into_response(),
        Err(e) => denied(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

// ─── a new cashier PC on the same Wi-Fi ───────────────────────────────────────

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PairCashierRequest {
    pub code: String,
    pub username: String,
    pub password: String,
}

/// `POST /api/lan/pair_cashier`: the key of a cashier PC can copy the whole database, so the code
/// alone is not enough: the owner or an admin also signs in. Refusals are 403, never 401, which is
/// what a main PC too old to know this path answers.
pub async fn handle_pair_cashier(
    pool: &SqlitePool,
    ip: &str,
    request: PairCashierRequest,
    state: tauri::State<'_, crate::AppState>,
) -> Response {
    let refuse = |message: &str| denied(StatusCode::FORBIDDEN, message);
    if let Some(message) = login_blocked(ip) {
        return refuse(message);
    }
    if let Err(message) = check_code(ip, &request.code, false) {
        return refuse(message);
    }
    let signed_in = match crate::commands::auth::login(request.username, request.password, state).await {
        Ok(signed_in) => signed_in,
        Err(message) => {
            login_failed(ip);
            return refuse(&message);
        }
    };
    // Only the sign-in was wanted, not a session.
    let _ = sqlx::query("DELETE FROM local_sessions WHERE token = ?").bind(&signed_in.token).execute(pool).await;
    grant_cashier(pool, ip, &request.code, &signed_in.user.role).await
}

async fn grant_cashier(pool: &SqlitePool, ip: &str, code: &str, role: &str) -> Response {
    if !matches!(role, "owner" | "admin" | "sysadmin") {
        return denied(StatusCode::FORBIDDEN, "Pakai akun pemilik atau admin untuk menyambungkan PC kasir.");
    }
    if let Err(message) = check_code(ip, code, true) {
        return denied(StatusCode::FORBIDDEN, message);
    }
    match crate::commands::online::access_key(pool).await {
        Ok(key) => axum::Json(PairResponse { key }).into_response(),
        Err(e) => denied(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

// ─── on the main PC ───────────────────────────────────────────────────────────

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    /// What to type on a phone or in a browser.
    pub code: String,
    pub seconds_left: u64,
    pub address: String,
}

async fn require_manager(token: String, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    match crate::commands::auth::get_current_user(token, state).await?.role.as_str() {
        "owner" | "admin" | "sysadmin" => Ok(()),
        _ => Err("Hanya pemilik atau admin yang bisa menyambungkan perangkat.".into()),
    }
}

#[tauri::command]
pub async fn lan_pairing(token: String, state: tauri::State<'_, crate::AppState>) -> Result<Pairing, String> {
    require_manager(token, state).await?;
    let (code, seconds_left) = current_code();
    Ok(Pairing { code, seconds_left, address: format!("{}:3699", crate::commands::lan::get_local_ip()) })
}

/// Cuts off every phone, browser and cashier PC; each has to be connected again.
#[tauri::command]
pub async fn lan_revoke_devices(token: String, state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    require_manager(token, state.clone()).await?;
    save(&state.db_pool, "lan_access_key", &new_secret()).await?;
    save(&state.db_pool, "online_access_key", &new_secret()).await?;
    forget_code();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands the server actually answers, read from its source.
    fn served() -> Vec<String> {
        let source = include_str!("lan.rs");
        let start = source.find("let res: Result<serde_json::Value, String> = match cmd {").unwrap();
        let end = source[start..].find("unknown => Err").unwrap() + start;
        source[start..end]
            .lines()
            .filter_map(|line| line.strip_prefix("        \""))
            .filter_map(|line| line.split_once("=>").map(|(names, _)| names))
            .flat_map(|names| names.split('|'))
            .map(|name| name.trim().trim_matches('"').to_string())
            .collect()
    }

    #[test]
    fn every_command_the_server_answers_has_a_rule() {
        let served = served();
        assert!(served.len() > 100, "only found {}", served.len());
        let missing: Vec<_> = served.iter().filter(|c| rule(c).is_none()).collect();
        assert!(missing.is_empty(), "no rule for {:?}", missing);
        assert_eq!(rule("something_new"), None, "unlisted commands must be refused");
    }

    /// The pairing code is one per program, so tests that use it take turns.
    static CODE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn shop() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE global_settings (key TEXT PRIMARY KEY, value TEXT)",
            "CREATE TABLE users (id TEXT, role TEXT, permissions TEXT, active BOOLEAN)",
            "CREATE TABLE local_sessions (token TEXT, user_id TEXT, expires_at TEXT)",
            "CREATE TABLE role_default_permissions (role TEXT, permissions TEXT)",
            "INSERT INTO role_default_permissions VALUES ('cashier', '[\"sales.create\"]')",
            "INSERT INTO users VALUES ('o','owner','default',1), ('c','cashier','default',1), ('x','owner','default',0)",
            "INSERT INTO global_settings VALUES ('online_access_key','replica-key'), ('lan_access_key','phone-key')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let later = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
        // Expired a minute ago but still "today": a plain text comparison would let it through.
        let just_now = (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
        for (token, user, until) in [("owner", "o", &later), ("cashier", "c", &later), ("old", "o", &just_now), ("off", "x", &later)] {
            sqlx::query("INSERT INTO local_sessions VALUES (?, ?, ?)").bind(token).bind(user).bind(until).execute(&pool).await.unwrap();
        }
        pool
    }

    fn signed_in(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
        headers
    }

    #[tokio::test]
    async fn commands_need_a_live_session_and_the_right_permission() {
        let pool = shop().await;
        let none = serde_json::Value::Null;
        let run = |command: &'static str, token: &'static str| {
            let pool = pool.clone();
            async move { authorize(&pool, command, &serde_json::Value::Null, &signed_in(token)).await }
        };
        assert!(run("login", "").await.is_ok());
        for token in ["", "nope", "old", "off"] {
            assert_eq!(run("get_users", token).await, Err((SIGN_IN, true)), "token {token:?}");
        }
        assert!(run("create_sale", "cashier").await.is_ok());
        assert_eq!(run("delete_sale", "cashier").await, Err((FORBIDDEN, false)));
        assert_eq!(run("delete_item", "cashier").await, Err((FORBIDDEN, false)));
        assert!(run("delete_sale", "owner").await.is_ok());
        assert_eq!(run("sysadmin_delete_workspace", "owner").await, Err((LOCAL, false)));
        assert_eq!(run("drop_everything", "owner").await, Err((LOCAL, false)));
        let lan_key = serde_json::json!({ "key": "lan_access_key", "value": "x" });
        assert!(authorize(&pool, "set_setting", &lan_key, &signed_in("owner")).await.is_err());
        let printer = serde_json::json!({ "key": "printer_name", "value": "x" });
        assert!(authorize(&pool, "set_setting", &printer, &signed_in("owner")).await.is_ok());
        assert!(authorize(&pool, "get_items_filtered", &none, &signed_in("cashier")).await.is_ok());
    }

    #[tokio::test]
    async fn every_api_path_is_closed_without_a_key() {
        let pool = shop().await;
        let router = axum::Router::new()
            .fallback(|| async { "ok" })
            .layer(axum::middleware::from_fn_with_state(pool, guard));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.ok() });
        let client = reqwest::Client::new();
        let status = |method: reqwest::Method, path: &'static str, key: &'static str| {
            let request = client.request(method, format!("{base}{path}")).header(KEY_HEADER, key);
            async move { request.send().await.unwrap().status().as_u16() }
        };
        use reqwest::Method as M;
        let closed = [
            "/api/lan/rpc", "/api/lan/poll", "/api/lan/version", "/api/lan/export_snapshot",
            "/api/lan/export_database", "/api/lan/queue/push", "/api/lan/queue/pull", "/api/lan/remote/kick_drawer",
            "/api/lan/remote/print_receipt", "/api/lan/active_session", "/api/lan/pair_with_parent", "/api/added/later",
        ];
        for path in closed {
            for key in ["", "wrong"] {
                assert_eq!(status(M::GET, path, key).await, 401, "{path} with {key:?}");
                assert_eq!(status(M::POST, path, key).await, 401, "{path} with {key:?}");
            }
        }
        assert_eq!(status(M::GET, "/api/lan/info", "").await, 200);
        assert_eq!(status(M::POST, "/api/lan/pair", "").await, 200);
        assert_eq!(status(M::POST, "/api/lan/pair_cashier", "").await, 200);
        assert_eq!(status(M::GET, "/assets/app.js", "").await, 200);
        assert_eq!(status(M::POST, "/api/lan/rpc", "phone-key").await, 200);
        for path in ["/api/lan/export_snapshot", "/api/lan/export_database", "/api/lan/queue/pull", "/api/lan/remote/kick_drawer"] {
            assert_eq!(status(M::GET, path, "phone-key").await, 403, "a phone must not reach {path}");
            assert_eq!(status(M::GET, path, "replica-key").await, 200, "{path}");
        }
    }

    #[tokio::test]
    async fn only_an_owner_or_admin_with_the_code_gets_a_cashier_pc_key() {
        let _turn = CODE_TESTS.lock().await;
        let pool = shop().await;
        let (code, _) = current_code();
        assert_eq!(grant_cashier(&pool, "10.0.1.1", &code, "cashier").await.status(), StatusCode::FORBIDDEN);
        assert_eq!(grant_cashier(&pool, "10.0.1.1", "00000000", "owner").await.status(), StatusCode::FORBIDDEN);
        // Looking at the code (before the password is checked) does not use it up.
        assert!(check_code("10.0.1.1", &code, false).is_ok());
        let response = grant_cashier(&pool, "10.0.1.1", &code, "owner").await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["key"], "replica-key");
        assert_eq!(grant_cashier(&pool, "10.0.1.1", &code, "owner").await.status(), StatusCode::FORBIDDEN, "used up");
    }

    #[test]
    fn a_wrong_code_is_counted_and_then_refused() {
        let _turn = CODE_TESTS.blocking_lock();
        let (code, left) = current_code();
        assert!(code.len() == 8 && left > 0);
        assert!(check_code("10.0.0.1", &code.to_lowercase(), true).is_ok());
        assert!(check_code("10.0.0.4", &code, true).is_err(), "a code lets one device in");
        let (code, _) = current_code();
        for _ in 0..5 {
            assert!(check_code("10.0.0.2", "00000000", true).is_err());
        }
        assert_eq!(check_code("10.0.0.2", &code, true), Err(TOO_MANY), "locked even with the right code");
        assert!(check_code("10.0.0.3", &code, true).is_ok(), "other devices are not locked out");
    }
}
