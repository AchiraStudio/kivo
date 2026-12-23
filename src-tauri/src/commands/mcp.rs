use axum::{
    extract::State as AxumState,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use lazy_static::lazy_static;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::RwLock;
use tower_http::cors::{Any, CorsLayer};
use uuid::Uuid;

use crate::AppState;

pub const DEFAULT_MCP_PORT: u16 = 3700;
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Clone)]
struct McpHttpContext {
    pool: SqlitePool,
    app_handle: AppHandle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpStatus {
    pub running: bool,
    pub enabled: bool,
    pub port: u16,
    pub url: String,
    pub token: String,
    pub tool_count: usize,
    pub last_call_at: Option<String>,
    pub total_calls: u64,
    /// Why the server is not running, when it could not start. Empty otherwise.
    pub error: String,
}

struct McpRuntimeState {
    running: bool,
    error: String,
    port: u16,
    token: String,
    /// Second token, new on every launch, that can only call read tools. Used by Kivo AI.
    read_only_token: String,
    last_call_at: Option<String>,
    total_calls: u64,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

lazy_static! {
    static ref MCP_RUNTIME: Arc<RwLock<McpRuntimeState>> = Arc::new(RwLock::new(McpRuntimeState {
        running: false,
        error: String::new(),
        port: DEFAULT_MCP_PORT,
        token: String::new(),
        read_only_token: format!("kivo_ro_{}", Uuid::new_v4().simple()),
        last_call_at: None,
        total_calls: 0,
        shutdown_tx: None,
    }));
}

const BLOCKED_ADMIN_TOOLS: &[&str] = &[
    "reset_db_specific",
    "nuke_cloud_workspace_data",
    "sysadmin_login",
    "sysadmin_get_workspaces",
    "sysadmin_create_workspace",
    "sysadmin_create_workspace_invite",
    "sysadmin_update_workspace_password",
    "sysadmin_delete_workspace",
    "update_role_default_permissions",
    "update_user_permissions",
    "delete_user",
    "toggle_user_active",
    "reset_user_password",
    "set_cloud_config",
    "set_setting",
    "export_database",
    "optimize_database",
    "open_devtools",
    "kick_cash_drawer",
    "delete_account",
];

pub fn is_blocked_admin_tool(name: &str) -> bool {
    BLOCKED_ADMIN_TOOLS.contains(&name)
}

/// Tools a read-only caller may use. Matching by prefix means a new tool is blocked until
/// its name says it only reads.
fn is_read_only_tool(name: &str) -> bool {
    ["get_", "search_", "list_"].iter().any(|p| name.starts_with(p)) || name == "report_issue"
}

/// URL and token for the built-in AI assistant, or `None` when the MCP server is off.
///
/// With `changes_for` (a chat id) the token is one made for that run alone: it may call tools that
/// change data, but each change waits for the user's approval (see `agent_approval`). Hand it back
/// with `agent_approval::release` when the run ends.
pub(crate) async fn agent_access(changes_for: Option<&str>) -> Option<(String, String)> {
    let rt = MCP_RUNTIME.read().await;
    if !rt.running {
        return None;
    }
    let token = match changes_for {
        Some(session) => super::agent_approval::mint(session),
        None => rt.read_only_token.clone(),
    };
    Some((format!("http://127.0.0.1:{}/mcp", rt.port), token))
}

fn bearer_of(headers: &HeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

async fn ensure_mcp_token(pool: &SqlitePool) -> String {
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT value FROM global_settings WHERE key = 'mcp_api_token' AND value != ''",
    )
    .fetch_optional(pool)
    .await
    .unwrap_or(None);

    if let Some(tok) = existing {
        return tok;
    }

    let generated = format!("kivo_mcp_{}", Uuid::new_v4().simple());
    let _ = sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES ('mcp_api_token', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(&generated)
    .execute(pool)
    .await;

    generated
}

async fn is_mcp_enabled_in_db(pool: &SqlitePool) -> bool {
    let val: Option<String> =
        sqlx::query_scalar("SELECT value FROM global_settings WHERE key = 'mcp_enabled'")
            .fetch_optional(pool)
            .await
            .unwrap_or(None);

    match val.as_deref() {
        Some("false") | Some("0") => false,
        _ => true, // Auto-enabled by default on app load
    }
}

/// Ports tried when the usual one stays taken.
const FALLBACK_PORTS: std::ops::Range<u16> = 3710..3730;
/// A Kivo that was just updated or restarted may still be closing: wait for its port a few seconds.
const BIND_TRIES: u32 = 10;
const BIND_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Listen on `port`. When something else keeps it (typically the previous Kivo that has not finished closing),
/// retry for a few seconds, then take the first free port of `fallback`. Returns the listener and its port.
async fn bind_with_fallback(
    port: u16,
    tries: u32,
    wait: std::time::Duration,
    fallback: std::ops::Range<u16>,
) -> Result<(tokio::net::TcpListener, u16), String> {
    let mut last = String::new();
    for attempt in 0..tries.max(1) {
        match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return Ok((listener, port)),
            Err(e) => last = e.to_string(),
        }
        if attempt + 1 < tries {
            tokio::time::sleep(wait).await;
        }
    }
    for other in fallback {
        if let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", other)).await {
            eprintln!("⚠️ [MCP] Port {} is taken ({}); using {} instead", port, last, other);
            return Ok((listener, other));
        }
    }
    Err(format!(
        "Port {} dipakai program lain (biasanya Kivo lama yang belum tertutup) dan tidak ada port cadangan yang bebas. Tutup semua Kivo lewat Task Manager lalu coba lagi. Detail: {}",
        port, last
    ))
}

pub async fn start_mcp_server(pool: SqlitePool, app_handle: AppHandle, port: u16) {
    let token = ensure_mcp_token(&pool).await;
    if !is_mcp_enabled_in_db(&pool).await {
        let mut rt = MCP_RUNTIME.write().await;
        rt.token = token;
        rt.port = port;
        rt.running = false;
        return;
    }

    {
        let rt = MCP_RUNTIME.read().await;
        if rt.running {
            return;
        }
    }

    let ctx = McpHttpContext {
        pool: pool.clone(),
        app_handle: app_handle.clone(),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let router = Router::new()
        .route("/mcp", post(handle_mcp_rpc))
        .route("/mcp/health", get(handle_mcp_health))
        .layer(cors)
        .with_state(ctx);

    match bind_with_fallback(port, BIND_TRIES, BIND_WAIT, FALLBACK_PORTS).await {
        Ok((listener, port)) => {
            let addr = format!("127.0.0.1:{}", port);
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            let url = format!("http://{}/mcp", addr);
            let token_for_heal = token.clone();
            {
                let mut rt = MCP_RUNTIME.write().await;
                rt.running = true;
                rt.error.clear();
                rt.port = port;
                rt.token = token;
                rt.shutdown_tx = Some(tx);
            }
            println!("🔌 [MCP] Kivo MCP server auto-started on {}", url);
            // Heal any stale ephemeral read-only token (`kivo_ro_` / `kivo_ag_`) that older Kivo
            // versions left in Antigravity's global MCP config.
            let heal_handle = app_handle.clone();
            tokio::spawn(async move {
                super::agent::heal_agy_global_mcp(&heal_handle, &url, &token_for_heal);
            });

            tokio::spawn(async move {
                let server = axum::serve(listener, router).with_graceful_shutdown(async {
                    let _ = rx.await;
                });
                if let Err(e) = server.await {
                    eprintln!("❌ [MCP] Server error: {}", e);
                }
                let mut rt = MCP_RUNTIME.write().await;
                rt.running = false;
                rt.shutdown_tx = None;
            });
        }
        Err(e) => {
            eprintln!("⚠️ [MCP] Could not start: {}", e);
            let mut rt = MCP_RUNTIME.write().await;
            rt.running = false;
            rt.error = e;
            rt.port = port;
            rt.token = token;
        }
    }
}

pub async fn stop_mcp_server() {
    let tx = {
        let mut rt = MCP_RUNTIME.write().await;
        rt.running = false;
        rt.shutdown_tx.take()
    };
    if let Some(sender) = tx {
        let _ = sender.send(());
    }
}

fn check_bearer_auth(headers: &HeaderMap, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(auth_val) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(provided) = auth_val.strip_prefix("Bearer ").or_else(|| auth_val.strip_prefix("bearer ")) else {
        return false;
    };
    provided.trim() == expected_token
}

/// The body of a successful `tools/call` answer.
///
/// `structuredContent` has to be a JSON object (MCP spec). Clients such as Claude Code reject a bare list, which made
/// every tool that returns one (categories, brands...) look broken, so lists travel as text only. Large payloads are
/// sent once as text rather than twice, without truncating any rows.
fn tool_result_body(result: Value) -> Value {
    // Compact JSON: pretty-printing inflates big listings ~30% for no reader benefit.
    let text = serde_json::to_string(&result).unwrap_or_else(|_| result.to_string());
    if text.len() > 32 * 1024 || !result.is_object() {
        json!({ "content": [{ "type": "text", "text": text }], "isError": false })
    } else {
        json!({ "content": [{ "type": "text", "text": text }], "structuredContent": result, "isError": false })
    }
}

async fn handle_mcp_health() -> Json<Value> {
    let rt = MCP_RUNTIME.read().await;
    Json(json!({
        "status": if rt.running { "ok" } else { "stopped" },
        "server": "kivo-mcp",
        "version": env!("CARGO_PKG_VERSION"),
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "tools": mcp_tool_definitions().len()
    }))
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

fn rpc_ok(id: Value, result: Value) -> (StatusCode, Json<Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        })),
    )
}

