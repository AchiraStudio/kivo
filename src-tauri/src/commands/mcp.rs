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
/// Business rules for AI clients (currency, HPP vs cost price, update limits, bulk workflow ...).
/// Sent in the `initialize` response and also served as the `kivo://docs/instructions` resource.
const MCP_INSTRUCTIONS: &str = include_str!("mcp_instructions.md");
const INSTRUCTIONS_URI: &str = "kivo://docs/instructions";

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
}

struct McpRuntimeState {
    running: bool,
    port: u16,
    token: String,
    last_call_at: Option<String>,
    total_calls: u64,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

lazy_static! {
    static ref MCP_RUNTIME: Arc<RwLock<McpRuntimeState>> = Arc::new(RwLock::new(McpRuntimeState {
        running: false,
        port: DEFAULT_MCP_PORT,
        token: String::new(),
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
    "delete_sale",
    "delete_account",
];

pub fn is_blocked_admin_tool(name: &str) -> bool {
    BLOCKED_ADMIN_TOOLS.contains(&name)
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

    let addr = format!("127.0.0.1:{}", port);
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            {
                let mut rt = MCP_RUNTIME.write().await;
                rt.running = true;
                rt.port = port;
                rt.token = token;
                rt.shutdown_tx = Some(tx);
            }
            println!("🔌 [MCP] Kivo MCP server auto-started on http://{}/mcp", addr);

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
            eprintln!("⚠️ [MCP] Could not bind {}: {}", addr, e);
            let mut rt = MCP_RUNTIME.write().await;
            rt.running = false;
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
    let expected_token = {
        let rt = MCP_RUNTIME.read().await;
        rt.token.clone()
    };

    if !check_bearer_auth(&headers, &expected_token) {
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
                "instructions": MCP_INSTRUCTIONS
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
                }
            }),
        ),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => rpc_ok(id, json!({ "tools": mcp_tool_definitions() })),
        "resources/list" => rpc_ok(id, json!({ "resources": mcp_resource_definitions() })),
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri == INSTRUCTIONS_URI {
                return rpc_ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "text/markdown",
                            "text": MCP_INSTRUCTIONS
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

            {
                let mut rt = MCP_RUNTIME.write().await;
                rt.total_calls += 1;
                rt.last_call_at = Some(chrono::Utc::now().to_rfc3339());
            }

            let is_write = is_write_tool(tool_name);
            match execute_mcp_tool(&ctx, tool_name, &args).await {
                Ok(result) => {
                    if is_write {
                        let _ = ctx.app_handle.emit("kivo:sync", json!({ "source": "mcp", "tool": tool_name }));
                    }
                    let text = serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
                    rpc_ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": result,
                            "isError": false
                        }),
                    )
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
    matches!(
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
            | "create_promo"
            | "toggle_promo_active"
            | "create_account"
            | "create_manual_journal"
            | "record_cash_in"
            | "record_cash_out"
            | "add_user"
            | "create_workspace"
            | "bulk_update_items"
            | "update_category"
            | "delete_category"
            | "update_brand"
            | "delete_brand"
            | "set_supplier_active"
            | "set_customer_active"
            | "update_account"
            | "update_purchase_order"
            | "cancel_purchase_order"
            | "update_promo"
            | "delete_promo"
    )
}

fn mcp_resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": INSTRUCTIONS_URI,
            "name": "Kivo MCP usage instructions",
            "description": "Business rules for AI agents: currency, cost_price vs avg_hpp, price/unit/tier model, update_item limits, bulk update workflow.",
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