fn rpc_err(id: Value, code: i64, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message.into()
            }
        })),
    )
}

async fn handle_mcp_rpc(
    AxumState(ctx): AxumState<McpHttpContext>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    let (expected_token, read_only_token) = {
        let rt = MCP_RUNTIME.read().await;
        (rt.token.clone(), rt.read_only_token.clone())
    };

    let bearer = bearer_of(&headers);
    // One run of the built-in assistant: may change data, but only after the user agrees.
    let agent_run = super::agent_approval::is_agent_token(&bearer);
    let full_access = agent_run || check_bearer_auth(&headers, &expected_token);
    if !full_access && !check_bearer_auth(&headers, &read_only_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": req.id.unwrap_or(Value::Null),
                "error": {
                    "code": -32001,
                    "message": "Unauthorized: missing or invalid Bearer token. Copy your token from Kivo Settings -> MCP Server."
                }
            })),
        );
    }

    // Notifications (no id) get 202 Accepted
    if req.method == "notifications/initialized" || req.method.starts_with("notifications/") {
        return (StatusCode::ACCEPTED, Json(json!({})));
    }

    let id = req.id.clone().unwrap_or(Value::Null);

    match req.method.as_str() {
        "initialize" => rpc_ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "kivo-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": super::mcp_ext::INSTRUCTIONS
            }),
        ),
        "server/discover" => rpc_ok(
            id,
            json!({
                "protocolVersions": [MCP_PROTOCOL_VERSION, "2026-07-28"],
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "kivo-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": super::mcp_ext::INSTRUCTIONS
            }),
        ),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => {
            let mut tools = mcp_tool_definitions();
            // Deleting a sale is only for Kivo AI, where every call waits for the user.
            if !agent_run {
                tools.retain(|t| t["name"] != "delete_sale");
            }
            if !full_access {
                tools.retain(|t| t["name"].as_str().is_some_and(is_read_only_tool));
            }
            rpc_ok(id, json!({ "tools": tools }))
        }
        "resources/list" => rpc_ok(id, json!({ "resources": mcp_resource_definitions() })),
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri == "kivo://docs/instructions" {
                return rpc_ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "text/markdown",
                            "text": super::mcp_ext::INSTRUCTIONS
                        }]
                    }),
                );
            }
            match read_mcp_resource(&ctx, uri).await {
                Ok(content) => rpc_ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": serde_json::to_string_pretty(&content).unwrap_or_default()
                        }]
                    }),
                ),
                Err(e) => rpc_err(id, -32602, e),
            }
        }
        "tools/call" => {
            let tool_name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            if tool_name.is_empty() {
                return rpc_err(id, -32602, "Missing required parameter: name");
            }
            if is_blocked_admin_tool(tool_name) {
                return rpc_err(
                    id,
                    -32602,
                    format!("Tool '{}' is restricted (admin control blocked by MCP policy).", tool_name),
                );
            }

            if !full_access && !is_read_only_tool(tool_name) {
                return rpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": "Error: this connection can only read." }],
                        "isError": true
                    }),
                );
            }

            if tool_name == "delete_sale" && !super::agent_approval::may_delete_sales(&bearer) {
                return rpc_ok(
                    id,
                    json!({ "content": [{ "type": "text", "text": "Error: akun ini tidak punya izin Hapus Transaksi Penjualan, atau sambungan ini bukan Kivo AI. Tidak ada yang dihapus. Minta pemilik menghapusnya atau memberi izin." }], "isError": true }),
                );
            }

            {
                let mut rt = MCP_RUNTIME.write().await;
                rt.total_calls += 1;
                rt.last_call_at = Some(chrono::Utc::now().to_rfc3339());
            }

            let is_write = is_write_tool(tool_name);
            if !is_read_only_tool(tool_name) && super::agent_approval::cannot_preview(tool_name, &args) {
                return rpc_ok(
                    id,
                    json!({ "content": [{ "type": "text", "text": format!("Error: {} has no preview, so nothing was done. Call it again without dry_run to save it; the user is asked to approve first.", tool_name) }], "isError": true }),
                );
            }
            // Anything that is not plainly a read needs approval, even a tool missing from the write list.
            if agent_run && !is_read_only_tool(tool_name) && !super::agent_approval::is_preview(tool_name, &args) {
                if let Err(message) =
                    super::agent_approval::ask(&ctx.app_handle, &ctx.pool, &bearer, tool_name, &args).await
                {
                    return rpc_ok(
                        id,
                        json!({ "content": [{ "type": "text", "text": format!("Error: {}", message) }], "isError": true }),
                    );
                }
            }
            let outcome = if super::agent_reports::is_tool(tool_name) {
                report_tool(&ctx, &bearer, tool_name, &args)
            } else {
                execute_mcp_tool(&ctx, tool_name, &args).await.inspect_err(|e| super::agent_reports::note_failure(&bearer, tool_name, e))
            };
            match outcome {
                Ok(result) => {
                    if is_write {
                        let _ = ctx.app_handle.emit("kivo:sync", json!({ "source": "mcp", "tool": tool_name }));
                    }
                    rpc_ok(id, tool_result_body(result))
                }
                Err(e) => rpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": format!("Error: {}", e) }],
                        "isError": true
                    }),
                ),
            }
        }
        _ => rpc_err(id, -32601, format!("Method not found: {}", req.method)),
    }
}

fn is_write_tool(name: &str) -> bool {
    super::mcp_ext::is_write_tool(name)
        || matches!(
        name,
        "add_item"
            | "bulk_add_items"
            | "update_item"
            | "delete_item"
            | "adjust_stock"
            | "bulk_stock_opname"
            | "add_category"
            | "add_brand"
            | "add_supplier"
            | "update_supplier"
            | "add_customer"
            | "update_customer"
            | "save_health_record"
            | "create_purchase_order"
            | "receive_goods_direct"
            | "create_sale"
            | "delete_sale"
            | "reprint_receipt"
            | "correct_sale_hpp"
            | "create_promo"
            | "toggle_promo_active"
            | "create_account"
            | "create_manual_journal"
            | "record_cash_in"
            | "record_cash_out"
            | "add_user"
            | "create_workspace"
    )
}