    vec![
        // ─── INVENTORY & ITEMS ────────────────────────────────────────
        json!({
            "name": "search_items",
            "description": "Search/list products by name, SKU, barcode or generic name (empty search = list all). Returns item IDs, base_unit_id, price, wholesale_price, cost_price, avg_hpp, current_stock and price_tiers (always an array). image_blob is never returned. For big listings (price or stock checks) pass compact=true or fields=[...] — payload and latency drop a lot.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "search": { "type": "string", "description": "Search query (name, SKU, barcode or generic name)" },
                    "category_name": { "type": "string", "description": "Only items in this category (case-insensitive name)" },
                    "brand_name": { "type": "string", "description": "Only items of this brand (case-insensitive name)" },
                    "sort_by": { "type": "string", "enum": ["name", "sku", "price", "category"], "description": "Sort column (default name)" },
                    "sort_order": { "type": "string", "enum": ["asc", "desc"], "description": "Default asc" },
                    "include_inactive": { "type": "boolean", "description": "Include deactivated items (default false)" },
                    "page": { "type": "integer", "description": "Page number (default 1)" },
                    "per_page": { "type": "integer", "description": "Results per page (default 25, max 100)" },
                    "compact": { "type": "boolean", "description": "Slim rows: id, sku, name, barcode, category_name, base_unit_id, base_unit_name, price, wholesale_price, cost_price, avg_hpp, current_stock, min_stock" },
                    "fields": { "type": "array", "items": { "type": "string" }, "description": "Exact list of item fields to return (overrides compact), e.g. [\"id\",\"sku\",\"name\",\"price\",\"current_stock\"]" }
                }
            }
        }),
        json!({
            "name": "get_item_detail",
            "description": "Get full details of a single item including units, per-unit/per-tier prices, quantity price_tiers (array, same shape as search_items), active batches and stock. image_blob is never returned.",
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
            "description": "Update one item. Scalar fields (name, SKU, barcode, category, brand, retail/wholesale/cost price, rack, min_stock, notes) plus multi-unit pricing: `units` (add/edit units), `unit_prices` (price per unit x customer tier) and `price_tiers` (quantity price breaks, replaces the whole list). Does not change stock (use adjust_stock / bulk_stock_opname). Returns the updated item detail. See kivo://docs/instructions.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": item_update_props(),
                "required": ["item_id"]
            }
        }),
        json!({
            "name": "bulk_update_items",
            "description": "Update many items in one call. Mode 1: `updates` = [{item_id, ...update_item fields}] (applied one by one, per-entry errors reported). Mode 2: `filter` (item_ids / search / category_name / brand_name / all) + `adjust` (fields, multiplier, add, round_to) scales prices or costs by a rule, atomically in one transaction. ALWAYS run with dry_run=true first and show the preview to the user.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dry_run": { "type": "boolean", "description": "Preview only: compute and report changes, persist nothing (default false)" },
                    "updates": {
                        "type": "array",
                        "description": "Mode 1: explicit per-item updates (max 2000)",
                        "items": {
                            "type": "object",
                            "properties": item_update_props(),
                            "required": ["item_id"]
                        }
                    },
                    "filter": {
                        "type": "object",
                        "description": "Mode 2: which active items to change. One of item_ids/search/category_name/brand_name or all=true is required.",
                        "properties": {
                            "item_ids": { "type": "array", "items": { "type": "string" } },
                            "search": { "type": "string", "description": "Name/SKU/barcode/generic name contains" },
                            "category_name": { "type": "string" },
                            "brand_name": { "type": "string" },
                            "all": { "type": "boolean", "description": "Explicitly target every active item" }
                        }
                    },
                    "adjust": {
                        "type": "object",
                        "description": "Mode 2: new = old * multiplier + add, then rounded. Values that are 0/unset are skipped.",
                        "properties": {
                            "fields": {
                                "type": "array",
                                "items": { "type": "string", "enum": ["price", "wholesale_price", "cost_price", "unit_prices", "price_tiers"] },
                                "description": "What to scale (default [\"price\"]). price = base-unit regular price; unit_prices = every item_prices row (all units and customer tiers, includes price); price_tiers = quantity price breaks."
                            },
                            "multiplier": { "type": "number", "description": "e.g. 1.1 for +10%" },
                            "add": { "type": "number", "description": "Rupiah added after the multiplier (may be negative)" },
                            "round_to": { "type": "number", "description": "Round to the nearest multiple (e.g. 100 or 500). Default: 2 decimals." }
                        }
                    },
                    "preview_limit": { "type": "integer", "description": "How many sample rows to return in mode 2 (default 20, max 200)" }
                }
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
            "name": "get_sales",
            "description": "Get recent sales transactions.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string" },
                    "limit": { "type": "integer", "description": "Max transactions to return (default 20)" }
                }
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
                    "limit": { "type": "integer" }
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
        // ─── MASTER DATA: UPDATE / DELETE ─────────────────────────────
        json!({
            "name": "update_category",
            "description": "Rename or edit a category (name, description, color, parent_id). Only the fields you pass change.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category_id": { "type": "string" },
                    "name": { "type": "string" },
                    "description": { "type": "string", "description": "Empty string clears it" },
                    "color": { "type": "string", "description": "Empty string clears it" },
                    "parent_id": { "type": "string", "description": "New parent category ID; empty string makes it top-level" }
                },
                "required": ["category_id"]
            }
        }),
        json!({
            "name": "delete_category",
            "description": "Delete a category. Refused while any item still uses it or it has sub-categories; re-assign those first.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "category_id": { "type": "string" } },
                "required": ["category_id"]
            }
        }),
        json!({
            "name": "update_brand",
            "description": "Rename a brand.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "brand_id": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["brand_id", "name"]
            }
        }),
        json!({
            "name": "delete_brand",
            "description": "Delete a brand. Refused while any item still uses it; re-assign those first.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "brand_id": { "type": "string" } },
                "required": ["brand_id"]
            }
        }),
        json!({
            "name": "update_supplier",
            "description": "Edit a supplier. Only the fields you pass change (empty string clears an optional field).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "supplier_id": { "type": "string" },
                    "name": { "type": "string" },
                    "contact_person": { "type": "string" },
                    "phone": { "type": "string" },
                    "email": { "type": "string" },
                    "address": { "type": "string" },
                    "payment_terms": { "type": "string" },
                    "notes": { "type": "string" }
                },
                "required": ["supplier_id"]
            }
        }),
        json!({
            "name": "set_supplier_active",
            "description": "Archive (active=false) or restore (active=true) a supplier. Suppliers are never hard-deleted.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "supplier_id": { "type": "string" },
                    "active": { "type": "boolean" }
                },
                "required": ["supplier_id", "active"]
            }
        }),
        json!({
            "name": "update_customer",
            "description": "Edit a customer/member. Only the fields you pass change (empty string clears an optional field).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "customer_id": { "type": "string" },
                    "name": { "type": "string" },
                    "phone": { "type": "string" },
                    "email": { "type": "string" },
                    "address": { "type": "string" },
                    "region": { "type": "string" },
                    "customer_tier": { "type": "string", "enum": ["regular", "member", "vip"] },
                    "notes": { "type": "string" },
                    "membership_expiry": { "type": "string", "description": "YYYY-MM-DD" }
                },
                "required": ["customer_id"]
            }
        }),
        json!({
            "name": "set_customer_active",
            "description": "Archive (active=false) or restore (active=true) a customer. Customers are never hard-deleted.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "customer_id": { "type": "string" },
                    "active": { "type": "boolean" }
                },
                "required": ["customer_id", "active"]
            }
        }),
        json!({
            "name": "update_account",
            "description": "Edit a Chart of Accounts ledger account (code, name, account_type, parent_id, normal_balance). System accounts cannot change type or normal balance. Accounts cannot be deleted over MCP.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "account_id": { "type": "string" },
                    "code": { "type": "string" },
                    "name": { "type": "string" },
                    "account_type": { "type": "string", "enum": ["asset", "liability", "equity", "revenue", "expense"] },
                    "parent_id": { "type": "string", "description": "Empty string clears it" },
                    "normal_balance": { "type": "string", "enum": ["debit", "credit"] }
                },
                "required": ["account_id"]
            }
        }),
        json!({
            "name": "get_promo_detail",
            "description": "Get one promotion with its BOGO rules, quantity tiers and bundle items.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "promo_id": { "type": "string" } },
                "required": ["promo_id"]
            }
        }),
        json!({
            "name": "update_promo",
            "description": "Edit an existing promotion. Pass only the fields to change (name, description, discount_percent, discount_value, min_qty, member_only, member_tier, start_date, end_date, max_discount_amount, priority, stack_rule, applies_to, promo_type, category_id, item_id, bogo_rules, tiers, bundle_items); the rest is kept. Same validation as the Kivo UI.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "promo_id": { "type": "string" },
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "promo_type": { "type": "string", "enum": ["percentage", "fixed_amount", "bogo", "tiered", "bundle"] },
                    "discount_percent": { "type": "number" },
                    "discount_value": { "type": "number" },
                    "min_qty": { "type": "number" },
                    "member_only": { "type": "integer", "enum": [0, 1] },
                    "member_tier": { "type": "string" },
                    "start_date": { "type": "string", "description": "YYYY-MM-DD" },
                    "end_date": { "type": "string", "description": "YYYY-MM-DD" },
                    "max_discount_amount": { "type": "number" },
                    "priority": { "type": "integer" },
                    "stack_rule": { "type": "string" },
                    "applies_to": { "type": "string" },
                    "category_id": { "type": "string" },
                    "item_id": { "type": "string" },
                    "bogo_rules": { "type": "array", "items": { "type": "object" } },
                    "tiers": { "type": "array", "items": { "type": "object" } },
                    "bundle_items": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["promo_id"]
            }
        }),
        json!({
            "name": "delete_promo",
            "description": "Delete a promotion. If it was already applied to a sale it is only deactivated, so history stays intact.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "promo_id": { "type": "string" } },
                "required": ["promo_id"]
            }
        }),
        // ─── PURCHASE ORDERS ──────────────────────────────────────────
        json!({
            "name": "get_purchase_order_lines",
            "description": "Get the lines (item, unit, qty ordered/received, estimated price) of a purchase order.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "po_id": { "type": "string" } },
                "required": ["po_id"]
            }
        }),
        json!({
            "name": "create_purchase_order",
            "description": "Create a purchase order (status 'sent'; stock does NOT change until goods are received with receive_goods_direct). unit_id defaults to each item's base unit.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch_id": { "type": "string", "description": "Default branch_001" },
                    "supplier_id": { "type": "string" },
                    "expected_date": { "type": "string", "description": "YYYY-MM-DD" },
                    "notes": { "type": "string" },
                    "lines": po_lines_schema()
                },
                "required": ["supplier_id", "lines"]
            }
        }),
        json!({
            "name": "update_purchase_order",
            "description": "Edit a purchase order that is still 'draft' or 'sent' and has nothing received: supplier, expected_date, notes and/or replace all lines. Pass only what changes.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "po_id": { "type": "string" },
                    "supplier_id": { "type": "string" },
                    "expected_date": { "type": "string", "description": "YYYY-MM-DD, empty string clears it" },
                    "notes": { "type": "string" },
                    "lines": po_lines_schema()
                },
                "required": ["po_id"]
            }
        }),
        json!({
            "name": "cancel_purchase_order",
            "description": "Cancel a purchase order that has not been fully received.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": { "po_id": { "type": "string" } },
                "required": ["po_id"]
            }
        }),
    ]
}

/// Properties shared by `update_item` and each entry of `bulk_update_items.updates`.
fn item_update_props() -> Value {
    let unit_ref = json!({ "type": "string", "description": "Unit ID or unit name (case-insensitive). Defaults to the base unit." });
    json!({
        "item_id": { "type": "string", "description": "Item ID to update" },
        "name": { "type": "string" },
        "sku": { "type": "string" },
        "barcode": { "type": "string" },
        "category_name": { "type": "string" },
        "brand_name": { "type": "string" },
        "price": { "type": "number", "description": "New retail price (regular tier, base unit)" },
        "cost_price": { "type": "number", "description": "New reference cost / HPP modal (does not rewrite ledger HPP history)" },
        "wholesale_price": { "type": "number", "description": "New flat wholesale price" },
        "min_stock": { "type": "number" },
        "rack_location": { "type": "string" },
        "generic_name": { "type": "string" },
        "notes": { "type": "string" },
        "is_active": { "type": "boolean", "description": "false = deactivate, true = reactivate" },
        "units": {
            "type": "array",
            "description": "Add or edit units. Entry with unit_id (or an existing unit_name) edits it; otherwise a new unit is added (conversion required, > 0). Base unit conversion stays 1; units cannot be deleted here.",
            "items": {
                "type": "object",
                "properties": {
                    "unit_id": { "type": "string" },
                    "unit_name": { "type": "string" },
                    "conversion": { "type": "number", "description": "How many base units in one of this unit (Box of 12 = 12)" },
                    "barcode": { "type": "string" },
                    "price": { "type": "number", "description": "Optional regular-tier price for this unit" }
                }
            }
        },
        "unit_prices": {
            "type": "array",
            "description": "Set prices per unit x customer tier (upsert).",
            "items": {
                "type": "object",
                "properties": {
                    "unit": unit_ref.clone(),
                    "customer_tier": { "type": "string", "enum": ["regular", "member", "vip"], "description": "Default regular" },
                    "price": { "type": "number" }
                },
                "required": ["price"]
            }
        },
        "price_tiers": {
            "type": "array",
            "description": "Quantity price breaks, replaces the item's whole tier list (send [] to clear). Entry: price applies while qty <= max_qty.",
            "items": {
                "type": "object",
                "properties": {
                    "max_qty": { "type": "number" },
                    "price": { "type": "number" }
                },
                "required": ["max_qty", "price"]
            }
        },
        "price_tiers_unit": unit_ref
    })
}

fn po_lines_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "item_id": { "type": "string" },
                "unit_id": { "type": "string", "description": "Optional, defaults to the item's base unit" },
                "qty": { "type": "number" },
                "price": { "type": "number", "description": "Estimated unit price (rupiah)" }
            },
            "required": ["item_id", "qty", "price"]
        }
    })
}