fn mcp_resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": "kivo://docs/instructions",
            "name": "Kivo MCP usage guide",
            "description": "Business rules and conventions for AI agents: currency, cost_price vs avg_hpp, dry-run workflow, limits.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "kivo://inventory/low-stock",
            "name": "Low Stock Alerts",
            "description": "Items currently at or below their minimum stock threshold.",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "kivo://sales/today",
            "name": "Today's Sales Summary",
            "description": "Revenue, transaction count, and gross profit for today.",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "kivo://masters/categories-brands",
            "name": "Categories and Brands",
            "description": "All active product categories and brands in Kivo.",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "kivo://accounting/accounts",
            "name": "Chart of Accounts",
            "description": "All accounting ledger accounts (COA).",
            "mimeType": "application/json"
        }),
    ]
}

async fn read_mcp_resource(ctx: &McpHttpContext, uri: &str) -> Result<Value, String> {
    let state = ctx.app_handle.state::<AppState>();
    let branch_id = "branch_001".to_string();
    match uri {
        "kivo://inventory/low-stock" => {
            let alerts = crate::commands::inventory::get_low_stock_alerts(branch_id, state).await?;
            Ok(serde_json::to_value(alerts).unwrap_or_default())
        }
        "kivo://sales/today" => {
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let rows = crate::commands::reports::get_sales_summary(branch_id, today.clone(), today, state).await?;
            Ok(serde_json::to_value(rows).unwrap_or_default())
        }
        "kivo://masters/categories-brands" => {
            let cats = crate::commands::masters::get_categories(state.clone()).await?;
            let brands = crate::commands::masters::get_brands(state).await?;
            Ok(json!({ "categories": cats, "brands": brands }))
        }
        "kivo://accounting/accounts" => {
            let accs = crate::commands::accounting::get_accounts(state).await?;
            Ok(serde_json::to_value(accs).unwrap_or_default())
        }
        _ => Err(format!("Unknown resource URI: {}", uri)),
    }
}

pub fn mcp_tool_definitions() -> Vec<Value> {
    let item_props = json!({
        "name": { "type": "string", "description": "Product name (required)" },
        "sku": { "type": "string", "description": "Optional SKU. Auto-generated if omitted." },
        "barcode": { "type": "string", "description": "Optional EAN/UPC barcode" },
        "category_name": { "type": "string", "description": "Category name (auto-created if it does not exist)" },
        "brand_name": { "type": "string", "description": "Brand name (auto-created if it does not exist)" },
        "unit_name": { "type": "string", "description": "Base unit name (default: Pcs)" },
        "price": { "type": "number", "description": "Retail selling price (harga jual)" },
        "cost_price": { "type": "number", "description": "Cost price / HPP modal" },
        "wholesale_price": { "type": "number", "description": "Wholesale price (harga grosir)" },
        "initial_stock": { "type": "number", "description": "Optional opening stock quantity" },
        "min_stock": { "type": "number", "description": "Low-stock alert threshold (default: 5)" },
        "rack_location": { "type": "string", "description": "Shelf / rack location" },
        "generic_name": { "type": "string", "description": "Generic / active ingredient name" },
        "notes": { "type": "string", "description": "Additional notes" }
    });

    let mut update_item_props = super::mcp_ext::item_patch_props();
    update_item_props["item_id"] = json!({ "type": "string", "description": "Item ID to update" });

    let mut tools = vec![
        // ─── INVENTORY & ITEMS ────────────────────────────────────────
        json!({
            "name": "search_items",
            "description": "Search products by name, SKU, barcode or generic name. Returns all item fields (except image_blob), base_unit_id, prices, stock and `total`. Optionally pass `fields` to select specific columns, or `per_page` & `page` to paginate (omit `per_page` or pass 0 for all matching items; no maximum). For the most expensive or cheapest items use sort_by=price with sort_order=desc or asc.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "search": { "type": "string", "description": "Search query (name, SKU, barcode, generic name)" },
                    "page": { "type": "integer", "description": "Page number (default 1)" },
                    "per_page": { "type": "integer", "description": "Optional results per page (no maximum; omit or 0 for all matching items)" },
                    "fields": { "type": "array", "items": { "type": "string" }, "description": "Optional fields to return per item, e.g. [\"id\",\"sku\",\"name\",\"price\",\"current_stock\"]. Omit for all fields." },
                    "category_name": { "type": "string", "description": "Only items in this category" },
                    "brand_name": { "type": "string", "description": "Only items of this brand" },
                    "sort_by": { "type": "string", "enum": ["name", "sku", "price", "category"], "description": "Default name" },
                    "sort_order": { "type": "string", "enum": ["asc", "desc"] },
                    "include_inactive": { "type": "boolean", "description": "Include deactivated items (default false)" }
                }
            }
        }),
        json!({
            "name": "get_item_detail",
            "description": "Get full details of a single item including units, prices, and stock.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "Item ID" }
                },
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "add_item",
            "description": "Create a new product in ONE step: auto-generates SKU if omitted, resolves or creates category/brand by name, creates base unit, sets retail/wholesale/cost prices, and optionally sets initial stock.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": item_props,
                "required": ["name"]
            }
        }),
        json!({
            "name": "bulk_add_items",
            "description": "Batch-create multiple products at once with smart defaults (auto-SKU, auto-category/brand creation, base unit, prices, and initial stock). Ideal for quick data input.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string", "description": "Branch ID (default: branch_001)" },
                    "items": {
                        "type": "array",
                        "description": "Array of items to create",
                        "items": {
                            "type": "object",
                            "properties": item_props,
                            "required": ["name"]
                        }
                    }
                },
                "required": ["items"]
            }
        }),
        json!({
            "name": "update_item",
            "description": "Update one item. Only the fields you pass change. Besides name/SKU/barcode/category/brand/rack/min_stock/notes and the base-unit prices (price, wholesale_price, cost_price) it can set per-unit and per-tier prices (`unit_prices`), quantity-break prices (`price_tiers`), hpp_method, expiry/prescription flags and is_active. Returns the updated item plus a `changes` list (from/to). For many items use bulk_update_items.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": update_item_props,
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "delete_item",
            "description": "Soft-delete (deactivate) an item from inventory.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "Item ID to delete" }
                },
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "get_stock_overview",
            "description": "Get current stock levels for all items in a branch.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string", "description": "Branch ID (default: branch_001)" }
                }
            }
        }),
        json!({
            "name": "get_low_stock_alerts",
            "description": "Get items at or below minimum stock.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string", "description": "Branch ID (default: branch_001)" }
                }
            }
        }),
        json!({
            "name": "get_expiring_items",
            "description": "Get item batches expiring within N days (default 90).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "days": { "type": "integer", "description": "Days ahead (default 90)" }
                }
            }
        }),
        json!({
            "name": "adjust_stock",
            "description": "Add (in) or subtract (out) stock for an item. Automatically resolves base unit if unit_id is omitted.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "Item ID" },
                    "unit_id": { "type": "string", "description": "Optional unit ID (defaults to item base unit)" },
                    "qty": { "type": "number", "description": "Positive quantity to add or remove" },
                    "direction": { "type": "string", "enum": ["in", "out"], "description": "in = add stock, out = remove stock" },
                    "notes": { "type": "string" },
                    "branch_id": { "type": "string" }
                },
                "required": ["item_id", "qty", "direction"]
            }
        }),
        json!({
            "name": "bulk_stock_opname",
            "description": "Set exact physical stock quantities for multiple items at once via a stock opname session.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "notes": { "type": "string" },
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "item_id": { "type": "string" },
                                "unit_id": { "type": "string", "description": "Optional (auto-resolved to base unit)" },
                                "actual_qty": { "type": "number" },
                                "notes": { "type": "string" }
                            },
                            "required": ["item_id", "actual_qty"]
                        }
                    }
                },
                "required": ["items"]
            }
        }),
        // ─── MASTERS ──────────────────────────────────────────────────
        json!({
            "name": "get_categories",
            "description": "List all product categories.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_category",
            "description": "Create a new product category.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "parent_id": { "type": "string" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "get_brands",
            "description": "List all product brands.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_brand",
            "description": "Create a new product brand.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }
        }),
        // ─── SUPPLIERS & PURCHASING ───────────────────────────────────
        json!({
            "name": "get_suppliers",
            "description": "List suppliers.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_supplier",
            "description": "Create a new supplier.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "contact_person": { "type": "string" },
                    "phone": { "type": "string" },
                    "email": { "type": "string" },
                    "address": { "type": "string" },
                    "payment_terms": { "type": "string" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "get_purchase_orders",
            "description": "List purchase orders.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "branch_id": { "type": "string" } }
            }
        }),
        json!({
            "name": "receive_goods_direct",
            "description": "Directly receive stock from a supplier without a PO (updates inventory stock & HPP).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "supplier_id": { "type": "string" },
                    "invoice_no": { "type": "string" },
                    "lines": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "item_id": { "type": "string" },
                                "unit_id": { "type": "string" },
                                "qty": { "type": "number" },
                                "unit_cost": { "type": "number" },
                                "batch_no": { "type": "string" },
                                "expiry_date": { "type": "string" }
                            },
                            "required": ["item_id", "qty", "unit_cost"]
                        }
                    }
                },
                "required": ["supplier_id", "lines"]
            }
        }),
        // ─── CUSTOMERS & HEALTH ───────────────────────────────────────
        json!({
            "name": "get_customers",
            "description": "List customers/members.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_customer",
            "description": "Create a new customer/member.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "phone": { "type": "string" },
                    "email": { "type": "string" },
                    "address": { "type": "string" },
                    "region": { "type": "string" },
                    "customer_tier": { "type": "string", "enum": ["regular", "member", "vip"] }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "get_health_records",
            "description": "Get clinic health check records for a customer.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "customer_id": { "type": "string" } },
                "required": ["customer_id"]
            }
        }),
        json!({
            "name": "save_health_record",
            "description": "Record a clinic health check (blood sugar, uric acid, cholesterol, blood pressure, notes, medicines) for a customer.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "customer_id": { "type": "string" },
                    "checked_at": { "type": "string", "description": "YYYY-MM-DD" },
                    "gula_darah": { "type": "number" },
                    "asam_urat": { "type": "number" },
                    "kolesterol": { "type": "number" },
                    "tensi_sistolik": { "type": "integer" },
                    "tensi_diastolik": { "type": "integer" },
                    "notes": { "type": "string" }
                },
                "required": ["customer_id"]
            }
        }),
        // ─── SALES & REPORTS ──────────────────────────────────────────
        json!({
            "name": "delete_sale",
            "description": "Permanently delete one sale (void a receipt): the sale, its payments, returns and journal entries are removed and the stock goes back. Cannot be undone. Get sale_id from get_sales by matching transaction_no. The user approves each sale.",
            "annotations": { "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sale_id": { "type": "string", "description": "The sale's id from get_sales (not the receipt number)" }
                },
                "required": ["sale_id"]
            }
        }),
        json!({
            "name": "get_sales",
            "description": "Get recent sales transactions.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "limit": { "type": "integer", "description": "Optional max transactions to return (omit or 0 for all)" }
                }
            }
        }),
        json!({
            "name": "get_sale_detail",
            "description": "Get full detail of a completed sale: header (including total_cogs), line items (sale_line_id, item_id, item_name, unit_name, qty, price, discount_amount, subtotal, hpp_value), payments, and cashier name. Pass sale_id or transaction_no (e.g. '0712/KSR/2612').",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sale_id": { "type": "string", "description": "Sale ID from get_sales" },
                    "transaction_no": { "type": "string", "description": "Receipt/transaction number, e.g. '0712/KSR/2612'" }
                }
            }
        }),
        json!({
            "name": "reprint_receipt",
            "description": "Reprint the thermal receipt for a completed sale to the configured store printer (or Windows default printer). Pass sale_id or transaction_no (e.g. '1505/KSR/2612'). Does not open the cash drawer unless open_drawer is true.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sale_id": { "type": "string", "description": "Sale ID from get_sales" },
                    "transaction_no": { "type": "string", "description": "Receipt number, e.g. '1505/KSR/2612'" },
                    "printer_name": { "type": "string", "description": "Optional printer name override (defaults to configured receipt printer)" },
                    "open_drawer": { "type": "boolean", "description": "Whether to also open the cash drawer (default false)" }
                }
            }
        }),
        json!({
            "name": "correct_sale_hpp",
            "description": "Correct the per-unit HPP (COGS) on one or more line items of a completed sale, and automatically update the matching stock ledger entry and COGS/Inventory accounting journal lines so gross profit and P&L stay accurate. Pass sale_id or transaction_no (e.g. '0712/KSR/2612') and lines with sale_line_id or item_id plus the corrected hpp_value.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sale_id": { "type": "string", "description": "Sale ID from get_sales / get_sale_detail" },
                    "transaction_no": { "type": "string", "description": "Receipt number, e.g. '0712/KSR/2612'" },
                    "lines": {
                        "type": "array",
                        "description": "Line items whose HPP should be corrected",
                        "items": {
                            "type": "object",
                            "properties": {
                                "sale_line_id": { "type": "string", "description": "Specific line ID from get_sale_detail (preferred when an item appears multiple times)" },
                                "item_id": { "type": "string", "description": "Item ID (updates all lines for this item on the sale)" },
                                "hpp_value": { "type": "number", "description": "Corrected HPP per sold unit (in Rupiah, >= 0)" }
                            },
                            "required": ["hpp_value"]
                        }
                    }
                },
                "required": ["lines"]
            }
        }),
        json!({
            "name": "get_sales_summary",
            "description": "Get sales summary (revenue, transaction count, discount, COGS, gross profit) between date_from and date_to (YYYY-MM-DD).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "date_from": { "type": "string" },
                    "date_to": { "type": "string" }
                },
                "required": ["date_from", "date_to"]
            }
        }),
        json!({
            "name": "get_top_selling_items",
            "description": "Get top selling products in a date range.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "date_from": { "type": "string" },
                    "date_to": { "type": "string" },
                    "limit": { "type": "integer", "description": "Optional max items to return (omit or 0 for all)" }
                },
                "required": ["date_from", "date_to"]
            }
        }),
        json!({
            "name": "get_sales_by_payment_method",
            "description": "Get sales breakdown by payment method (cash, qris, transfer, debit, credit).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "date_from": { "type": "string" },
                    "date_to": { "type": "string" }
                },
                "required": ["date_from", "date_to"]
            }
        }),
        json!({
            "name": "get_stock_valuation",
            "description": "Get total inventory stock valuation.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "branch_id": { "type": "string" } }
            }
        }),
        // ─── PROMOS ───────────────────────────────────────────────────
        json!({
            "name": "get_promos",
            "description": "List all active and inactive promotions.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "toggle_promo_active",
            "description": "Enable or disable a promotion by ID.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": { "promo_id": { "type": "string" } },
                "required": ["promo_id"]
            }
        }),
        // ─── ACCOUNTING ───────────────────────────────────────────────
        json!({
            "name": "get_accounts",
            "description": "List Chart of Accounts (COA).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "create_account",
            "description": "Create a new Chart of Accounts ledger account.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "Account code e.g. 5105" },
                    "name": { "type": "string", "description": "Account name" },
                    "account_type": { "type": "string", "enum": ["asset", "liability", "equity", "revenue", "expense"] },
                    "description": { "type": "string" }
                },
                "required": ["code", "name", "account_type"]
            }
        }),
        json!({
            "name": "record_cash_in",
            "description": "Record a cash-in accounting transaction.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "account_id": { "type": "string", "description": "Source revenue/equity account ID" },
                    "cash_account_id": { "type": "string", "description": "Destination cash/bank account ID" },
                    "amount": { "type": "number" },
                    "description": { "type": "string" },
                    "branch_id": { "type": "string" }
                },
                "required": ["account_id", "cash_account_id", "amount", "description"]
            }
        }),
        json!({
            "name": "record_cash_out",
            "description": "Record a cash-out expense transaction.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "account_id": { "type": "string", "description": "Expense account ID" },
                    "cash_account_id": { "type": "string", "description": "Source cash/bank account ID" },
                    "amount": { "type": "number" },
                    "description": { "type": "string" },
                    "branch_id": { "type": "string" }
                },
                "required": ["account_id", "cash_account_id", "amount", "description"]
            }
        }),
        json!({
            "name": "get_profit_loss",
            "description": "Get Profit & Loss (Laba Rugi) report for a date range.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "date_from": { "type": "string" },
                    "date_to": { "type": "string" }
                },
                "required": ["date_from", "date_to"]
            }
        }),
        json!({
            "name": "get_balance_sheet",
            "description": "Get Balance Sheet (Neraca) as of a date.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "as_of_date": { "type": "string", "description": "YYYY-MM-DD" }
                },
                "required": ["as_of_date"]
            }
        }),
        // ─── USERS & WORKSPACES (NON-DESTRUCTIVE ONLY) ────────────────
        json!({
            "name": "get_users",
            "description": "List Kivo user accounts (read-only).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_user",
            "description": "Create a new Kivo user account (cashier, pharmacist, manager, staff). Cannot modify permissions or delete users.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Full display name" },
                    "username": { "type": "string", "description": "Login username" },
                    "password": { "type": "string", "description": "Initial login password" },
                    "role": { "type": "string", "enum": ["cashier", "pharmacist", "manager", "staff", "admin"], "description": "User role" },
                    "workspace_id": { "type": "string", "description": "Optional workspace ID" }
                },
                "required": ["name", "username", "password", "role"]
            }
        }),
        json!({
            "name": "get_workspaces",
            "description": "List available workspaces.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "create_workspace",
            "description": "Create a new Kivo cloud workspace.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Workspace display name" },
                    "code": { "type": "string", "description": "Short unique workspace code" }
                },
                "required": ["name", "code"]
            }
        }),
    ];
    tools.extend(super::mcp_ext::definitions());
    tools.extend(super::agent_reports::tool_definitions());
    tools
}