async fn resolve_or_create_category(name: &str, state: State<'_, AppState>) -> Result<Option<String>, String> {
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

async fn resolve_or_create_brand(name: &str, state: State<'_, AppState>) -> Result<Option<String>, String> {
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

async fn resolve_base_unit_id(pool: &SqlitePool, item_id: &str) -> Result<String, String> {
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

    if let Some(price) = args.get("price").and_then(|v| v.as_f64()) {
        if price >= 0.0 {
            let _ = crate::commands::items::set_item_price(
                item.id.clone(),
                unit.id.clone(),
                "regular".to_string(),
                price,
                state.clone(),
            )
            .await;
        }
    }

    if let Some(wp) = args.get("wholesale_price").and_then(|v| v.as_f64()) {
        if wp > 0.0 {
            let _ = crate::commands::items::update_item_wholesale_price(item.id.clone(), wp, state.clone()).await;
        }
    }

    if let Some(init_stock) = args.get("initial_stock").and_then(|v| v.as_f64()) {
        if init_stock > 0.0 {
            let branch = args
                .get("branch_id")
                .and_then(|v| v.as_str())
                .unwrap_or(default_branch)
                .to_string();
            let _ = crate::commands::inventory::set_initial_stock(
                item.id.clone(),
                unit.id.clone(),
                branch,
                init_stock,
                cost_price,
                Some("Initial stock via MCP".to_string()),
                state.clone(),
            )
            .await;
        }
    }

    Ok(json!({
        "id": item.id,
        "sku": item.sku,
        "name": item.name,
        "barcode": item.barcode,
        "base_unit_id": unit.id,
        "unit_name": unit.unit_name
    }))
}

// ─── ARGUMENT / LOOKUP HELPERS ────────────────────────────────────────────────

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn require_str(args: &Value, key: &str) -> Result<String, String> {
    arg_str(args, key).ok_or_else(|| format!("{} is required", key))
}

/// Partial-update semantics for optional text columns: key absent = keep, `""`/null = clear, text = set.
fn text_override(args: &Value, key: &str, current: Option<String>) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        Some(Value::Null) => None,
        _ => current,
    }
}

/// Case-insensitive category lookup that never creates anything (used by read paths and filters).
async fn find_category_id(pool: &SqlitePool, name: &str) -> Result<String, String> {
    sqlx::query_scalar::<_, String>("SELECT id FROM categories WHERE UPPER(name) = UPPER(?) LIMIT 1")
        .bind(name.trim())
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Category '{}' not found", name))
}

async fn find_brand_id(pool: &SqlitePool, name: &str) -> Result<String, String> {
    sqlx::query_scalar::<_, String>("SELECT id FROM brands WHERE UPPER(name) = UPPER(?) LIMIT 1")
        .bind(name.trim())
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Brand '{}' not found", name))
}

/// Round to 2 decimals so floating point noise (5500.000000001) never reaches the database.
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// new = old * multiplier + add, then rounded to `round_to` (nearest multiple) or 2 decimals.
fn adjust_value(old: f64, multiplier: f64, add: f64, round_to: f64) -> f64 {
    let raw = old * multiplier + add;
    if round_to > 0.0 {
        round2((raw / round_to).round() * round_to)
    } else {
        round2(raw)
    }
}

/// Raw image bytes serialize as a huge number array and are useless to an AI client: drop them first.
fn item_to_json(mut item: crate::db::models::item::Item) -> Value {
    item.image_blob = None;
    let mut v = serde_json::to_value(item).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.remove("image_blob");
    }
    v
}

fn detail_to_json(mut d: crate::db::models::item::ItemDetail) -> Value {
    d.item.image_blob = None;
    let mut v = serde_json::to_value(d).unwrap_or_default();
    if let Some(o) = v.get_mut("item").and_then(|i| i.as_object_mut()) {
        o.remove("image_blob");
    }
    v
}

const COMPACT_ITEM_FIELDS: &[&str] = &[
    "id", "sku", "name", "barcode", "category_name", "base_unit_id", "base_unit_name", "price",
    "wholesale_price", "cost_price", "avg_hpp", "current_stock", "min_stock",
];

fn shape_item_page(res: crate::db::models::item::PaginatedItems, args: &Value) -> Value {
    let fields: Option<Vec<String>> = args.get("fields").and_then(|v| v.as_array()).map(|a| {
        a.iter().filter_map(|f| f.as_str().map(|s| s.to_string())).collect()
    });
    let compact = args.get("compact").and_then(|v| v.as_bool()).unwrap_or(false);
    let keep: Option<Vec<String>> = match fields {
        Some(f) if !f.is_empty() => Some(f),
        _ if compact => Some(COMPACT_ITEM_FIELDS.iter().map(|s| s.to_string()).collect()),
        _ => None,
    };

    let total_pages = if res.per_page > 0 { (res.total + res.per_page - 1) / res.per_page } else { 0 };
    let items: Vec<Value> = res
        .items
        .into_iter()
        .map(|it| {
            let mut v = item_to_json(it);
            if let (Some(keep), Some(o)) = (&keep, v.as_object_mut()) {
                o.retain(|k, _| keep.iter().any(|f| f == k));
            }
            v
        })
        .collect();

    json!({
        "items": items,
        "total": res.total,
        "page": res.page,
        "per_page": res.per_page,
        "total_pages": total_pages
    })
}

/// Resolve `unit` / `unit_id` / `unit_name` (id or case-insensitive name) against an item's units; none = base unit.
fn resolve_unit_ref(units: &[crate::db::models::item::ItemUnit], entry: &Value, keys: &[&str]) -> Result<String, String> {
    let wanted = keys.iter().find_map(|k| arg_str(entry, k));
    match wanted {
        None => units
            .iter()
            .find(|u| u.is_base == 1)
            .or_else(|| units.first())
            .map(|u| u.id.clone())
            .ok_or_else(|| "Item has no unit configured".to_string()),
        Some(w) => units
            .iter()
            .find(|u| u.id == w)
            .or_else(|| units.iter().find(|u| u.unit_name.eq_ignore_ascii_case(&w)))
            .map(|u| u.id.clone())
            .ok_or_else(|| format!("Unit '{}' not found on this item", w)),
    }
}

fn valid_tier(t: &str) -> Result<(), String> {
    match t {
        "regular" | "member" | "vip" => Ok(()),
        other => Err(format!("Invalid customer_tier '{}' (use regular, member or vip)", other)),
    }
}

fn require_price(v: &Value, what: &str) -> Result<f64, String> {
    let p = v.as_f64().ok_or_else(|| format!("{} must be a number", what))?;
    if !p.is_finite() || p < 0.0 {
        return Err(format!("{} must be >= 0", what));
    }
    Ok(p)
}

// ─── ITEM UPDATE (single + bulk) ──────────────────────────────────────────────