pub(crate) async fn resolve_or_create_category(name: &str, state: State<'_, AppState>) -> Result<Option<String>, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let cats = crate::commands::masters::get_categories(state.clone()).await?;
    if let Some(found) = cats.iter().find(|c| c.name.eq_ignore_ascii_case(trimmed)) {
        return Ok(Some(found.id.clone()));
    }
    let created = crate::commands::masters::add_category(trimmed.to_string(), None, None, None, state).await?;
    Ok(Some(created.id))
}

pub(crate) async fn resolve_or_create_brand(name: &str, state: State<'_, AppState>) -> Result<Option<String>, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let brands = crate::commands::masters::get_brands(state.clone()).await?;
    if let Some(found) = brands.iter().find(|b| b.name.eq_ignore_ascii_case(trimmed)) {
        return Ok(Some(found.id.clone()));
    }
    let created = crate::commands::masters::add_brand(trimmed.to_string(), state).await?;
    Ok(Some(created.id))
}

pub(crate) async fn resolve_base_unit_id(pool: &SqlitePool, item_id: &str) -> Result<String, String> {
    let unit_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM item_units WHERE item_id = ? ORDER BY is_base DESC, created_at ASC LIMIT 1",
    )
    .bind(item_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;

    unit_id.ok_or_else(|| format!("Item '{}' has no unit configured", item_id))
}

async fn create_single_item_smart(
    ctx: &McpHttpContext,
    args: &Value,
    default_branch: &str,
) -> Result<Value, String> {
    let state = ctx.app_handle.state::<AppState>();
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Item name is required".to_string())?;

    let sku = args
        .get("sku")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let prefix: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(4)
                .collect::<String>()
                .to_uppercase();
            let suffix = &Uuid::new_v4().simple().to_string()[..5].to_uppercase();
            format!("{}-{}", if prefix.is_empty() { "ITM".to_string() } else { prefix }, suffix)
        });

    let barcode = args
        .get("barcode")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let category_id = if let Some(cat_name) = args.get("category_name").and_then(|v| v.as_str()) {
        resolve_or_create_category(cat_name, state.clone()).await?
    } else {
        args.get("category_id").and_then(|v| v.as_str()).map(|s| s.to_string())
    };

    let brand_id = if let Some(brand_name) = args.get("brand_name").and_then(|v| v.as_str()) {
        resolve_or_create_brand(brand_name, state.clone()).await?
    } else {
        args.get("brand_id").and_then(|v| v.as_str()).map(|s| s.to_string())
    };

    let cost_price = args.get("cost_price").and_then(|v| v.as_f64());
    let min_stock = args.get("min_stock").and_then(|v| v.as_f64()).unwrap_or(5.0);
    let rack_location = args.get("rack_location").and_then(|v| v.as_str()).map(|s| s.to_string());
    let generic_name = args.get("generic_name").and_then(|v| v.as_str()).map(|s| s.to_string());
    let notes = args.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string());

    let item = crate::commands::items::add_item(
        sku,
        barcode.clone(),
        name,
        generic_name,
        category_id,
        brand_id,
        "avg".to_string(),
        min_stock,
        0,
        0,
        cost_price,
        rack_location,
        None,
        notes,
        state.clone(),
    )
    .await?;

    let unit_name = args
        .get("unit_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Pcs".to_string());

    let unit = crate::commands::items::add_item_unit(
        item.id.clone(),
        unit_name,
        1.0,
        1,
        barcode,
        state.clone(),
    )
    .await?;

    let mut saved_price: Option<f64> = None;
    if let Some(price) = args.get("price").and_then(|v| v.as_f64()) {
        if price >= 0.0 {
            crate::commands::items::set_item_price(
                item.id.clone(),
                unit.id.clone(),
                "regular".to_string(),
                price,
                state.clone(),
            )
            .await?;
            saved_price = Some(price);
        }
    }

    let mut saved_wholesale: Option<f64> = None;
    if let Some(wp) = args.get("wholesale_price").and_then(|v| v.as_f64()) {
        if wp > 0.0 {
            crate::commands::items::update_item_wholesale_price(item.id.clone(), wp, state.clone()).await?;
            saved_wholesale = Some(wp);
        }
    }

    if let Some(init_stock) = args.get("initial_stock").and_then(|v| v.as_f64()) {
        if init_stock > 0.0 {
            let branch = args
                .get("branch_id")
                .and_then(|v| v.as_str())
                .unwrap_or(default_branch)
                .to_string();
            crate::commands::inventory::set_initial_stock(
                item.id.clone(),
                unit.id.clone(),
                branch,
                init_stock,
                cost_price,
                Some("Initial stock via MCP".to_string()),
                state.clone(),
            )
            .await?;
        }
    }

    Ok(json!({
        "id": item.id,
        "sku": item.sku,
        "name": item.name,
        "barcode": item.barcode,
        "base_unit_id": unit.id,
        "unit_name": unit.unit_name,
        "price": saved_price,
        "cost_price": cost_price,
        "wholesale_price": saved_wholesale
    }))
}

/// Item columns accepted by `search_items.fields` (`image_blob` is never returned).
const ITEM_FIELDS: [&str; 26] = [
    "id", "sku", "barcode", "name", "generic_name", "category_id", "category_name", "brand_id",
    "hpp_method", "min_stock", "has_expiry", "requires_prescription", "notes", "is_active",
    "created_at", "updated_at", "cost_price", "rack_location", "item_type", "wholesale_price",
    "price", "base_unit_id", "base_unit_name", "avg_hpp", "current_stock", "price_tiers",
];

async fn named_id(pool: &SqlitePool, table: &str, name: &str) -> Result<String, String> {
    let sql = format!("SELECT id FROM {} WHERE UPPER(name) = UPPER(?) LIMIT 1", table);
    sqlx::query_scalar::<_, String>(&sql)
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("'{}' not found in {}", name, table))
}

async fn search_items_tool(ctx: &McpHttpContext, args: &Value) -> Result<Value, String> {
    let search = args.get("search").and_then(|v| v.as_str()).map(|s| s.to_string());
    let page = args.get("page").and_then(|v| v.as_i64()).unwrap_or(1).max(1);
    let per_page = args.get("per_page").and_then(|v| v.as_i64()).unwrap_or(0).max(0);

    let fields: Option<Vec<String>> = match args.get("fields") {
        Some(Value::Array(a)) if !a.is_empty() => {
            let mut out = Vec::new();
            for f in a {
                let f = f.as_str().ok_or("fields must be strings")?;
                if !ITEM_FIELDS.contains(&f) {
                    return Err(format!("unknown field '{}'. Allowed: {}", f, ITEM_FIELDS.join(", ")));
                }
                out.push(f.to_string());
            }
            Some(out)
        }
        _ => None,
    };

    let named = |key: &str| args.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(|s| s.to_string());
    let category_id = match named("category_name") {
        Some(n) => Some(named_id(&ctx.pool, "categories", &n).await?),
        None => None,
    };
    let brand_id = match named("brand_name") {
        Some(n) => Some(named_id(&ctx.pool, "brands", &n).await?),
        None => None,
    };
    let active_only = !args.get("include_inactive").and_then(|v| v.as_bool()).unwrap_or(false);

    let res = crate::commands::items::get_items_page(
        &ctx.pool,
        search,
        category_id,
        brand_id,
        active_only,
        page,
        per_page,
        args.get("sort_by").and_then(|v| v.as_str()).map(|s| s.to_string()),
        args.get("sort_order").and_then(|v| v.as_str()).map(|s| s.to_string()),
        false,
    )
    .await?;

    let total = res.total;
    let mut v = serde_json::to_value(&res).unwrap_or_default();
    if let Some(items) = v.get_mut("items").and_then(|i| i.as_array_mut()) {
        for item in items.iter_mut() {
            if let Some(obj) = item.as_object_mut() {
                obj.remove("image_blob");
                if let Some(keep) = &fields {
                    obj.retain(|k, _| keep.iter().any(|f| f == k));
                }
            }
        }
    }
    v["total_pages"] = json!(if per_page <= 0 { 1 } else { (total + per_page - 1) / per_page });
    Ok(v)
}

/// The report tools, which also need to know who is asking.
fn report_tool(ctx: &McpHttpContext, bearer: &str, name: &str, args: &Value) -> Result<Value, String> {
    let (provider, reporter) = super::agent_approval::who(bearer);
    let caller = super::agent_reports::Caller {
        provider,
        reporter,
        failures: super::agent_reports::recent_failures(bearer),
        can_send: super::report_delivery::configured(),
    };
    let folder = super::agent::ai_dir(&ctx.app_handle, "reports")?;
    super::agent_reports::run_tool(&folder, name, args, &caller)
}