/// Full `update_item` logic. Returns the refreshed item detail (image bytes stripped).
async fn apply_item_update(ctx: &McpHttpContext, args: &Value) -> Result<Value, String> {
    use crate::commands::items as it;
    let state = ctx.app_handle.state::<AppState>();
    let item_id = require_str(args, "item_id")?;
    let current = it::get_item(item_id.clone(), state.clone()).await?;

    // Validate everything that can fail on input BEFORE the first write so a bad request changes nothing.
    for key in ["price", "wholesale_price", "cost_price", "min_stock"] {
        if let Some(v) = args.get(key) {
            require_price(v, key)?;
        }
    }
    if let Some(arr) = args.get("unit_prices").and_then(|v| v.as_array()) {
        for e in arr {
            valid_tier(e.get("customer_tier").and_then(|v| v.as_str()).unwrap_or("regular"))?;
            require_price(e.get("price").unwrap_or(&Value::Null), "unit_prices[].price")?;
        }
    }
    if let Some(arr) = args.get("price_tiers").and_then(|v| v.as_array()) {
        for e in arr {
            let mq = e.get("max_qty").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if mq <= 0.0 {
                return Err("price_tiers[].max_qty must be > 0".to_string());
            }
            require_price(e.get("price").unwrap_or(&Value::Null), "price_tiers[].price")?;
        }
    }

    let category_id = if let Some(cn) = arg_str(args, "category_name") {
        resolve_or_create_category(&cn, state.clone()).await?
    } else {
        current.item.category_id.clone()
    };
    let brand_id = if let Some(bn) = arg_str(args, "brand_name") {
        resolve_or_create_brand(&bn, state.clone()).await?
    } else {
        current.item.brand_id.clone()
    };

    it::update_item(
        item_id.clone(),
        arg_str(args, "sku").unwrap_or(current.item.sku.clone()),
        text_override(args, "barcode", current.item.barcode.clone()),
        arg_str(args, "name").unwrap_or(current.item.name.clone()),
        text_override(args, "generic_name", current.item.generic_name.clone()),
        category_id,
        brand_id,
        current.item.hpp_method.clone(),
        args.get("min_stock").and_then(|v| v.as_f64()).unwrap_or(current.item.min_stock),
        current.item.has_expiry,
        current.item.requires_prescription,
        args.get("cost_price").and_then(|v| v.as_f64()).or(current.item.cost_price),
        text_override(args, "rack_location", current.item.rack_location.clone()),
        current.item.item_type.clone(),
        text_override(args, "notes", current.item.notes.clone()),
        state.clone(),
    )
    .await?;

    // Units first, so unit_prices / price_tiers can reference a unit created in the same call.
    if let Some(entries) = args.get("units").and_then(|v| v.as_array()) {
        let mut units = current.units.clone();
        for e in entries {
            let by_id = arg_str(e, "unit_id");
            let name = arg_str(e, "unit_name");
            let existing = units
                .iter()
                .find(|u| by_id.as_deref() == Some(u.id.as_str()))
                .or_else(|| name.as_deref().and_then(|n| units.iter().find(|u| u.unit_name.eq_ignore_ascii_case(n))))
                .cloned();
            if by_id.is_some() && existing.is_none() {
                return Err(format!("units[]: unit_id '{}' not found on this item", by_id.unwrap_or_default()));
            }
            let unit = if let Some(u) = existing {
                let conv = e.get("conversion").and_then(|v| v.as_f64());
                if u.is_base == 1 && conv.map(|c| (c - 1.0).abs() > f64::EPSILON).unwrap_or(false) {
                    return Err("The base unit's conversion must stay 1".to_string());
                }
                let conv = conv.unwrap_or(u.conversion);
                if conv <= 0.0 {
                    return Err("units[].conversion must be > 0".to_string());
                }
                it::update_item_unit(
                    u.id.clone(),
                    name.unwrap_or(u.unit_name.clone()),
                    conv,
                    u.is_base,
                    text_override(e, "barcode", u.barcode.clone()),
                    state.clone(),
                )
                .await?
            } else {
                let name = name.ok_or("units[]: unit_name is required to add a unit")?;
                let conv = e
                    .get("conversion")
                    .and_then(|v| v.as_f64())
                    .filter(|c| *c > 0.0)
                    .ok_or("units[]: conversion (> 0) is required to add a unit")?;
                it::add_item_unit(item_id.clone(), name, conv, 0, arg_str(e, "barcode"), state.clone()).await?
            };
            if let Some(p) = e.get("price") {
                let p = require_price(p, "units[].price")?;
                it::set_item_price(item_id.clone(), unit.id.clone(), "regular".to_string(), p, state.clone()).await?;
            }
            units.retain(|u| u.id != unit.id);
            units.push(unit);
        }
    }

    let needs_units = args.get("price").is_some()
        || args.get("unit_prices").is_some()
        || args.get("price_tiers").is_some();
    if needs_units {
        let units = it::get_item(item_id.clone(), state.clone()).await?.units;

        if let Some(price) = args.get("price").and_then(|v| v.as_f64()) {
            let uid = resolve_unit_ref(&units, &Value::Null, &[])?;
            it::set_item_price(item_id.clone(), uid, "regular".to_string(), price, state.clone()).await?;
        }
        if let Some(entries) = args.get("unit_prices").and_then(|v| v.as_array()) {
            for e in entries {
                let uid = resolve_unit_ref(&units, e, &["unit", "unit_id", "unit_name"])?;
                let tier = e.get("customer_tier").and_then(|v| v.as_str()).unwrap_or("regular").to_string();
                let price = e.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
                it::set_item_price(item_id.clone(), uid, tier, price, state.clone()).await?;
            }
        }
        if let Some(tiers) = args.get("price_tiers").and_then(|v| v.as_array()) {
            let unit = if arg_str(args, "price_tiers_unit").is_some() {
                Some(resolve_unit_ref(&units, args, &["price_tiers_unit"])?)
            } else {
                None
            };
            it::save_item_price_tiers(item_id.clone(), unit, tiers.clone(), state.clone()).await?;
        }
    }

    if let Some(wp) = args.get("wholesale_price").and_then(|v| v.as_f64()) {
        it::update_item_wholesale_price(item_id.clone(), wp, state.clone()).await?;
    }
    if let Some(active) = args.get("is_active").and_then(|v| v.as_bool()) {
        if active != (current.item.is_active == 1) {
            it::toggle_item_active(item_id.clone(), state.clone()).await?;
        }
    }

    let fresh = it::get_item(item_id, state).await?;
    Ok(detail_to_json(fresh))
}

/// Describe what `apply_item_update` would change for the scalar fields, without writing anything.
async fn preview_item_update(ctx: &McpHttpContext, args: &Value) -> Result<Value, String> {
    let state = ctx.app_handle.state::<AppState>();
    let item_id = require_str(args, "item_id")?;
    let current = crate::commands::items::get_item(item_id.clone(), state).await?;
    let cur = item_to_json(current.item);

    let mut changes = serde_json::Map::new();
    for key in [
        "name", "sku", "barcode", "generic_name", "rack_location", "notes", "min_stock",
        "cost_price", "wholesale_price", "price", "category_name",
    ] {
        let Some(new) = args.get(key) else { continue };
        let old = cur.get(key).cloned().unwrap_or(Value::Null);
        let same = match (old.as_f64(), new.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() < 0.005,
            _ => old == *new,
        };
        if !same {
            changes.insert(key.to_string(), json!({ "from": old, "to": new }));
        }
    }
    if args.get("brand_name").is_some() {
        changes.insert("brand_name".into(), json!({ "to": args.get("brand_name") }));
    }
    for key in ["units", "unit_prices", "price_tiers", "is_active"] {
        if let Some(v) = args.get(key) {
            changes.insert(key.to_string(), json!({ "to": v }));
        }
    }
    Ok(json!({
        "item_id": item_id,
        "name": cur.get("name"),
        "changed": !changes.is_empty(),
        "changes": changes
    }))
}

async fn bulk_update_items(ctx: &McpHttpContext, args: &Value) -> Result<Value, String> {
    let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);

    if let Some(updates) = args.get("updates").and_then(|v| v.as_array()) {
        if args.get("adjust").is_some() || args.get("filter").is_some() {
            return Err("Use either `updates` or `filter` + `adjust`, not both".to_string());
        }
        if updates.is_empty() {
            return Err("updates is empty".to_string());
        }
        if updates.len() > 2000 {
            return Err("At most 2000 updates per call".to_string());
        }
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for (idx, entry) in updates.iter().enumerate() {
            let outcome = if dry_run {
                preview_item_update(ctx, entry).await
            } else {
                apply_item_update(ctx, entry).await.map(|d| {
                    json!({
                        "item_id": d["item"]["id"],
                        "name": d["item"]["name"],
                        "price": d["item"]["price"],
                        "cost_price": d["item"]["cost_price"],
                        "wholesale_price": d["item"]["wholesale_price"]
                    })
                })
            };
            match outcome {
                Ok(v) => results.push(v),
                Err(e) => errors.push(json!({
                    "index": idx,
                    "item_id": entry.get("item_id"),
                    "error": e
                })),
            }
        }
        return Ok(json!({
            "mode": "updates",
            "dry_run": dry_run,
            "requested": updates.len(),
            "ok_count": results.len(),
            "error_count": errors.len(),
            "results": results,
            "errors": errors,
            "note": if dry_run { "Nothing was saved." } else { "Items are updated one by one (NOT a single transaction): failed entries are listed in errors and do not affect the others." }
        }));
    }

    if args.get("adjust").is_some() {
        return bulk_adjust_items(&ctx.pool, args, dry_run).await;
    }
    Err("Provide `updates` (explicit per-item changes) or `filter` + `adjust` (rule-based change)".to_string())
}