async fn execute_mcp_tool(ctx: &McpHttpContext, name: &str, args: &Value) -> Result<Value, String> {
    let state = ctx.app_handle.state::<AppState>();
    let branch_id = args
        .get("branch_id")
        .and_then(|v| v.as_str())
        .unwrap_or("branch_001")
        .to_string();

    if let Some(result) =
        super::mcp_ext::execute(&ctx.pool, &ctx.app_handle, name, args, &branch_id).await
    {
        return result;
    }

    match name {
        "search_items" => search_items_tool(ctx, args).await,
        "get_item_detail" => {
            let id = args.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?;
            let res = crate::commands::items::get_item(id.to_string(), state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_item" => create_single_item_smart(ctx, args, &branch_id).await,
        "bulk_add_items" => {
            let arr = args
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or("items array is required")?;
            let mut created = Vec::new();
            let mut errors = Vec::new();
            for (idx, entry) in arr.iter().enumerate() {
                match create_single_item_smart(ctx, entry, &branch_id).await {
                    Ok(item) => created.push(item),
                    Err(e) => errors.push(json!({ "index": idx, "error": e })),
                }
            }
            Ok(json!({
                "created_count": created.len(),
                "error_count": errors.len(),
                "created": created,
                "errors": errors
            }))
        }
        "update_item" => super::mcp_ext::update_one_item(&ctx.pool, &ctx.app_handle, args).await,
        "delete_item" => {
            let item_id = args.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?.to_string();
            crate::commands::items::delete_item(item_id.clone(), state).await?;
            Ok(json!({ "deleted": true, "item_id": item_id }))
        }
        "get_stock_overview" => {
            let res = crate::commands::inventory::get_stock_overview(branch_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_low_stock_alerts" => {
            let res = crate::commands::inventory::get_low_stock_alerts(branch_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_expiring_items" => {
            let days = args.get("days").and_then(|v| v.as_i64()).unwrap_or(90);
            let res = crate::commands::reports::get_expiring_items(branch_id, days, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "adjust_stock" => {
            let item_id = args.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?.to_string();
            let unit_id = match args.get("unit_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                Some(u) => u.to_string(),
                None => resolve_base_unit_id(&ctx.pool, &item_id).await?,
            };
            let qty = args.get("qty").and_then(|v| v.as_f64()).ok_or("qty is required")?;
            let direction = args.get("direction").and_then(|v| v.as_str()).ok_or("direction is required")?.to_string();
            let notes = args.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string());
            let res = crate::commands::inventory::adjust_stock(
                item_id, unit_id, branch_id, qty, direction, notes, Some("mcp".to_string()), state,
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "bulk_stock_opname" => {
            let arr = args.get("items").and_then(|v| v.as_array()).ok_or("items array is required")?;
            let notes = args.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string()).or_else(|| Some("MCP Bulk Opname".to_string()));
            let opname_id = crate::commands::inventory::create_opname_session(
                branch_id,
                Some("mcp".to_string()),
                notes,
                state.clone(),
            )
            .await?;

            let mut lines = Vec::new();
            for entry in arr {
                let item_id = entry.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?.to_string();
                let unit_id = match entry.get("unit_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    Some(u) => u.to_string(),
                    None => resolve_base_unit_id(&ctx.pool, &item_id).await?,
                };
                let actual_qty = entry.get("actual_qty").and_then(|v| v.as_f64()).ok_or("actual_qty is required")?;
                let line_notes = entry.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string());
                lines.push(crate::commands::inventory::OpnameLineInput {
                    item_id,
                    unit_id,
                    actual_qty,
                    notes: line_notes,
                });
            }
            let count = lines.len();
            crate::commands::inventory::submit_opname_lines(opname_id.clone(), lines, state.clone()).await?;
            crate::commands::inventory::finalize_opname(opname_id.clone(), state).await?;
            Ok(json!({ "opname_id": opname_id, "items_updated": count, "status": "finalized" }))
        }
        "get_categories" => {
            let res = crate::commands::masters::get_categories(state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_category" => {
            let cname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let parent_id = args.get("parent_id").and_then(|v| v.as_str()).map(|s| s.to_string());
            let res = crate::commands::masters::add_category(cname, None, None, parent_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_brands" => {
            let res = crate::commands::masters::get_brands(state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_brand" => {
            let bname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let res = crate::commands::masters::add_brand(bname, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_suppliers" => {
            let res = crate::commands::suppliers::get_suppliers(None, true, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_supplier" => {
            let sname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let res = crate::commands::suppliers::add_supplier(
                sname,
                args.get("contact_person").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("phone").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("email").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("address").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("payment_terms").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string()),
                state,
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_purchase_orders" => {
            let res = crate::commands::purchasing::get_purchase_orders(branch_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "receive_goods_direct" => {
            let supplier_id = args.get("supplier_id").and_then(|v| v.as_str()).ok_or("supplier_id is required")?.to_string();
            let invoice_no = args.get("invoice_no").and_then(|v| v.as_str()).map(|s| s.to_string());
            let raw_lines = args.get("lines").and_then(|v| v.as_array()).ok_or("lines array is required")?;
            let mut lines = Vec::new();
            for entry in raw_lines {
                let item_id = entry.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?.to_string();
                let unit_id = match entry.get("unit_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    Some(u) => u.to_string(),
                    None => resolve_base_unit_id(&ctx.pool, &item_id).await?,
                };
                lines.push(crate::db::models::purchasing::ReceiveLineInput {
                    po_line_id: None,
                    item_id,
                    unit_id,
                    qty_received: entry.get("qty").and_then(|v| v.as_f64()).ok_or("qty is required")?,
                    price_per_unit: entry.get("unit_cost").and_then(|v| v.as_f64()).ok_or("unit_cost is required")?,
                    batch_no: entry.get("batch_no").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    expiry_date: entry.get("expiry_date").and_then(|v| v.as_str()).map(|s| s.to_string()),
                });
            }
            let purchase_id = crate::commands::purchasing::receive_goods_direct(
                branch_id, supplier_id, invoice_no, lines, state,
            )
            .await?;
            Ok(json!({ "purchase_id": purchase_id, "status": "received" }))
        }
        "get_customers" => {
            let res = crate::commands::customers::get_customers(None, None, true, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_customer" => {
            let cname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let tier = args.get("customer_tier").and_then(|v| v.as_str()).unwrap_or("regular").to_string();
            let res = crate::commands::customers::add_customer(
                cname,
                args.get("phone").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("email").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("address").and_then(|v| v.as_str()).map(|s| s.to_string()),
                args.get("region").and_then(|v| v.as_str()).map(|s| s.to_string()),
                tier,
                args.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string()),
                None,
                state,
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_health_records" => {
            let cid = args.get("customer_id").and_then(|v| v.as_str()).ok_or("customer_id is required")?;
            let res = crate::commands::health::get_health_records_pool(&ctx.pool, cid).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "save_health_record" => {
            let input: crate::commands::health::HealthRecordInput =
                serde_json::from_value(args.clone()).map_err(|e| format!("Invalid health record input: {}", e))?;
            let res = crate::commands::health::save_health_record_pool(&ctx.pool, input).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "delete_sale" => {
            let sale_id = args.get("sale_id").and_then(|v| v.as_str()).ok_or("sale_id is required")?.to_string();
            let no: Option<String> = sqlx::query_scalar("SELECT transaction_no FROM sales WHERE id = ?")
                .bind(&sale_id)
                .fetch_optional(&ctx.pool)
                .await
                .map_err(|e| e.to_string())?;
            let no = no.ok_or("Transaksi tidak ditemukan. Ambil sale_id dari get_sales.")?;
            crate::commands::sales::delete_sale(sale_id.clone(), state).await?;
            Ok(json!({ "deleted": true, "sale_id": sale_id, "transaction_no": no }))
        }
        "get_sales" => {
            let mut sales = crate::commands::sales::get_sales(branch_id, None, state).await?;
            if let Some(limit) = args.get("limit").and_then(|v| v.as_i64()).filter(|&n| n > 0) {
                sales.truncate(limit as usize);
            }
            Ok(serde_json::to_value(sales).unwrap_or_default())
        }
        "get_sale_detail" => {
            let sale_id = crate::commands::sales::resolve_sale_id(
                &ctx.pool,
                args.get("sale_id").and_then(|v| v.as_str()),
                args.get("transaction_no").and_then(|v| v.as_str()),
            )
            .await?;
            let detail = crate::commands::sales::get_sale_detail_pool(&ctx.pool, &sale_id).await?;
            Ok(serde_json::to_value(detail).unwrap_or_default())
        }
        "reprint_receipt" => {
            crate::commands::receipt::reprint_receipt_pool(
                &ctx.pool,
                args.get("sale_id").and_then(|v| v.as_str()),
                args.get("transaction_no").and_then(|v| v.as_str()),
                args.get("printer_name").and_then(|v| v.as_str()),
                args.get("open_drawer").and_then(|v| v.as_bool()).unwrap_or(false),
            )
            .await
        }
        "correct_sale_hpp" => {
            let lines_val = args.get("lines").ok_or("lines array is required")?;
            let lines: Vec<crate::commands::sales::CorrectSaleHppLine> =
                serde_json::from_value(lines_val.clone()).map_err(|e| format!("Invalid lines: {}", e))?;
            crate::commands::sales::correct_sale_hpp_pool(
                &ctx.pool,
                args.get("sale_id").and_then(|v| v.as_str()),
                args.get("transaction_no").and_then(|v| v.as_str()),
                lines,
            )
            .await
        }
        "get_sales_summary" => {
            let df = args.get("date_from").and_then(|v| v.as_str()).ok_or("date_from is required")?.to_string();
            let dt = args.get("date_to").and_then(|v| v.as_str()).ok_or("date_to is required")?.to_string();
            let res = crate::commands::reports::get_sales_summary(branch_id, df, dt, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_top_selling_items" => {
            let df = args.get("date_from").and_then(|v| v.as_str()).ok_or("date_from is required")?.to_string();
            let dt = args.get("date_to").and_then(|v| v.as_str()).ok_or("date_to is required")?.to_string();
            // SQLite treats LIMIT -1 as unlimited.
            let limit = args.get("limit").and_then(|v| v.as_i64()).filter(|&n| n > 0).unwrap_or(-1);
            let res = crate::commands::reports::get_top_selling_items(branch_id, df, dt, limit, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_sales_by_payment_method" => {
            let df = args.get("date_from").and_then(|v| v.as_str()).ok_or("date_from is required")?.to_string();
            let dt = args.get("date_to").and_then(|v| v.as_str()).ok_or("date_to is required")?.to_string();
            let res = crate::commands::reports::get_sales_by_payment_method(branch_id, df, dt, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_stock_valuation" => {
            let res = crate::commands::reports::get_stock_valuation(branch_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_promos" => {
            let res = crate::commands::promos::get_promos(false, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "toggle_promo_active" => {
            let pid = args.get("promo_id").and_then(|v| v.as_str()).ok_or("promo_id is required")?.to_string();
            crate::commands::promos::toggle_promo_active(pid.clone(), state).await?;
            Ok(json!({ "promo_id": pid, "toggled": true }))
        }
        "get_accounts" => {
            let res = crate::commands::accounting::get_accounts(state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "create_account" => {
            let code = args.get("code").and_then(|v| v.as_str()).ok_or("code is required")?.to_string();
            let aname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let acc_type = args
                .get("account_type")
                .or_else(|| args.get("type"))
                .and_then(|v| v.as_str())
                .ok_or("account_type is required")?
                .to_string();
            let normal_balance = args
                .get("normal_balance")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    if acc_type == "asset" || acc_type == "expense" {
                        "debit".to_string()
                    } else {
                        "credit".to_string()
                    }
                });
            let input = crate::db::models::accounting::CreateAccountInput {
                code,
                name: aname,
                r#type: acc_type,
                parent_id: args.get("parent_id").and_then(|v| v.as_str()).map(|s| s.to_string()),
                normal_balance,
            };
            let res = crate::commands::accounting::create_account(input, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "record_cash_in" => {
            let account_id = args.get("account_id").and_then(|v| v.as_str()).ok_or("account_id is required")?.to_string();
            let cash_account_id = args.get("cash_account_id").and_then(|v| v.as_str()).ok_or("cash_account_id is required")?.to_string();
            let amount = args.get("amount").and_then(|v| v.as_f64()).ok_or("amount is required")?;
            let description = args.get("description").and_then(|v| v.as_str()).ok_or("description is required")?.to_string();
            let res = crate::commands::accounting::cash_in(account_id, cash_account_id, amount, description, Some(branch_id), state).await?;
            Ok(json!({ "journal_id": res, "status": "recorded" }))
        }
        "record_cash_out" => {
            let account_id = args.get("account_id").and_then(|v| v.as_str()).ok_or("account_id is required")?.to_string();
            let cash_account_id = args.get("cash_account_id").and_then(|v| v.as_str()).ok_or("cash_account_id is required")?.to_string();
            let amount = args.get("amount").and_then(|v| v.as_f64()).ok_or("amount is required")?;
            let description = args.get("description").and_then(|v| v.as_str()).ok_or("description is required")?.to_string();
            let res = crate::commands::accounting::cash_out(account_id, cash_account_id, amount, description, Some(branch_id), state).await?;
            Ok(json!({ "journal_id": res, "status": "recorded" }))
        }
        "get_profit_loss" => {
            let df = args.get("date_from").and_then(|v| v.as_str()).ok_or("date_from is required")?.to_string();
            let dt = args.get("date_to").and_then(|v| v.as_str()).ok_or("date_to is required")?.to_string();
            let res = crate::commands::accounting::get_profit_loss(df, dt, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_balance_sheet" => {
            let as_of = args.get("as_of_date").and_then(|v| v.as_str()).ok_or("as_of_date is required")?.to_string();
            let res = crate::commands::accounting::get_balance_sheet(as_of, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_users" => {
            let res = crate::commands::auth::get_users(state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "add_user" => {
            let uname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let username = args.get("username").and_then(|v| v.as_str()).ok_or("username is required")?.to_string();
            let password = args.get("password").and_then(|v| v.as_str()).ok_or("password is required")?.to_string();
            let role = args.get("role").and_then(|v| v.as_str()).unwrap_or("cashier").to_string();
            if role == "owner" || role == "sysadmin" {
                return Err("Cannot create owner or sysadmin accounts via MCP.".to_string());
            }
            let workspace_id = args.get("workspace_id").and_then(|v| v.as_str()).map(|s| s.to_string());
            let res = crate::commands::auth::create_user(uname, username, password, role, workspace_id, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_workspaces" => {
            let res = crate::commands::sync::get_available_workspaces(state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "create_workspace" => {
            let wname = args.get("name").and_then(|v| v.as_str()).ok_or("name is required")?.to_string();
            let code = args.get("code").and_then(|v| v.as_str()).ok_or("code is required")?.to_string();
            let res = crate::commands::sync::create_workspace(wname, code, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        _ => Err(format!("Unknown MCP tool: {}", name)),
    }
}

// ─── TAURI COMMANDS FOR SETTINGS UI ───────────────────────────────────────────

#[tauri::command]
pub async fn get_mcp_status(state: State<'_, AppState>) -> Result<McpStatus, String> {
    let enabled = is_mcp_enabled_in_db(&state.db_pool).await;
    let token = ensure_mcp_token(&state.db_pool).await;
    let rt = MCP_RUNTIME.read().await;
    let port = rt.port;
    Ok(McpStatus {
        running: rt.running,
        enabled,
        port,
        url: format!("http://127.0.0.1:{}/mcp", port),
        token,
        tool_count: mcp_tool_definitions().len(),
        last_call_at: rt.last_call_at.clone(),
        total_calls: rt.total_calls,
        error: rt.error.clone(),
    })
}

#[tauri::command]
pub async fn set_mcp_enabled(
    enabled: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<McpStatus, String> {
    let val = if enabled { "true" } else { "false" };
    sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES ('mcp_enabled', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(val)
    .execute(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    if enabled {
        start_mcp_server(state.db_pool.clone(), app, DEFAULT_MCP_PORT).await;
    } else {
        stop_mcp_server().await;
    }

    get_mcp_status(state).await
}

#[tauri::command]
pub async fn regenerate_mcp_token(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let new_token = format!("kivo_mcp_{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES ('mcp_api_token', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(&new_token)
    .execute(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    let url = {
        let mut rt = MCP_RUNTIME.write().await;
        rt.token = new_token.clone();
        format!("http://127.0.0.1:{}/mcp", rt.port)
    };
    super::agent::heal_agy_global_mcp(&app, &url, &new_token);
    Ok(new_token)
}

#[tauri::command]
pub async fn list_mcp_tools() -> Result<Vec<Value>, String> {
    Ok(mcp_tool_definitions())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_taken_port_falls_back_to_a_free_one_and_reports_when_none_is_left() {
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = blocker.local_addr().unwrap().port();
        let wait = std::time::Duration::from_millis(1);

        let (_listener, got) = bind_with_fallback(taken, 3, wait, 47900..47910).await.unwrap();
        assert_ne!(got, taken);
        assert!((47900..47910).contains(&got));

        let (_free, same) = bind_with_fallback(47921, 2, wait, 47900..47910).await.unwrap();
        assert_eq!(same, 47921);

        let none = bind_with_fallback(taken, 2, wait, taken..taken).await;
        assert!(none.err().unwrap().contains("dipakai program lain"));
    }

    #[test]
    fn a_list_result_is_sent_as_text_only_and_an_object_keeps_its_structure() {
        let list = tool_result_body(json!([{ "id": "1", "name": "Obat" }]));
        assert!(list.get("structuredContent").is_none());
        assert_eq!(list["isError"], false);
        assert!(list["content"][0]["text"].as_str().unwrap().starts_with("[{"));
        assert!(tool_result_body(json!([])).get("structuredContent").is_none());

        let object = tool_result_body(json!({ "count": 2 }));
        assert_eq!(object["structuredContent"]["count"], 2);

        let big = tool_result_body(json!({ "rows": "x".repeat(40 * 1024) }));
        assert!(big.get("structuredContent").is_none());
    }

    #[test]
    fn a_long_answer_is_never_truncated() {
        let rows: Vec<Value> = (0..500).map(|i| json!({ "id": i, "name": "x".repeat(50) })).collect();
        let body = tool_result_body(json!({ "items": rows, "total": 500 }));
        let text = body["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["items"].as_array().unwrap().len(), 500);
        assert!(parsed.get("truncated").is_none());
        assert_eq!(parsed["total"], 500);
    }

    #[test]
    fn read_only_access_never_includes_a_write_tool() {
        for tool in mcp_tool_definitions() {
            let name = tool["name"].as_str().unwrap();
            assert!(!(is_read_only_tool(name) && is_write_tool(name)), "{} writes", name);
        }
    }

    #[test]
    fn mcp_tool_catalog_excludes_blocked_admin_controls() {
        let tools = mcp_tool_definitions();
        assert!(tools.len() >= 30, "expected full Kivo operational tool catalog");
        for tool in &tools {
            let name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
            assert!(!name.is_empty());
            assert!(
                !is_blocked_admin_tool(name),
                "blocked admin tool '{}' must never be exposed in MCP tools/list",
                name
            );
        }
        assert!(is_blocked_admin_tool("reset_db_specific"));
        assert!(is_blocked_admin_tool("update_role_default_permissions"));
        assert!(is_blocked_admin_tool("delete_user"));
        assert!(is_blocked_admin_tool("set_cloud_config"));
    }

    #[test]
    fn bearer_auth_validates_exact_token() {
        let mut headers = HeaderMap::new();
        assert!(!check_bearer_auth(&headers, "kivo_mcp_secret"));

        headers.insert("authorization", "Bearer wrong_token".parse().unwrap());
        assert!(!check_bearer_auth(&headers, "kivo_mcp_secret"));

        headers.insert("authorization", "Bearer kivo_mcp_secret".parse().unwrap());
        assert!(check_bearer_auth(&headers, "kivo_mcp_secret"));
        assert!(!check_bearer_auth(&headers, ""));
    }
}