/// One planned price write for `bulk_adjust_items`; a negative result marks the whole item as skipped.
fn plan_adjust(
    label: &str,
    old: f64,
    table: &'static str,
    row_id: String,
    (multiplier, add, round_to): (f64, f64, f64),
    changes: &mut serde_json::Map<String, Value>,
    writes: &mut Vec<(&'static str, String, f64)>,
    bad: &mut Option<String>,
) {
    let new = adjust_value(old, multiplier, add, round_to);
    if new < 0.0 {
        *bad = Some(format!("{} would become negative ({})", label, new));
        return;
    }
    if (new - old).abs() >= 0.005 {
        changes.insert(label.to_string(), json!({ "from": old, "to": new }));
        writes.push((table, row_id, new));
    }
}

async fn bulk_adjust_items(pool: &SqlitePool, args: &Value, dry_run: bool) -> Result<Value, String> {
    let adjust = args.get("adjust").cloned().unwrap_or(Value::Null);
    let filter = args.get("filter").cloned().unwrap_or(Value::Null);

    let multiplier = adjust.get("multiplier").and_then(|v| v.as_f64());
    let add = adjust.get("add").and_then(|v| v.as_f64());
    if multiplier.is_none() && add.is_none() {
        return Err("adjust needs `multiplier` and/or `add`".to_string());
    }
    let multiplier = multiplier.unwrap_or(1.0);
    let add = add.unwrap_or(0.0);
    if !(multiplier.is_finite() && multiplier > 0.0) || !add.is_finite() {
        return Err("adjust.multiplier must be > 0".to_string());
    }
    let round_to = adjust.get("round_to").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0);

    let mut fields: Vec<String> = adjust
        .get("fields")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|f| f.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if fields.is_empty() {
        fields.push("price".to_string());
    }
    for f in &fields {
        if !["price", "wholesale_price", "cost_price", "unit_prices", "price_tiers"].contains(&f.as_str()) {
            return Err(format!("Unknown adjust field '{}'", f));
        }
    }
    let has = |f: &str| fields.iter().any(|x| x == f);
    // unit_prices already covers the base regular price.
    let do_price = has("price") && !has("unit_prices");

    // ── which items ──
    let mut sql = String::from("SELECT id FROM items WHERE is_active = 1");
    let mut binds: Vec<String> = Vec::new();
    let mut scoped = false;

    if let Some(ids) = filter.get("item_ids").and_then(|v| v.as_array()) {
        let ids: Vec<String> = ids.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect();
        if !ids.is_empty() {
            scoped = true;
            sql.push_str(&format!(" AND id IN ({})", ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")));
            binds.extend(ids);
        }
    }
    if let Some(cn) = arg_str(&filter, "category_name") {
        scoped = true;
        sql.push_str(" AND category_id = ?");
        binds.push(find_category_id(pool, &cn).await?);
    }
    if let Some(bn) = arg_str(&filter, "brand_name") {
        scoped = true;
        sql.push_str(" AND brand_id = ?");
        binds.push(find_brand_id(pool, &bn).await?);
    }
    if let Some(q) = arg_str(&filter, "search") {
        scoped = true;
        sql.push_str(" AND (name LIKE ? OR sku LIKE ? OR barcode LIKE ? OR generic_name LIKE ?)");
        let like = format!("%{}%", q);
        for _ in 0..4 {
            binds.push(like.clone());
        }
    }
    let all = filter.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
    if !scoped && !all {
        return Err("filter is required: give item_ids, search, category_name or brand_name, or set filter.all=true to target every active item".to_string());
    }
    sql.push_str(" ORDER BY name");

    let mut q = sqlx::query_scalar::<_, String>(&sql);
    for b in &binds {
        q = q.bind(b);
    }
    let ids: Vec<String> = q.fetch_all(pool).await.map_err(|e| e.to_string())?;
    let matched = ids.len();
    let preview_limit = args.get("preview_limit").and_then(|v| v.as_u64()).unwrap_or(20).min(200) as usize;

    // ── apply inside one transaction; dry_run simply rolls it back, so the preview is exact ──
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mut changed_items = 0usize;
    let mut rows_updated = 0usize;
    let mut sample: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();

    for id in &ids {
        let row: (String, Option<f64>, Option<f64>, Option<String>) = sqlx::query_as(
            "SELECT name, cost_price, wholesale_price, (SELECT id FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) FROM items WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        let (name, cost, wholesale, base_unit) = row;

        let mut item_changes = serde_json::Map::new();
        let mut bad: Option<String> = None;
        // (table, row id, column) -> new value, collected first so a negative result skips the whole item.
        let mut writes: Vec<(&'static str, String, f64)> = Vec::new();

        if do_price {
            if let Some(uid) = &base_unit {
                let old: Option<(String, f64)> = sqlx::query_as(
                    "SELECT id, price FROM item_prices WHERE item_id = ? AND unit_id = ? AND customer_tier = 'regular' LIMIT 1",
                )
                .bind(id)
                .bind(uid)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                if let Some((pid, p)) = old {
                    if p > 0.0 {
                        plan_adjust("price", p, "item_prices", pid, (multiplier, add, round_to), &mut item_changes, &mut writes, &mut bad);
                    }
                }
            }
        }
        if has("wholesale_price") {
            if let Some(w) = wholesale.filter(|w| *w > 0.0) {
                plan_adjust("wholesale_price", w, "items.wholesale_price", id.clone(), (multiplier, add, round_to), &mut item_changes, &mut writes, &mut bad);
            }
        }
        if has("cost_price") {
            if let Some(c) = cost.filter(|c| *c > 0.0) {
                plan_adjust("cost_price", c, "items.cost_price", id.clone(), (multiplier, add, round_to), &mut item_changes, &mut writes, &mut bad);
            }
        }
        if has("unit_prices") {
            let rows: Vec<(String, String, String, f64)> = sqlx::query_as(
                "SELECT p.id, COALESCE(u.unit_name, p.unit_id), p.customer_tier, p.price FROM item_prices p LEFT JOIN item_units u ON u.id = p.unit_id WHERE p.item_id = ?",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            for (pid, unit_name, tier, p) in rows {
                if p > 0.0 {
                    plan_adjust(&format!("unit_prices[{} / {}]", unit_name, tier), p, "item_prices", pid, (multiplier, add, round_to), &mut item_changes, &mut writes, &mut bad);
                }
            }
        }
        if has("price_tiers") {
            let rows: Vec<(String, i64, f64)> = sqlx::query_as(
                "SELECT id, tier_level, price FROM item_price_tiers WHERE item_id = ? ORDER BY tier_level",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            for (tid, level, p) in rows {
                if p > 0.0 {
                    plan_adjust(&format!("price_tiers[{}]", level), p, "item_price_tiers", tid, (multiplier, add, round_to), &mut item_changes, &mut writes, &mut bad);
                }
            }
        }

        if let Some(reason) = bad {
            skipped.push(json!({ "item_id": id, "name": name, "reason": reason }));
            continue;
        }
        if writes.is_empty() {
            continue;
        }

        for (table, row_id, new) in &writes {
            let stmt = match *table {
                "item_prices" => "UPDATE item_prices SET price = ? WHERE id = ?",
                "item_price_tiers" => "UPDATE item_price_tiers SET price = ? WHERE id = ?",
                "items.wholesale_price" => "UPDATE items SET wholesale_price = ? WHERE id = ?",
                _ => "UPDATE items SET cost_price = ? WHERE id = ?",
            };
            sqlx::query(stmt).bind(new).bind(row_id).execute(&mut *tx).await.map_err(|e| e.to_string())?;
            rows_updated += 1;
        }
        sqlx::query("UPDATE items SET updated_at = datetime('now') WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        changed_items += 1;
        if sample.len() < preview_limit {
            sample.push(json!({ "item_id": id, "name": name, "changes": item_changes }));
        }
    }

    if dry_run {
        tx.rollback().await.map_err(|e| e.to_string())?;
    } else {
        tx.commit().await.map_err(|e| e.to_string())?;
    }

    Ok(json!({
        "mode": "adjust",
        "dry_run": dry_run,
        "applied": !dry_run,
        "formula": format!("new = old x {} + {}{}", multiplier, add, if round_to > 0.0 { format!(", rounded to nearest {}", round_to) } else { String::new() }),
        "fields": fields,
        "matched_items": matched,
        "changed_items": changed_items,
        "unchanged_items": matched - changed_items - skipped.len(),
        "skipped_items": skipped.len(),
        "rows_updated": rows_updated,
        "sample": sample,
        "skipped": skipped.iter().take(50).collect::<Vec<_>>(),
        "note": if dry_run { "Preview only: nothing was saved. Re-run with dry_run=false to apply." } else { "Applied atomically in one transaction." }
    }))
}

// ─── PURCHASE ORDER LINES ─────────────────────────────────────────────────────

async fn parse_po_lines(ctx: &McpHttpContext, raw: &[Value]) -> Result<Vec<crate::db::models::purchasing::PoLineInput>, String> {
    if raw.is_empty() {
        return Err("lines must contain at least one entry".to_string());
    }
    let mut lines = Vec::new();
    for e in raw {
        let item_id = require_str(e, "item_id")?;
        let unit_id = match arg_str(e, "unit_id") {
            Some(u) => u,
            None => resolve_base_unit_id(&ctx.pool, &item_id).await?,
        };
        let qty = e.get("qty").and_then(|v| v.as_f64()).filter(|q| *q > 0.0).ok_or("lines[].qty must be > 0")?;
        let price = require_price(e.get("price").unwrap_or(&Value::Null), "lines[].price")?;
        lines.push(crate::db::models::purchasing::PoLineInput { item_id, unit_id, qty, price });
    }
    Ok(lines)
}

async fn execute_mcp_tool(ctx: &McpHttpContext, name: &str, args: &Value) -> Result<Value, String> {
    let state = ctx.app_handle.state::<AppState>();
    let branch_id = args
        .get("branch_id")
        .and_then(|v| v.as_str())
        .unwrap_or("branch_001")
        .to_string();

    match name {
        "search_items" => {
            let search = arg_str(args, "search");
            let page = args.get("page").and_then(|v| v.as_i64()).unwrap_or(1).max(1);
            let per_page = args.get("per_page").and_then(|v| v.as_i64()).unwrap_or(25).clamp(1, 100);
            let category_id = match arg_str(args, "category_name") {
                Some(n) => Some(find_category_id(&ctx.pool, &n).await?),
                None => None,
            };
            let brand_id = match arg_str(args, "brand_name") {
                Some(n) => Some(find_brand_id(&ctx.pool, &n).await?),
                None => None,
            };
            let include_inactive = args.get("include_inactive").and_then(|v| v.as_bool()).unwrap_or(false);
            let res = crate::commands::items::get_items_page(
                &ctx.pool,
                search,
                category_id,
                brand_id,
                !include_inactive,
                page,
                per_page,
                arg_str(args, "sort_by"),
                arg_str(args, "sort_order"),
            )
            .await?;
            Ok(shape_item_page(res, args))
        }
        "get_item_detail" => {
            let id = args.get("item_id").and_then(|v| v.as_str()).ok_or("item_id is required")?;
            let res = crate::commands::items::get_item(id.to_string(), state).await?;
            Ok(detail_to_json(res))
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
        "update_item" => apply_item_update(ctx, args).await,
        "bulk_update_items" => bulk_update_items(ctx, args).await,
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
        "get_sales" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            let mut sales = crate::commands::sales::get_sales(branch_id, None, state).await?;
            sales.truncate(limit);
            Ok(serde_json::to_value(sales).unwrap_or_default())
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
            let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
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
        "update_category" => {
            let id = require_str(args, "category_id")?;
            let cur = sqlx::query_as::<_, crate::db::models::category::Category>("SELECT * FROM categories WHERE id = ?")
                .bind(&id)
                .fetch_optional(&ctx.pool)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Category '{}' not found", id))?;
            let parent_id = text_override(args, "parent_id", cur.parent_id.clone());
            if let Some(p) = &parent_id {
                // Walk up from the new parent: reaching this category means a cycle.
                let mut cursor = Some(p.clone());
                for _ in 0..50 {
                    match cursor {
                        Some(c) if c == id => return Err("A category cannot be its own ancestor".to_string()),
                        Some(c) => {
                            cursor = sqlx::query_scalar::<_, Option<String>>("SELECT parent_id FROM categories WHERE id = ?")
                                .bind(&c)
                                .fetch_optional(&ctx.pool)
                                .await
                                .map_err(|e| e.to_string())?
                                .flatten();
                        }
                        None => break,
                    }
                }
            }
            if let Some(n) = arg_str(args, "name") {
                crate::commands::masters::update_category(id.clone(), n, state.clone()).await?;
            }
            sqlx::query("UPDATE categories SET description = ?, color = ?, parent_id = ? WHERE id = ?")
                .bind(text_override(args, "description", cur.description))
                .bind(text_override(args, "color", cur.color))
                .bind(parent_id)
                .bind(&id)
                .execute(&ctx.pool)
                .await
                .map_err(|e| e.to_string())?;
            let fresh = sqlx::query_as::<_, crate::db::models::category::Category>("SELECT * FROM categories WHERE id = ?")
                .bind(&id)
                .fetch_one(&ctx.pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(fresh).unwrap_or_default())
        }
        "delete_category" => {
            let id = require_str(args, "category_id")?;
            let items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE category_id = ?")
                .bind(&id).fetch_one(&ctx.pool).await.map_err(|e| e.to_string())?;
            let children: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories WHERE parent_id = ?")
                .bind(&id).fetch_one(&ctx.pool).await.map_err(|e| e.to_string())?;
            if items > 0 || children > 0 {
                return Err(format!(
                    "Category is still in use ({} item(s), {} sub-categor(ies)). Re-assign them first (update_item category_name / update_category parent_id).",
                    items, children
                ));
            }
            crate::commands::masters::delete_category(id.clone(), state).await?;
            Ok(json!({ "deleted": true, "category_id": id }))
        }
        "update_brand" => {
            let id = require_str(args, "brand_id")?;
            let res = crate::commands::masters::update_brand(id, require_str(args, "name")?, state).await?;
            let mut v = serde_json::to_value(res).unwrap_or_default();
            if let Some(o) = v.as_object_mut() {
                o.remove("logo_blob");
            }
            Ok(v)
        }
        "delete_brand" => {
            let id = require_str(args, "brand_id")?;
            let items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE brand_id = ?")
                .bind(&id).fetch_one(&ctx.pool).await.map_err(|e| e.to_string())?;
            if items > 0 {
                return Err(format!("Brand is still used by {} item(s). Re-assign them first (update_item brand_name).", items));
            }
            crate::commands::masters::delete_brand(id.clone(), state).await?;
            Ok(json!({ "deleted": true, "brand_id": id }))
        }
        "update_supplier" => {
            let id = require_str(args, "supplier_id")?;
            let cur = sqlx::query_as::<_, crate::db::models::inventory::Supplier>("SELECT * FROM suppliers WHERE id = ?")
                .bind(&id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Supplier '{}' not found", id))?;
            let res = crate::commands::suppliers::update_supplier(
                id,
                arg_str(args, "name").unwrap_or(cur.name),
                text_override(args, "contact_person", cur.contact_person),
                text_override(args, "phone", cur.phone),
                text_override(args, "email", cur.email),
                text_override(args, "address", cur.address),
                text_override(args, "payment_terms", cur.payment_terms),
                text_override(args, "notes", cur.notes),
                state,
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "set_supplier_active" => {
            let id = require_str(args, "supplier_id")?;
            let want = args.get("active").and_then(|v| v.as_bool()).ok_or("active (boolean) is required")?;
            let cur: i32 = sqlx::query_scalar("SELECT COALESCE(is_active, 1) FROM suppliers WHERE id = ?")
                .bind(&id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Supplier '{}' not found", id))?;
            if (cur == 1) != want {
                crate::commands::suppliers::toggle_supplier_active(id.clone(), state).await?;
            }
            Ok(json!({ "supplier_id": id, "active": want }))
        }
        "update_customer" => {
            let id = require_str(args, "customer_id")?;
            let cur = sqlx::query_as::<_, crate::db::models::inventory::Customer>("SELECT * FROM customers WHERE id = ?")
                .bind(&id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Customer '{}' not found", id))?;
            let tier = arg_str(args, "customer_tier").unwrap_or(cur.customer_tier.clone());
            valid_tier(&tier)?;
            let res = crate::commands::customers::update_customer(
                id,
                arg_str(args, "name").unwrap_or(cur.name),
                text_override(args, "phone", cur.phone),
                text_override(args, "email", cur.email),
                text_override(args, "address", cur.address),
                text_override(args, "region", cur.region),
                tier,
                text_override(args, "notes", cur.notes),
                text_override(args, "membership_expiry", cur.membership_expiry),
                state,
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "set_customer_active" => {
            let id = require_str(args, "customer_id")?;
            let want = args.get("active").and_then(|v| v.as_bool()).ok_or("active (boolean) is required")?;
            let cur: i32 = sqlx::query_scalar("SELECT COALESCE(is_active, 1) FROM customers WHERE id = ?")
                .bind(&id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Customer '{}' not found", id))?;
            if (cur == 1) != want {
                crate::commands::customers::toggle_customer_active(id.clone(), state).await?;
            }
            Ok(json!({ "customer_id": id, "active": want }))
        }
        "update_account" => {
            let id = require_str(args, "account_id")?;
            let cur = sqlx::query_as::<_, crate::db::models::accounting::Account>("SELECT * FROM accounts WHERE id = ?")
                .bind(&id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Account '{}' not found", id))?;
            let acc_type = arg_str(args, "account_type").unwrap_or(cur.r#type.clone());
            let normal_balance = arg_str(args, "normal_balance").unwrap_or_else(|| {
                if acc_type == cur.r#type {
                    cur.normal_balance.clone()
                } else if acc_type == "asset" || acc_type == "expense" {
                    "debit".to_string()
                } else {
                    "credit".to_string()
                }
            });
            let input = crate::db::models::accounting::CreateAccountInput {
                code: arg_str(args, "code").unwrap_or(cur.code.clone()),
                name: arg_str(args, "name").unwrap_or(cur.name.clone()),
                r#type: acc_type,
                parent_id: text_override(args, "parent_id", cur.parent_id.clone()),
                normal_balance,
            };
            let res = crate::commands::accounting::update_account(id, input, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "get_promo_detail" => {
            let res = crate::commands::promos::get_promo_detail(require_str(args, "promo_id")?, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "update_promo" => {
            let id = require_str(args, "promo_id")?;
            let cur = crate::commands::promos::get_promo_detail(id.clone(), state.clone()).await?;
            // Start from the stored promo, overlay the provided fields, then reuse the UI's validation.
            let mut merged = serde_json::to_value(&cur.promo).unwrap_or_default();
            if let Some(o) = merged.as_object_mut() {
                o.remove("id");
                o.remove("active");
                o.remove("created_at");
                o.insert("bogo_rules".into(), serde_json::to_value(&cur.bogo_rules).unwrap_or_default());
                o.insert("tiers".into(), serde_json::to_value(&cur.tiers).unwrap_or_default());
                o.insert("bundle_items".into(), serde_json::to_value(&cur.bundle_items).unwrap_or_default());
                if let Some(over) = args.as_object() {
                    for (k, v) in over {
                        if k == "promo_id" {
                            continue;
                        }
                        let clearable = ["description", "category_id", "item_id", "member_tier", "start_date", "end_date"];
                        if clearable.contains(&k.as_str()) && v.as_str().map(|s| s.trim().is_empty()).unwrap_or(false) {
                            o.insert(k.clone(), Value::Null);
                        } else {
                            o.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
            let input: crate::db::models::promos::CreatePromoInput =
                serde_json::from_value(merged).map_err(|e| format!("Invalid promo input: {}", e))?;
            let res = crate::commands::promos::update_promo(id, input, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "delete_promo" => {
            let id = require_str(args, "promo_id")?;
            crate::commands::promos::delete_promo(id.clone(), state).await?;
            Ok(json!({ "promo_id": id, "deleted_or_deactivated": true }))
        }
        "get_purchase_order_lines" => {
            let res = crate::commands::purchasing::get_po_lines(require_str(args, "po_id")?, state).await?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "create_purchase_order" => {
            let supplier_id = require_str(args, "supplier_id")?;
            let raw = args.get("lines").and_then(|v| v.as_array()).ok_or("lines array is required")?;
            let lines = parse_po_lines(ctx, raw).await?;
            let count = lines.len();
            let po_id = crate::commands::purchasing::create_purchase_order(
                branch_id,
                supplier_id,
                arg_str(args, "expected_date"),
                arg_str(args, "notes"),
                lines,
                state,
            )
            .await?;
            Ok(json!({ "po_id": po_id, "status": "sent", "line_count": count }))
        }
        "update_purchase_order" => {
            let po_id = require_str(args, "po_id")?;
            let (status, supplier_id, expected, notes): (String, String, Option<String>, Option<String>) = sqlx::query_as(
                "SELECT status, supplier_id, expected_date, notes FROM purchase_orders WHERE id = ?",
            )
            .bind(&po_id).fetch_optional(&ctx.pool).await.map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Purchase order '{}' not found", po_id))?;
            if status != "draft" && status != "sent" {
                return Err(format!("Only draft/sent purchase orders can be edited (this one is '{}')", status));
            }
            let received: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM po_lines WHERE po_id = ? AND qty_received > 0")
                .bind(&po_id).fetch_one(&ctx.pool).await.map_err(|e| e.to_string())?;
            if received > 0 {
                return Err("Goods were already received against this purchase order; it can no longer be edited".to_string());
            }
            let new_lines = match args.get("lines").and_then(|v| v.as_array()) {
                Some(raw) => Some(parse_po_lines(ctx, raw).await?),
                None => None,
            };
            let mut tx = ctx.pool.begin().await.map_err(|e| e.to_string())?;
            sqlx::query("UPDATE purchase_orders SET supplier_id = ?, expected_date = ?, notes = ?, updated_at = datetime('now') WHERE id = ?")
                .bind(arg_str(args, "supplier_id").unwrap_or(supplier_id))
                .bind(text_override(args, "expected_date", expected))
                .bind(text_override(args, "notes", notes))
                .bind(&po_id)
                .execute(&mut *tx).await.map_err(|e| e.to_string())?;
            let mut line_count = None;
            if let Some(lines) = new_lines {
                sqlx::query("DELETE FROM po_lines WHERE po_id = ?").bind(&po_id).execute(&mut *tx).await.map_err(|e| e.to_string())?;
                for l in &lines {
                    sqlx::query("INSERT INTO po_lines (id, po_id, item_id, unit_id, qty_ordered, qty_received, price_estimate) VALUES (?, ?, ?, ?, ?, 0, ?)")
                        .bind(Uuid::new_v4().to_string()).bind(&po_id).bind(&l.item_id).bind(&l.unit_id).bind(l.qty).bind(l.price)
                        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
                }
                line_count = Some(lines.len());
            }
            tx.commit().await.map_err(|e| e.to_string())?;
            Ok(json!({ "po_id": po_id, "updated": true, "lines_replaced": line_count }))
        }
        "cancel_purchase_order" => {
            let po_id = require_str(args, "po_id")?;
            crate::commands::purchasing::cancel_purchase_order(po_id.clone(), state).await?;
            Ok(json!({ "po_id": po_id, "status": "cancelled" }))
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
pub async fn regenerate_mcp_token(state: State<'_, AppState>) -> Result<String, String> {
    let new_token = format!("kivo_mcp_{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES ('mcp_api_token', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(&new_token)
    .execute(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut rt = MCP_RUNTIME.write().await;
    rt.token = new_token.clone();
    Ok(new_token)
}

#[tauri::command]
pub async fn list_mcp_tools() -> Result<Vec<Value>, String> {
    Ok(mcp_tool_definitions())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    // ─── catalog / instructions ───────────────────────────────────────────────

    #[test]
    fn every_advertised_tool_has_a_handler_and_a_unique_name() {
        let src = include_str!("mcp.rs");
        let mut seen = std::collections::HashSet::new();
        for tool in mcp_tool_definitions() {
            let name = tool["name"].as_str().unwrap().to_string();
            assert!(seen.insert(name.clone()), "duplicate tool name {}", name);
            assert_eq!(tool["inputSchema"]["type"], "object", "{} needs an object schema", name);
            assert!(
                src.contains(&format!("\"{}\" =>", name)),
                "tool '{}' is advertised but has no handler arm in execute_mcp_tool",
                name
            );
            // Anything that is not read-only must be flagged so the UI refreshes after the call.
            if tool["annotations"]["readOnlyHint"] == false {
                assert!(is_write_tool(&name), "write tool '{}' missing from is_write_tool", name);
            }
        }
        for expected in [
            "bulk_update_items", "update_category", "delete_category", "update_brand", "delete_brand",
            "update_supplier", "set_supplier_active", "update_customer", "set_customer_active",
            "update_account", "update_promo", "delete_promo", "create_purchase_order",
            "update_purchase_order", "cancel_purchase_order", "get_purchase_order_lines",
        ] {
            assert!(seen.contains(expected), "missing tool {}", expected);
        }
    }

    #[test]
    fn update_item_exposes_multi_unit_and_tier_pricing() {
        let tools = mcp_tool_definitions();
        let t = tools.iter().find(|t| t["name"] == "update_item").unwrap();
        let props = &t["inputSchema"]["properties"];
        for key in ["units", "unit_prices", "price_tiers", "price_tiers_unit", "is_active", "wholesale_price", "cost_price"] {
            assert!(props.get(key).is_some(), "update_item lacks {}", key);
        }
        let s = tools.iter().find(|t| t["name"] == "search_items").unwrap();
        for key in ["compact", "fields", "category_name", "sort_by"] {
            assert!(s["inputSchema"]["properties"].get(key).is_some(), "search_items lacks {}", key);
        }
    }

    #[test]
    fn instructions_document_the_business_rules() {
        for needle in ["IDR", "avg_hpp", "cost_price", "dry_run", "bulk_update_items", "price_tiers", "compact"] {
            assert!(MCP_INSTRUCTIONS.contains(needle), "instructions should mention {}", needle);
        }
        assert!(mcp_resource_definitions().iter().any(|r| r["uri"] == INSTRUCTIONS_URI));
    }

    #[test]
    fn adjust_value_rounds_like_a_shop_would() {
        assert_eq!(adjust_value(5000.0, 1.1, 0.0, 0.0), 5500.0);
        assert_eq!(adjust_value(4990.0, 1.1, 0.0, 500.0), 5500.0);
        assert_eq!(adjust_value(10000.0, 1.0, -1.0, 0.0), 9999.0);
        assert_eq!(adjust_value(1234.0, 1.0, 0.0, 100.0), 1200.0);
    }

    #[test]
    fn text_override_keeps_sets_or_clears() {
        let cur = Some("old".to_string());
        assert_eq!(text_override(&json!({}), "k", cur.clone()), cur);
        assert_eq!(text_override(&json!({ "k": "new " }), "k", cur.clone()), Some("new".to_string()));
        assert_eq!(text_override(&json!({ "k": "" }), "k", cur.clone()), None);
        assert_eq!(text_override(&json!({ "k": null }), "k", cur), None);
    }

    // ─── real SQLite (project migrations) ─────────────────────────────────────

    async fn test_pool() -> SqlitePool {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
        use std::str::FromStr;
        let opts = SqliteConnectOptions::from_str("sqlite::memory:").unwrap().foreign_keys(false);
        // One connection: every pooled connection to :memory: would otherwise get its own empty database.
        let pool = SqlitePoolOptions::new().max_connections(1).connect_with(opts).await.unwrap();

        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/db/migrations");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "sql").unwrap_or(false))
            .collect();
        files.sort();
        for f in files {
            let sql = std::fs::read_to_string(&f).unwrap();
            for stmt in crate::db::connection::split_sql_statements(&sql) {
                // The app tolerates idempotent failures the same way.
                let _ = sqlx::query(&stmt).execute(&pool).await;
            }
        }
        pool
    }

    async fn seed_item(pool: &SqlitePool, id: &str, name: &str, cat: &str, active: i32, price: f64, cost: f64, wholesale: f64) {
        sqlx::query("INSERT OR IGNORE INTO categories (id, name) VALUES (?, ?)")
            .bind(format!("cat_{}", cat)).bind(cat.to_uppercase()).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO items (id, sku, name, category_id, hpp_method, min_stock, has_expiry, requires_prescription, cost_price, wholesale_price, is_active) VALUES (?, ?, ?, ?, 'avg', 5, 0, 0, ?, ?, ?)")
            .bind(id).bind(format!("SKU-{}", id)).bind(name).bind(format!("cat_{}", cat)).bind(cost).bind(wholesale).bind(active)
            .execute(pool).await.unwrap();
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES (?, ?, 'Pcs', 1, 1)")
            .bind(format!("u_{}", id)).bind(id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES (?, ?, ?, 'regular', ?)")
            .bind(format!("p_{}", id)).bind(id).bind(format!("u_{}", id)).bind(price).execute(pool).await.unwrap();
    }

    async fn seed_stock(pool: &SqlitePool, item: &str, dir: &str, qty: f64, hpp: Option<f64>, created: &str) {
        sqlx::query("INSERT INTO stock_ledger (id, item_id, unit_id, branch_id, qty_change, direction, source_type, hpp_value, created_at) VALUES (?, ?, ?, 'branch_001', ?, ?, 'adjustment', ?, ?)")
            .bind(Uuid::new_v4().to_string()).bind(item).bind(format!("u_{}", item)).bind(qty).bind(dir).bind(hpp).bind(created)
            .execute(pool).await.unwrap();
    }

    async fn price_of(pool: &SqlitePool, item: &str) -> f64 {
        sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id = ? AND customer_tier = 'regular'")
            .bind(item).fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn item_listing_pages_sorts_and_computes_before_limit() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "Aspirin", "obat", 1, 10000.0, 8000.0, 9000.0).await;
        seed_item(&pool, "b", "Betadine", "obat", 1, 5000.0, 4000.0, 0.0).await;
        seed_item(&pool, "c", "Cangkir", "rumah", 1, 2000.0, 1000.0, 0.0).await;
        seed_item(&pool, "z", "Zombie", "rumah", 0, 1.0, 1.0, 0.0).await;
        seed_stock(&pool, "a", "in", 10.0, Some(7500.0), "2026-01-01 10:00:00").await;
        seed_stock(&pool, "a", "out", 3.0, None, "2026-01-02 10:00:00").await;

        let items = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 2, None, None).await.unwrap();
        assert_eq!(items.total, 3, "inactive items are excluded");
        assert_eq!(items.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Aspirin", "Betadine"]);
        let a = &items.items[0];
        assert_eq!(a.price, Some(10000.0));
        assert_eq!(a.current_stock, Some(7.0));
        assert_eq!(a.avg_hpp, Some(7500.0), "latest ledger HPP wins over cost_price");
        assert_eq!(items.items[1].avg_hpp, Some(4000.0), "no ledger HPP: falls back to cost_price");
        assert_eq!(a.category_name.as_deref(), Some("OBAT"));
        assert!(a.price_tiers.as_ref().unwrap().is_empty(), "price_tiers is an array, not null");

        let p2 = crate::commands::items::get_items_page(&pool, None, None, None, true, 2, 2, None, None).await.unwrap();
        assert_eq!(p2.items.len(), 1);
        assert_eq!(p2.items[0].name, "Cangkir");

        let by_price = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 3, Some("price".into()), Some("desc".into())).await.unwrap();
        assert_eq!(by_price.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);

        let by_cat = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 3, Some("category".into()), None).await.unwrap();
        assert_eq!(by_cat.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);

        let cat = crate::commands::items::get_items_page(&pool, None, Some("cat_rumah".into()), None, false, 1, 10, None, None).await.unwrap();
        assert_eq!(cat.total, 2, "category filter + include inactive");

        let q = crate::commands::items::get_items_page(&pool, Some("beta".into()), None, None, true, 1, 10, None, None).await.unwrap();
        assert_eq!((q.total, q.items.len()), (1, 1));
        assert_eq!(q.items[0].id, "b");
    }

    #[tokio::test]
    async fn quantity_price_tiers_can_be_saved_and_read_back() {
        // Regression: the sync trigger on item_price_tiers read a column that did not exist.
        let pool = test_pool().await;
        seed_item(&pool, "a", "Aspirin", "obat", 1, 1000.0, 800.0, 0.0).await;
        sqlx::query("INSERT INTO item_price_tiers (id, item_id, unit_id, tier_level, max_qty, price) VALUES ('t1', 'a', NULL, 1, 10, 900)")
            .execute(&pool).await.expect("tier insert must not trip the sync trigger");
        let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_queue WHERE table_name = 'item_price_tiers'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(queued, 1, "the change is queued for sync");
    }

    #[tokio::test]
    async fn performance_indexes_exist() {
        let pool = test_pool().await;
        for idx in ["idx_stock_ledger_item_created", "idx_stock_ledger_item_dir_qty"] {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?")
                .bind(idx).fetch_one(&pool).await.unwrap();
            assert_eq!(n, 1, "{} missing (a later migration may have recreated stock_ledger)", idx);
        }
    }

    #[tokio::test]
    async fn bulk_adjust_dry_run_previews_exactly_and_persists_nothing() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "Aspirin", "obat", 1, 10000.0, 8000.0, 9000.0).await;
        seed_item(&pool, "b", "Betadine", "obat", 1, 4990.0, 4000.0, 0.0).await;
        seed_item(&pool, "c", "Cangkir", "rumah", 1, 2000.0, 1000.0, 0.0).await;

        let args = json!({
            "filter": { "category_name": "obat" },
            "adjust": { "fields": ["price", "wholesale_price", "cost_price"], "multiplier": 1.1, "round_to": 500 }
        });
        let dry = bulk_adjust_items(&pool, &args, true).await.unwrap();
        assert_eq!(dry["matched_items"], 2);
        assert_eq!(dry["changed_items"], 2);
        assert_eq!(dry["applied"], false);
        assert_eq!(price_of(&pool, "a").await, 10000.0, "dry run must not persist");
        let sample = dry["sample"].as_array().unwrap();
        assert_eq!(sample.len(), 2);
        assert_eq!(sample[0]["changes"]["price"]["to"], 11000.0);
        assert!(sample[1]["changes"].get("wholesale_price").is_none(), "unset (0) wholesale is skipped");

        let real = bulk_adjust_items(&pool, &args, false).await.unwrap();
        assert_eq!(real["changed_items"], 2);
        assert_eq!(real["rows_updated"], 5);
        assert_eq!(price_of(&pool, "a").await, 11000.0);
        assert_eq!(price_of(&pool, "b").await, 5500.0);
        assert_eq!(price_of(&pool, "c").await, 2000.0, "other categories untouched");
        let (cost, wholesale): (f64, f64) = sqlx::query_as("SELECT cost_price, wholesale_price FROM items WHERE id = 'a'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!((cost, wholesale), (9000.0, 10000.0), "8800 / 9900 rounded to the nearest 500");
    }

    #[tokio::test]
    async fn bulk_adjust_guards_against_accidental_mass_changes() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "Aspirin", "obat", 1, 10000.0, 8000.0, 0.0).await;

        let no_filter = bulk_adjust_items(&pool, &json!({ "adjust": { "multiplier": 2.0 } }), false).await;
        assert!(no_filter.unwrap_err().contains("filter is required"));
        let no_rule = bulk_adjust_items(&pool, &json!({ "filter": { "all": true }, "adjust": {} }), false).await;
        assert!(no_rule.is_err());
        let bad_field = bulk_adjust_items(&pool, &json!({ "filter": { "all": true }, "adjust": { "multiplier": 2.0, "fields": ["nope"] } }), false).await;
        assert!(bad_field.unwrap_err().contains("Unknown adjust field"));
        let missing_cat = bulk_adjust_items(&pool, &json!({ "filter": { "category_name": "ghost" }, "adjust": { "multiplier": 2.0 } }), false).await;
        assert!(missing_cat.unwrap_err().contains("not found"));
        assert_eq!(price_of(&pool, "a").await, 10000.0);

        // A rule that would push a price below zero skips that item instead of writing it.
        let neg = bulk_adjust_items(&pool, &json!({ "filter": { "all": true }, "adjust": { "add": -20000.0 } }), false).await.unwrap();
        assert_eq!(neg["skipped_items"], 1);
        assert_eq!(neg["changed_items"], 0);
        assert_eq!(price_of(&pool, "a").await, 10000.0);
    }

    #[tokio::test]
    async fn bulk_adjust_scales_every_unit_price_and_quantity_tier() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "Aspirin", "obat", 1, 1000.0, 800.0, 0.0).await;
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES ('u_box', 'a', 'Box', 12, 0)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES ('p_box_m', 'a', 'u_box', 'member', 10000)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO item_price_tiers (id, item_id, unit_id, tier_level, max_qty, price) VALUES ('t1', 'a', NULL, 1, 10, 900)").execute(&pool).await.unwrap();

        let args = json!({
            "filter": { "item_ids": ["a"] },
            "adjust": { "fields": ["unit_prices", "price_tiers"], "multiplier": 2.0 }
        });
        let res = bulk_adjust_items(&pool, &args, false).await.unwrap();
        assert_eq!(res["changed_items"], 1);
        assert_eq!(res["rows_updated"], 3, "regular base + member box + 1 quantity tier");
        assert_eq!(price_of(&pool, "a").await, 2000.0);
        let box_member: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE id = 'p_box_m'").fetch_one(&pool).await.unwrap();
        let tier: f64 = sqlx::query_scalar("SELECT price FROM item_price_tiers WHERE id = 't1'").fetch_one(&pool).await.unwrap();
        assert_eq!((box_member, tier), (20000.0, 1800.0));
    }
}
