//! Extended MCP tool set: bulk item updates (with dry-run), richer `update_item`,
//! master-data CRUD, purchase orders and analytics/calculation tools.
//!
//! `mcp.rs` owns transport, auth and the original tools; it asks this module first
//! (`execute`) and falls back to its own match when the tool name is not ours.

use serde_json::{json, Map, Value};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool};
use std::collections::{HashMap, HashSet};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::AppState;

/// Usage guide returned in `initialize.instructions` and as a resource.
pub const INSTRUCTIONS: &str = include_str!("./mcp_instructions.md");

const WRITE_TOOLS: &[&str] = &[
    "bulk_update_items",
    "update_category",
    "delete_category",
    "update_brand",
    "delete_brand",
    "toggle_supplier_active",
    "update_customer",
    "toggle_customer_active",
    "update_account",
    "delete_promo",
    "create_purchase_order",
    "cancel_purchase_order",
];

pub fn is_write_tool(name: &str) -> bool {
    WRITE_TOOLS.contains(&name)
}

// ─── small arg helpers ────────────────────────────────────────────────────────

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string())
}

fn req_str(args: &Value, key: &str) -> Result<String, String> {
    arg_str(args, key).filter(|s| !s.is_empty()).ok_or_else(|| format!("{} is required", key))
}

fn arg_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(|v| v.as_f64())
}

fn arg_bool(args: &Value, key: &str) -> Option<bool> {
    match args.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|x| x != 0.0),
        _ => None,
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn state_of(app: &AppHandle) -> tauri::State<'_, AppState> {
    app.state::<AppState>()
}

/// Optional positive row limit; omitted or <= 0 means no limit (return all rows).
fn opt_limit(args: &Value) -> Option<usize> {
    args.get("limit").and_then(|v| v.as_i64()).filter(|&n| n > 0).map(|n| n as usize)
}

// ─── tool catalogue ───────────────────────────────────────────────────────────

fn tool(name: &str, desc: &str, read_only: bool, destructive: bool, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": desc,
        "annotations": { "readOnlyHint": read_only, "destructiveHint": destructive },
        "inputSchema": { "type": "object", "properties": props, "required": required }
    })
}

pub fn item_patch_props() -> Value {
    json!({
        "name": { "type": "string" },
        "sku": { "type": "string" },
        "barcode": { "type": "string", "description": "Empty string clears the barcode." },
        "generic_name": { "type": "string" },
        "category_name": { "type": "string", "description": "Auto-created if missing." },
        "brand_name": { "type": "string", "description": "Auto-created if missing." },
        "price": { "type": "number", "description": "Retail price of the base unit." },
        "cost_price": { "type": "number" },
        "wholesale_price": { "type": "number" },
        "min_stock": { "type": "number" },
        "rack_location": { "type": "string" },
        "notes": { "type": "string" },
        "hpp_method": { "type": "string", "enum": ["avg", "fifo", "lifo"] },
        "has_expiry": { "type": "boolean" },
        "requires_prescription": { "type": "boolean" },
        "item_type": { "type": "string" },
        "is_active": { "type": "boolean" },
        "unit_prices": {
            "type": "array",
            "description": "Prices per unit and customer tier. Identify the unit by unit_id or unit_name. Pass price: null or delete: true to remove a tier price row (e.g. clear member/vip price).",
            "items": { "type": "object", "properties": {
                "unit_id": { "type": "string" },
                "unit_name": { "type": "string" },
                "customer_tier": { "type": "string", "enum": ["regular", "member", "vip"], "description": "Default regular" },
                "price": { "type": ["number", "null"], "description": "Selling price, or null to delete this tier price" },
                "delete": { "type": "boolean", "description": "Set true to delete this tier price row" }
            } }
        },
        "price_tiers": {
            "type": "array",
            "description": "Quantity-break prices; REPLACES all existing tiers (empty array clears them). Example: [{max_qty:5,price:9000},{max_qty:20,price:8500}] = up to 5 pcs 9000, up to 20 pcs 8500.",
            "items": { "type": "object", "properties": {
                "max_qty": { "type": "number" }, "price": { "type": "number" }
            }, "required": ["max_qty", "price"] }
        },
        "price_tiers_unit_id": { "type": "string", "description": "Unit the price_tiers apply to (default: base unit)." }
    })
}

pub fn definitions() -> Vec<Value> {
    let mut update_props = item_patch_props();
    update_props["item_id"] = json!({ "type": "string", "description": "Item ID to update" });
    let mut entry_props = item_patch_props();
    entry_props["item_id"] = json!({ "type": "string" });

    vec![
        tool(
            "bulk_update_items",
            "Update many items in one transaction, with a dry-run preview. Two modes (use exactly one): \
             (1) `updates`: a list of {item_id, ...fields} (same fields as update_item); \
             (2) `adjust`: a rule applied to every item matching a filter, e.g. raise all retail prices of a brand by 5% rounded to 100, \
             or set price = cost x 1.25. `dry_run` defaults to TRUE for `adjust` and FALSE for `updates`. \
             Nothing is saved on a dry run. The response lists each change (from/to), skipped items and per-item errors.",
            false,
            false,
            json!({
                "updates": { "type": "array", "description": "Mode 1: per-item patches (no maximum).", "items": { "type": "object", "properties": entry_props, "required": ["item_id"] } },
                "adjust": {
                    "type": "object",
                    "description": "Mode 2: rule-based price change.",
                    "properties": {
                        "target": { "type": "string", "enum": ["price", "wholesale_price", "cost_price"], "description": "Which value to change (price = retail, base unit)." },
                        "base": { "type": "string", "enum": ["self", "cost_price", "avg_hpp"], "description": "Value the rule is computed from (default self = the target's current value). Use cost_price/avg_hpp for cost-plus pricing." },
                        "multiplier": { "type": "number", "description": "new = base x multiplier (1.05 = +5%)" },
                        "percent": { "type": "number", "description": "new = base x (1 + percent/100); negative lowers" },
                        "add": { "type": "number", "description": "new = base + add (rupiah, may be negative)" },
                        "set": { "type": "number", "description": "new = fixed value" },
                        "round_to": { "type": "number", "description": "Round result to a multiple of this (e.g. 100 or 500)." },
                        "round_mode": { "type": "string", "enum": ["nearest", "up", "down"], "description": "Default nearest." },
                        "filter": {
                            "type": "object",
                            "properties": {
                                "item_ids": { "type": "array", "items": { "type": "string" } },
                                "category_name": { "type": "string" },
                                "brand_name": { "type": "string" },
                                "search": { "type": "string", "description": "Matches name, SKU or barcode." },
                                "only_in_stock": { "type": "boolean" },
                                "include_inactive": { "type": "boolean" },
                                "all": { "type": "boolean", "description": "Must be true to run with no other filter (touches every active item)." }
                            }
                        }
                    },
                    "required": ["target"]
                },
                "dry_run": { "type": "boolean", "description": "Preview only; roll everything back." }
            }),
            &[],
        ),
        tool(
            "get_margin_report",
            "Profit-margin analysis per item: margin % = (price-cost)/price, markup %. Defaults to lowest margin first \
             (negative = selling below cost), or sort by price, cost, profit_per_unit, margin_pct, markup_pct, or name. \
             Optional target_margin_pct returns the price needed to reach it.",
            true,
            false,
            json!({
                "basis": { "type": "string", "enum": ["avg_hpp", "cost_price"], "description": "Cost used (default avg_hpp)." },
                "max_margin_pct": { "type": "number", "description": "Only items with margin <= this." },
                "min_margin_pct": { "type": "number", "description": "Only items with margin >= this." },
                "target_margin_pct": { "type": "number", "description": "Also return suggested_price reaching this margin." },
                "round_to": { "type": "number", "description": "Round suggested prices up to this multiple (default 100)." },
                "category_name": { "type": "string" },
                "sort_by": { "type": "string", "enum": ["margin_pct", "markup_pct", "price", "cost", "profit_per_unit", "name"], "description": "Field to sort by (default margin_pct)." },
                "sort_order": { "type": "string", "enum": ["asc", "desc"], "description": "Sort direction (default asc)." },
                "limit": { "type": "integer", "description": "Optional max rows to return (omit or 0 for all; no maximum)." }
            }),
            &[],
        ),
        tool(
            "get_supplier_price_comparison",
            "Compare buying prices between suppliers, per item, from goods received (with or without a PO). \
             Prices and quantities are per base unit. Each item lists its suppliers cheapest first (by weighted average), \
             with last, lowest and highest price. Defaults to the last 90 days.",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "date_from": { "type": "string", "description": "YYYY-MM-DD (default 90 days before date_to)." },
                "date_to": { "type": "string", "description": "YYYY-MM-DD (default today)." },
                "search": { "type": "string", "description": "Part of an item name or SKU." },
                "supplier": { "type": "string", "description": "Only items bought from this supplier (name or id); all their suppliers are still shown." },
                "min_suppliers": { "type": "integer", "description": "Only items bought from at least this many suppliers (use 2 to compare)." }
            }),
            &[],
        ),
        tool(
            "get_purchase_history",
            "Received purchase invoices line by line (with or without a PO): date, invoice number, supplier, item, \
             unit, quantity and buying price. Newest first. Defaults to the last 90 days.",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "date_from": { "type": "string", "description": "YYYY-MM-DD (default 90 days before date_to)." },
                "date_to": { "type": "string", "description": "YYYY-MM-DD (default today)." },
                "supplier": { "type": "string", "description": "Supplier name or id." },
                "search": { "type": "string", "description": "Part of an item name or SKU." },
                "limit": { "type": "integer", "description": "Optional max lines (omit or 0 for all)." }
            }),
            &[],
        ),
        tool(
            "get_reorder_suggestions",
            "What to buy: from recent sales velocity, days of stock left and the minimum-stock level, suggests a reorder quantity \
             and estimated cost per item. suggested_qty = max(avg_daily_sales x target_days - stock, min_stock - stock, 0).",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "lookback_days": { "type": "integer", "description": "Sales window (default 30)." },
                "target_days": { "type": "integer", "description": "Days of cover to stock up to (default 14)." },
                "limit": { "type": "integer", "description": "Optional max rows to return (omit or 0 for all; no maximum)." }
            }),
            &[],
        ),
        tool(
            "get_dead_stock",
            "Items with stock on hand that have not sold for N days, with the capital (stock x cost) tied up. Biggest first.",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "days": { "type": "integer", "description": "No sale for this many days (default 90)." },
                "limit": { "type": "integer", "description": "Optional max rows to return (omit or 0 for all; no maximum)." }
            }),
            &[],
        ),
        tool(
            "get_abc_analysis",
            "ABC (Pareto) classification of items by revenue in a period: A = top items making 80% of revenue, B = next 15%, C = the rest.",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "date_from": { "type": "string", "description": "YYYY-MM-DD" },
                "date_to": { "type": "string", "description": "YYYY-MM-DD" },
                "limit": { "type": "integer", "description": "Optional max rows to return (omit or 0 for all; no maximum); class totals always cover all items." }
            }),
            &["date_from", "date_to"],
        ),
        tool(
            "get_data_quality_report",
            "Audit of catalogue problems: items without price/cost/barcode/category, price below cost, negative stock, duplicate barcodes or names. \
             Returns a count and matching items for each issue.",
            true,
            false,
            json!({
                "branch_id": { "type": "string" },
                "sample_size": { "type": "integer", "description": "Optional max rows per issue (omit or 0 for all; no maximum)." }
            }),
            &[],
        ),
        tool(
            "update_category",
            "Rename a category.",
            false,
            false,
            json!({ "category_id": { "type": "string" }, "name": { "type": "string" } }),
            &["category_id", "name"],
        ),
        tool(
            "delete_category",
            "Delete a category. Refuses when items or sub-categories still use it.",
            false,
            true,
            json!({ "category_id": { "type": "string" } }),
            &["category_id"],
        ),
        tool(
            "update_brand",
            "Rename a brand.",
            false,
            false,
            json!({ "brand_id": { "type": "string" }, "name": { "type": "string" } }),
            &["brand_id", "name"],
        ),
        tool(
            "delete_brand",
            "Delete a brand. Refuses when items still use it.",
            false,
            true,
            json!({ "brand_id": { "type": "string" } }),
            &["brand_id"],
        ),
        tool(
            "update_supplier",
            "Update a supplier. Only the fields you pass change.",
            false,
            false,
            json!({
                "supplier_id": { "type": "string" },
                "name": { "type": "string" }, "contact_person": { "type": "string" }, "phone": { "type": "string" },
                "email": { "type": "string" }, "address": { "type": "string" }, "payment_terms": { "type": "string" }, "notes": { "type": "string" }
            }),
            &["supplier_id"],
        ),
        tool(
            "toggle_supplier_active",
            "Activate or deactivate a supplier (pass `active` to set explicitly, omit to flip).",
            false,
            false,
            json!({ "supplier_id": { "type": "string" }, "active": { "type": "boolean" } }),
            &["supplier_id"],
        ),
        tool(
            "update_customer",
            "Update a customer. Only the fields you pass change.",
            false,
            false,
            json!({
                "customer_id": { "type": "string" },
                "name": { "type": "string" }, "phone": { "type": "string" }, "email": { "type": "string" },
                "address": { "type": "string" }, "region": { "type": "string" },
                "customer_tier": { "type": "string", "enum": ["regular", "member", "vip"] },
                "membership_expiry": { "type": "string", "description": "YYYY-MM-DD" }, "notes": { "type": "string" }
            }),
            &["customer_id"],
        ),
        tool(
            "toggle_customer_active",
            "Activate or deactivate a customer (pass `active` to set explicitly, omit to flip).",
            false,
            false,
            json!({ "customer_id": { "type": "string" }, "active": { "type": "boolean" } }),
            &["customer_id"],
        ),
        tool(
            "update_account",
            "Update a chart-of-accounts entry. Only the fields you pass change; system accounts keep their type and normal balance.",
            false,
            false,
            json!({
                "account_id": { "type": "string" }, "code": { "type": "string" }, "name": { "type": "string" },
                "account_type": { "type": "string", "enum": ["asset", "liability", "equity", "revenue", "expense"] },
                "parent_id": { "type": "string" }, "normal_balance": { "type": "string", "enum": ["debit", "credit"] }
            }),
            &["account_id"],
        ),
        tool(
            "delete_promo",
            "Delete a promo (deactivates it instead when it was already applied to sales).",
            false,
            true,
            json!({ "promo_id": { "type": "string" } }),
            &["promo_id"],
        ),
        tool(
            "create_purchase_order",
            "Create a purchase order (status 'sent') for a supplier. Receive it later with receive_goods_direct or in the app.",
            false,
            false,
            json!({
                "branch_id": { "type": "string" },
                "supplier_id": { "type": "string" },
                "expected_date": { "type": "string", "description": "YYYY-MM-DD" },
                "notes": { "type": "string" },
                "lines": { "type": "array", "items": { "type": "object", "properties": {
                    "item_id": { "type": "string" },
                    "unit_id": { "type": "string", "description": "Default: base unit" },
                    "qty": { "type": "number" },
                    "unit_cost": { "type": "number", "description": "Estimated cost per unit" }
                }, "required": ["item_id", "qty", "unit_cost"] } }
            }),
            &["supplier_id", "lines"],
        ),
        tool(
            "get_purchase_order_lines",
            "Lines of a purchase order with ordered/received quantities.",
            true,
            false,
            json!({ "po_id": { "type": "string" } }),
            &["po_id"],
        ),
        tool(
            "cancel_purchase_order",
            "Cancel a purchase order that has not been fully received.",
            false,
            true,
            json!({ "po_id": { "type": "string" } }),
            &["po_id"],
        ),
        tool(
            "get_file_content",
            "Read a local document on this PC as clean text: Excel (.xlsx, .xlsm, .xlsb, .xls, .ods, including HTML/XML-exported .xls), PDF, Word (.docx), OpenDocument (.odt), PowerPoint (.pptx), HTML, CSV, TSV, JSON, XML, TXT and other text files. Supports sheet selection for Excel and character pagination for large files. Use this for any spreadsheet, Office document, or PDF text extraction; for scanned/image PDFs or images, use your native visual Read/read_file tool on the same path.",
            true,
            false,
            json!({
                "path": { "type": "string", "description": "Full local file path on this PC (e.g. C:/Users/.../faktur.pdf or D:/stok.xlsx)" },
                "sheet": { "type": "string", "description": "Optional Excel worksheet name (case-insensitive) to read only that sheet" },
                "offset_chars": { "type": "integer", "description": "Starting character offset for paging large files (default 0)" },
                "max_chars": { "type": "integer", "description": "Maximum characters to return per call (default 100000, max 300000)" }
            }),
            &["path"],
        ),
    ]
}

// ─── dispatch ─────────────────────────────────────────────────────────────────

/// Returns `None` when `name` is not an extended tool so the caller can fall back.
pub async fn execute(
    pool: &SqlitePool,
    app: &AppHandle,
    name: &str,
    args: &Value,
    branch_id: &str,
) -> Option<Result<Value, String>> {
    Some(match name {
        "bulk_update_items" => bulk_update_items(pool, app, args).await,
        "get_margin_report" => margin_report(pool, args).await,
        "get_supplier_price_comparison" => supplier_comparison(pool, args, branch_id).await,
        "get_purchase_history" => purchase_history(pool, args, branch_id).await,
        "get_reorder_suggestions" => reorder_suggestions(pool, args, branch_id).await,
        "get_dead_stock" => dead_stock(pool, args, branch_id).await,
        "get_abc_analysis" => abc_analysis(pool, args, branch_id).await,
        "get_data_quality_report" => data_quality(pool, args, branch_id).await,
        "update_category" => update_category(app, args).await,
        "delete_category" => delete_category(pool, app, args).await,
        "update_brand" => update_brand(app, args).await,
        "delete_brand" => delete_brand(pool, app, args).await,
        "update_supplier" => update_supplier(pool, app, args).await,
        "toggle_supplier_active" => toggle_active(pool, app, args, "suppliers", "supplier_id").await,
        "update_customer" => update_customer(pool, app, args).await,
        "toggle_customer_active" => toggle_active(pool, app, args, "customers", "customer_id").await,
        "update_account" => update_account(pool, app, args).await,
        "delete_promo" => {
            let id = match req_str(args, "promo_id") {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            crate::commands::promos::delete_promo(id.clone(), state_of(app))
                .await
                .map(|_| json!({ "promo_id": id, "deleted": true }))
        }
        "create_purchase_order" => create_purchase_order(pool, app, args, branch_id).await,
        "get_purchase_order_lines" => {
            let id = match req_str(args, "po_id") {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            crate::commands::purchasing::get_po_lines(id, state_of(app))
                .await
                .map(|r| serde_json::to_value(r).unwrap_or_default())
        }
        "cancel_purchase_order" => {
            let id = match req_str(args, "po_id") {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            crate::commands::purchasing::cancel_purchase_order(id.clone(), state_of(app))
                .await
                .map(|_| json!({ "po_id": id, "status": "cancelled" }))
        }
        "get_file_content" => read_local_file_tool(Some(app), args),
        _ => return None,
    })
}

// ═════════════════════════════════════════════════════════════════════════════
// ITEM PATCHING (shared by update_item and bulk_update_items)
// ═════════════════════════════════════════════════════════════════════════════

const PATCH_KEYS: &[&str] = &[
    "item_id", "branch_id", "name", "sku", "barcode", "generic_name", "category_name", "brand_name",
    "category_id", "brand_id", "price", "cost_price", "wholesale_price", "min_stock", "rack_location",
    "notes", "hpp_method", "has_expiry", "requires_prescription", "item_type", "is_active",
    "unit_prices", "price_tiers", "price_tiers_unit_id",
];

/// Category / brand names resolved to ids before the transaction opens
/// (creating them needs the pool, which the open transaction would block on).
#[derive(Default)]
pub struct NameIds {
    categories: HashMap<String, Option<String>>,
    brands: HashMap<String, Option<String>>,
    /// Names that do not exist yet and were not created (dry run).
    pub pending_create: Vec<String>,
}

async fn lookup_name(pool: &SqlitePool, table: &str, name: &str) -> Result<Option<String>, String> {
    let sql = format!("SELECT id FROM {} WHERE UPPER(name) = UPPER(?) LIMIT 1", table);
    sqlx::query_scalar::<_, String>(&sql)
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())
}

pub async fn resolve_names(
    pool: &SqlitePool,
    app: &AppHandle,
    patches: &[&Value],
    create_missing: bool,
) -> Result<NameIds, String> {
    let mut out = NameIds::default();
    for p in patches {
        if let Some(n) = arg_str(p, "category_name") {
            let key = n.to_uppercase();
            if n.is_empty() || out.categories.contains_key(&key) {
                if n.is_empty() {
                    out.categories.insert(key, None);
                }
                continue;
            }
            let found = lookup_name(pool, "categories", &n).await?;
            let id = match (found, create_missing) {
                (Some(id), _) => Some(id),
                (None, true) => super::mcp::resolve_or_create_category(&n, state_of(app)).await?,
                (None, false) => {
                    out.pending_create.push(format!("category:{}", n));
                    None
                }
            };
            out.categories.insert(key, id);
        }
        if let Some(n) = arg_str(p, "brand_name") {
            let key = n.to_uppercase();
            if n.is_empty() || out.brands.contains_key(&key) {
                if n.is_empty() {
                    out.brands.insert(key, None);
                }
                continue;
            }
            let found = lookup_name(pool, "brands", &n).await?;
            let id = match (found, create_missing) {
                (Some(id), _) => Some(id),
                (None, true) => super::mcp::resolve_or_create_brand(&n, state_of(app)).await?,
                (None, false) => {
                    out.pending_create.push(format!("brand:{}", n));
                    None
                }
            };
            out.brands.insert(key, id);
        }
    }
    Ok(out)
}

enum Bind {
    S(Option<String>),
    F(f64),
    I(i64),
}

fn non_negative(v: f64, field: &str) -> Result<f64, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!("{} must be a number >= 0", field));
    }
    Ok(v)
}

fn validate_keys(patch: &Value) -> Result<(), String> {
    let obj = patch.as_object().ok_or("each update must be an object")?;
    let unknown: Vec<&str> = obj
        .keys()
        .map(|k| k.as_str())
        .filter(|k| !PATCH_KEYS.contains(k))
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown field(s): {}. Allowed: {}",
            unknown.join(", "),
            PATCH_KEYS.join(", ")
        ))
    }
}

async fn snapshot(conn: &mut SqliteConnection, item_id: &str) -> Result<Map<String, Value>, String> {
    let row = sqlx::query(
        r#"SELECT i.name, i.sku, i.barcode, i.generic_name, i.min_stock, i.cost_price, i.wholesale_price,
                  i.rack_location, i.notes, i.hpp_method, i.has_expiry, i.requires_prescription,
                  i.item_type, i.is_active,
                  (SELECT c.name FROM categories c WHERE c.id = i.category_id) AS category_name,
                  (SELECT b.name FROM brands b WHERE b.id = i.brand_id) AS brand_name,
                  (SELECT ip.price FROM item_prices ip JOIN item_units u ON u.id = ip.unit_id
                    WHERE ip.item_id = i.id AND ip.customer_tier = 'regular' AND u.is_base = 1 LIMIT 1) AS price
           FROM items i WHERE i.id = ?"#,
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| format!("Item '{}' not found", item_id))?;

    let mut m = Map::new();
    for col in ["name", "sku", "barcode", "generic_name", "rack_location", "notes", "hpp_method", "item_type", "category_name", "brand_name"] {
        let v: Option<String> = row.try_get(col).unwrap_or(None);
        m.insert(col.into(), v.map(Value::from).unwrap_or(Value::Null));
    }
    for col in ["min_stock", "cost_price", "wholesale_price", "price"] {
        let v: Option<f64> = row.try_get(col).unwrap_or(None);
        m.insert(col.into(), v.map(Value::from).unwrap_or(Value::Null));
    }
    for col in ["has_expiry", "requires_prescription", "is_active"] {
        let v: Option<i64> = row.try_get(col).unwrap_or(None);
        m.insert(col.into(), v.map(Value::from).unwrap_or(Value::Null));
    }
    Ok(m)
}

async fn base_unit(conn: &mut SqliteConnection, item_id: &str) -> Result<String, String> {
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM item_units WHERE item_id = ? ORDER BY is_base DESC, created_at ASC LIMIT 1",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| format!("Item '{}' has no unit configured", item_id))
}

async fn upsert_price(conn: &mut SqliteConnection, item_id: &str, unit_id: &str, tier: &str, price: f64) -> Result<(), String> {
    sqlx::query(
        r#"INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES (?, ?, ?, ?, ?)
           ON CONFLICT(item_id, unit_id, customer_tier) DO UPDATE SET price = excluded.price"#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(item_id)
    .bind(unit_id)
    .bind(tier)
    .bind(price)
    .execute(&mut *conn)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn change(item_id: &str, sku: &Value, name: &Value, field: &str, from: Value, to: Value) -> Value {
    let pct = match (from.as_f64(), to.as_f64()) {
        (Some(a), Some(b)) if a.abs() > f64::EPSILON => Some(round2((b - a) / a * 100.0)),
        _ => None,
    };
    let mut c = json!({ "item_id": item_id, "sku": sku, "name": name, "field": field, "from": from, "to": to });
    if let Some(p) = pct {
        c["change_pct"] = json!(p);
    }
    c
}

/// Apply one patch to one item on an open connection/transaction and return what changed.
async fn apply_patch(
    conn: &mut SqliteConnection,
    patch: &Value,
    ids: &NameIds,
) -> Result<Vec<Value>, String> {
    validate_keys(patch)?;
    let item_id = req_str(patch, "item_id")?;
    let before = snapshot(conn, &item_id).await?;

    let mut binds: Vec<(&str, Bind)> = Vec::new();

    if let Some(n) = arg_str(patch, "name") {
        if n.is_empty() {
            return Err("name cannot be empty".into());
        }
        binds.push(("name", Bind::S(Some(n))));
    }
    if let Some(n) = arg_str(patch, "sku") {
        if n.is_empty() {
            return Err("sku cannot be empty".into());
        }
        binds.push(("sku", Bind::S(Some(n))));
    }
    if let Some(n) = arg_str(patch, "barcode") {
        binds.push(("barcode", Bind::S(if n.is_empty() { None } else { Some(n) })));
    }
    if let Some(n) = arg_str(patch, "generic_name") {
        binds.push(("generic_name", Bind::S(if n.is_empty() { None } else { Some(n) })));
    }
    for (key, col) in [("rack_location", "rack_location"), ("notes", "notes"), ("item_type", "item_type")] {
        if let Some(n) = arg_str(patch, key) {
            binds.push((col, Bind::S(Some(n))));
        }
    }
    if let Some(m) = arg_str(patch, "hpp_method") {
        if !["avg", "fifo", "lifo"].contains(&m.as_str()) {
            return Err("hpp_method must be avg, fifo or lifo".into());
        }
        binds.push(("hpp_method", Bind::S(Some(m))));
    }
    if let Some(v) = arg_f64(patch, "min_stock") {
        binds.push(("min_stock", Bind::F(non_negative(v, "min_stock")?)));
    }
    if let Some(v) = arg_f64(patch, "cost_price") {
        binds.push(("cost_price", Bind::F(non_negative(v, "cost_price")?)));
    }
    if let Some(v) = arg_f64(patch, "wholesale_price") {
        binds.push(("wholesale_price", Bind::F(non_negative(v, "wholesale_price")?)));
    }
    for key in ["has_expiry", "requires_prescription", "is_active"] {
        if let Some(b) = arg_bool(patch, key) {
            binds.push((key, Bind::I(b as i64)));
        }
    }
    if let Some(n) = arg_str(patch, "category_name") {
        let id = ids.categories.get(&n.to_uppercase()).cloned().flatten();
        if !n.is_empty() && id.is_none() {
            // Dry run with a category that would be created: nothing to bind yet.
        } else {
            binds.push(("category_id", Bind::S(id)));
        }
    } else if let Some(id) = arg_str(patch, "category_id") {
        binds.push(("category_id", Bind::S(if id.is_empty() { None } else { Some(id) })));
    }
    if let Some(n) = arg_str(patch, "brand_name") {
        let id = ids.brands.get(&n.to_uppercase()).cloned().flatten();
        if !n.is_empty() && id.is_none() {
        } else {
            binds.push(("brand_id", Bind::S(id)));
        }
    } else if let Some(id) = arg_str(patch, "brand_id") {
        binds.push(("brand_id", Bind::S(if id.is_empty() { None } else { Some(id) })));
    }

    if !binds.is_empty() {
        let mut qb = QueryBuilder::<Sqlite>::new("UPDATE items SET ");
        for (i, (col, b)) in binds.into_iter().enumerate() {
            if i > 0 {
                qb.push(", ");
            }
            qb.push(col).push(" = ");
            match b {
                Bind::S(v) => qb.push_bind(v),
                Bind::F(v) => qb.push_bind(v),
                Bind::I(v) => qb.push_bind(v),
            };
        }
        qb.push(", updated_at = datetime('now') WHERE id = ").push_bind(item_id.clone());
        qb.build().execute(&mut *conn).await.map_err(|e| e.to_string())?;
    }

    let mut extra: Vec<(String, Value, Value)> = Vec::new();

    if let Some(price) = arg_f64(patch, "price") {
        let unit = base_unit(conn, &item_id).await?;
        upsert_price(conn, &item_id, &unit, "regular", non_negative(price, "price")?).await?;
    }

    if let Some(list) = patch.get("unit_prices").and_then(|v| v.as_array()) {
        for entry in list {
            let tier = arg_str(entry, "customer_tier").filter(|s| !s.is_empty()).unwrap_or_else(|| "regular".into());
            if !["regular", "member", "vip"].contains(&tier.as_str()) {
                return Err(format!("unit_prices: invalid customer_tier '{}'", tier));
            }
            let want_delete = entry.get("delete").and_then(|v| v.as_bool()).unwrap_or(false)
                || entry.get("price").is_some_and(|v| v.is_null());
            let unit_id = if let Some(u) = arg_str(entry, "unit_id").filter(|s| !s.is_empty()) {
                u
            } else if let Some(un) = arg_str(entry, "unit_name").filter(|s| !s.is_empty()) {
                sqlx::query_scalar::<_, String>("SELECT id FROM item_units WHERE item_id = ? AND UPPER(unit_name) = UPPER(?)")
                    .bind(&item_id)
                    .bind(&un)
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("unit '{}' not found on this item", un))?
            } else {
                base_unit(conn, &item_id).await?
            };
            let owns: Option<String> = sqlx::query_scalar("SELECT unit_name FROM item_units WHERE id = ? AND item_id = ?")
                .bind(&unit_id)
                .bind(&item_id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
            let unit_name = owns.ok_or_else(|| format!("unit '{}' does not belong to this item", unit_id))?;
            let old: Option<f64> = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id = ? AND unit_id = ? AND customer_tier = ?")
                .bind(&item_id)
                .bind(&unit_id)
                .bind(&tier)
                .fetch_optional(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
            if want_delete {
                if old.is_some() {
                    sqlx::query("DELETE FROM item_prices WHERE item_id = ? AND unit_id = ? AND customer_tier = ?")
                        .bind(&item_id)
                        .bind(&unit_id)
                        .bind(&tier)
                        .execute(&mut *conn)
                        .await
                        .map_err(|e| e.to_string())?;
                    extra.push((
                        format!("unit_price[{}/{}]", unit_name, tier),
                        old.map(Value::from).unwrap_or(Value::Null),
                        Value::Null,
                    ));
                }
            } else {
                let price = non_negative(arg_f64(entry, "price").ok_or("unit_prices: price is required (or pass price: null / delete: true to remove)")?, "unit_prices.price")?;
                upsert_price(conn, &item_id, &unit_id, &tier, price).await?;
                extra.push((
                    format!("unit_price[{}/{}]", unit_name, tier),
                    old.map(Value::from).unwrap_or(Value::Null),
                    json!(price),
                ));
            }
        }
    }

    if let Some(tiers) = patch.get("price_tiers").and_then(|v| v.as_array()) {
        let unit_id = match arg_str(patch, "price_tiers_unit_id").filter(|s| !s.is_empty()) {
            Some(u) => u,
            None => base_unit(conn, &item_id).await?,
        };
        let mut parsed = Vec::new();
        for t in tiers {
            let max_qty = arg_f64(t, "max_qty").ok_or("price_tiers: max_qty is required")?;
            let price = arg_f64(t, "price").ok_or("price_tiers: price is required")?;
            if !max_qty.is_finite() || max_qty <= 0.0 || !price.is_finite() || price <= 0.0 {
                return Err("price_tiers: max_qty and price must be > 0".into());
            }
            parsed.push((max_qty, price));
        }
        let old_rows = sqlx::query("SELECT max_qty, price FROM item_price_tiers WHERE item_id = ? AND deleted_at IS NULL ORDER BY tier_level ASC")
            .bind(&item_id)
            .fetch_all(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;
        let old: Vec<Value> = old_rows
            .iter()
            .map(|r| json!({ "max_qty": r.get::<f64, _>("max_qty"), "price": r.get::<f64, _>("price") }))
            .collect();
        sqlx::query("DELETE FROM item_price_tiers WHERE item_id = ?")
            .bind(&item_id)
            .execute(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;
        for (idx, (max_qty, price)) in parsed.iter().enumerate() {
            sqlx::query("INSERT INTO item_price_tiers (id, item_id, unit_id, tier_level, max_qty, price) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(Uuid::new_v4().to_string())
                .bind(&item_id)
                .bind(&unit_id)
                .bind((idx + 1) as i64)
                .bind(max_qty)
                .bind(price)
                .execute(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
        }
        let new: Vec<Value> = parsed.iter().map(|(q, p)| json!({ "max_qty": q, "price": p })).collect();
        extra.push(("price_tiers".into(), json!(old), json!(new)));
    }

    let after = snapshot(conn, &item_id).await?;
    let sku = before.get("sku").cloned().unwrap_or(Value::Null);
    let name = before.get("name").cloned().unwrap_or(Value::Null);
    let mut changes = Vec::new();
    for (k, new_v) in after.iter() {
        let old_v = before.get(k).cloned().unwrap_or(Value::Null);
        let same = match (old_v.as_f64(), new_v.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() < 0.0001,
            _ => old_v == *new_v,
        };
        if !same {
            changes.push(change(&item_id, &sku, &name, k, old_v, new_v.clone()));
        }
    }
    for (field, from, to) in extra {
        if from != to {
            changes.push(change(&item_id, &sku, &name, &field, from, to));
        }
    }
    Ok(changes)
}

/// Single-item update used by the `update_item` tool in mcp.rs.
pub async fn update_one_item(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let ids = resolve_names(pool, app, &[args], true).await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let changes = match apply_patch(&mut tx, args, &ids).await {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.rollback().await;
            return Err(e);
        }
    };
    tx.commit().await.map_err(|e| e.to_string())?;
    let item_id = req_str(args, "item_id")?;
    let detail = crate::commands::items::get_item(item_id, state_of(app)).await?;
    let mut out = serde_json::to_value(detail).unwrap_or_default();
    out["changes"] = json!(changes);
    out["changed_fields"] = json!(changes.len());
    Ok(out)
}

// ═════════════════════════════════════════════════════════════════════════════
// BULK UPDATE
// ═════════════════════════════════════════════════════════════════════════════

fn round_value(v: f64, round_to: f64, mode: &str) -> f64 {
    if round_to <= 0.0 {
        return round2(v);
    }
    let q = v / round_to;
    let q = match mode {
        "up" => q.ceil(),
        "down" => q.floor(),
        _ => q.round(),
    };
    q * round_to
}

async fn bulk_update_items(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let has_updates = args.get("updates").map(|v| !v.is_null()).unwrap_or(false);
    let has_adjust = args.get("adjust").map(|v| !v.is_null()).unwrap_or(false);
    match (has_updates, has_adjust) {
        (true, false) => bulk_updates(pool, app, args).await,
        (false, true) => bulk_adjust(pool, args).await,
        _ => Err("Provide exactly one of `updates` (list of per-item patches) or `adjust` (rule + filter).".into()),
    }
}

async fn savepoint_begin(tx: &mut SqliteConnection) -> Result<(), String> {
    sqlx::query("SAVEPOINT bulk_item").execute(&mut *tx).await.map_err(|e| e.to_string())?;
    Ok(())
}
async fn savepoint_release(tx: &mut SqliteConnection) {
    let _ = sqlx::query("RELEASE bulk_item").execute(&mut *tx).await;
}
async fn savepoint_rollback(tx: &mut SqliteConnection) {
    let _ = sqlx::query("ROLLBACK TO bulk_item").execute(&mut *tx).await;
    let _ = sqlx::query("RELEASE bulk_item").execute(&mut *tx).await;
}

fn finish_report(
    mode: &str,
    dry_run: bool,
    matched: usize,
    changes: Vec<Value>,
    changed_items: usize,
    skipped: Vec<Value>,
    errors: Vec<Value>,
    notes: Vec<String>,
) -> Value {
    let total_changes = changes.len();
    json!({
        "mode": mode,
        "dry_run": dry_run,
        "applied": !dry_run,
        "message": if dry_run { "DRY RUN: nothing was saved. Repeat with dry_run=false to apply." } else { "Changes saved." },
        "matched_items": matched,
        "changed_items": changed_items,
        "unchanged_items": matched.saturating_sub(changed_items).saturating_sub(skipped.len()).saturating_sub(errors.len()),
        "skipped_count": skipped.len(),
        "error_count": errors.len(),
        "changes_total": total_changes,
        "changes_truncated": false,
        "changes": changes,
        "skipped": skipped,
        "errors": errors,
        "notes": notes
    })
}

async fn bulk_updates(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let list = args.get("updates").and_then(|v| v.as_array()).ok_or("updates must be an array")?;
    if list.is_empty() {
        return Err("updates is empty".into());
    }
    let dry_run = arg_bool(args, "dry_run").unwrap_or(false);
    let refs: Vec<&Value> = list.iter().collect();
    let ids = resolve_names(pool, app, &refs, !dry_run).await?;

    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mut all_changes = Vec::new();
    let mut changed_items = 0usize;
    let mut errors = Vec::new();
    let mut seen = HashSet::new();

    for (idx, patch) in list.iter().enumerate() {
        let item_id = arg_str(patch, "item_id").unwrap_or_default();
        if !item_id.is_empty() && !seen.insert(item_id.clone()) {
            errors.push(json!({ "index": idx, "item_id": item_id, "error": "duplicate item_id in this batch" }));
            continue;
        }
        savepoint_begin(&mut tx).await?;
        match apply_patch(&mut tx, patch, &ids).await {
            Ok(changes) => {
                savepoint_release(&mut tx).await;
                if !changes.is_empty() {
                    changed_items += 1;
                }
                all_changes.extend(changes);
            }
            Err(e) => {
                savepoint_rollback(&mut tx).await;
                errors.push(json!({ "index": idx, "item_id": item_id, "error": e }));
            }
        }
    }

    if dry_run {
        tx.rollback().await.map_err(|e| e.to_string())?;
    } else {
        tx.commit().await.map_err(|e| e.to_string())?;
    }
    let notes: Vec<String> = ids
        .pending_create
        .iter()
        .map(|n| format!("{} does not exist yet and would be created on apply", n))
        .collect();
    Ok(finish_report("updates", dry_run, list.len(), all_changes, changed_items, vec![], errors, notes))
}

async fn bulk_adjust(pool: &SqlitePool, args: &Value) -> Result<Value, String> {
    let adj = args.get("adjust").ok_or("adjust is required")?;
    let dry_run = arg_bool(args, "dry_run").unwrap_or(true);

    let target = req_str(adj, "target")?;
    if !["price", "wholesale_price", "cost_price"].contains(&target.as_str()) {
        return Err("adjust.target must be price, wholesale_price or cost_price".into());
    }
    let base = arg_str(adj, "base").filter(|s| !s.is_empty()).unwrap_or_else(|| "self".into());
    if !["self", "cost_price", "avg_hpp"].contains(&base.as_str()) {
        return Err("adjust.base must be self, cost_price or avg_hpp".into());
    }
    let ops: Vec<(&str, f64)> = ["multiplier", "percent", "add", "set"]
        .iter()
        .filter_map(|k| arg_f64(adj, k).map(|v| (*k, v)))
        .collect();
    if ops.len() != 1 {
        return Err("adjust needs exactly one of multiplier, percent, add, set".into());
    }
    let (op, op_val) = ops[0];
    if !op_val.is_finite() {
        return Err("adjust value must be a finite number".into());
    }
    if op == "multiplier" && op_val < 0.0 {
        return Err("multiplier cannot be negative".into());
    }
    let round_to = arg_f64(adj, "round_to").unwrap_or(0.0).max(0.0);
    let round_mode = arg_str(adj, "round_mode").unwrap_or_else(|| "nearest".into());
    if !["nearest", "up", "down"].contains(&round_mode.as_str()) {
        return Err("round_mode must be nearest, up or down".into());
    }

    // ── select the items ──
    let filter = adj.get("filter").cloned().unwrap_or_else(|| json!({}));
    let mut qb = QueryBuilder::<Sqlite>::new(
        r#"SELECT i.id, i.sku, i.name, i.cost_price, i.wholesale_price, bu.id AS unit_id,
                  (SELECT ip.price FROM item_prices ip WHERE ip.item_id = i.id AND ip.unit_id = bu.id AND ip.customer_tier = 'regular') AS price"#,
    );
    if base == "avg_hpp" {
        qb.push(", COALESCE((SELECT sl.hpp_value FROM stock_ledger sl WHERE sl.item_id = i.id AND sl.hpp_value IS NOT NULL AND sl.hpp_value > 0 ORDER BY sl.created_at DESC LIMIT 1), NULLIF(i.cost_price, 0.0), 0.0) AS avg_hpp");
    }
    qb.push(" FROM items i LEFT JOIN item_units bu ON bu.item_id = i.id AND bu.is_base = 1 WHERE 1 = 1");
    if !arg_bool(&filter, "include_inactive").unwrap_or(false) {
        qb.push(" AND i.is_active = 1");
    }
    let mut filter_desc: Vec<String> = Vec::new();
    if let Some(cn) = arg_str(&filter, "category_name").filter(|s| !s.is_empty()) {
        let id = lookup_name(pool, "categories", &cn).await?.ok_or_else(|| format!("category '{}' not found", cn))?;
        qb.push(" AND i.category_id = ").push_bind(id);
        filter_desc.push(format!("category={}", cn));
    }
    if let Some(bn) = arg_str(&filter, "brand_name").filter(|s| !s.is_empty()) {
        let id = lookup_name(pool, "brands", &bn).await?.ok_or_else(|| format!("brand '{}' not found", bn))?;
        qb.push(" AND i.brand_id = ").push_bind(id);
        filter_desc.push(format!("brand={}", bn));
    }
    if let Some(s) = arg_str(&filter, "search").filter(|s| !s.is_empty()) {
        let like = format!("%{}%", s);
        qb.push(" AND (i.name LIKE ").push_bind(like.clone());
        qb.push(" OR i.sku LIKE ").push_bind(like.clone());
        qb.push(" OR i.barcode LIKE ").push_bind(like);
        qb.push(")");
        filter_desc.push(format!("search={}", s));
    }
    if let Some(list) = filter.get("item_ids").and_then(|v| v.as_array()) {
        let wanted: Vec<String> = list.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect();
        if wanted.is_empty() {
            return Err("filter.item_ids is empty".into());
        }
        qb.push(" AND i.id IN (");
        let mut sep = qb.separated(", ");
        for id in wanted {
            sep.push_bind(id);
        }
        qb.push(")");
        filter_desc.push("item_ids".into());
    }
    if arg_bool(&filter, "only_in_stock").unwrap_or(false) {
        qb.push(" AND COALESCE((SELECT SUM(CASE s2.direction WHEN 'in' THEN s2.qty_change WHEN 'out' THEN -s2.qty_change ELSE 0.0 END) FROM stock_ledger s2 WHERE s2.item_id = i.id), 0.0) > 0");
        filter_desc.push("only_in_stock".into());
    }
    if filter_desc.is_empty() {
        // A rule with no filter touches the whole catalogue; make that explicit, not accidental.
        if !arg_bool(&filter, "all").unwrap_or(false) {
            return Err("adjust.filter is empty, which would change EVERY active item. Add a filter, or set adjust.filter.all=true to confirm.".into());
        }
    }
    qb.push(" ORDER BY i.name ASC");
    let rows = qb.build().fetch_all(pool).await.map_err(|e| e.to_string())?;

    // ── compute ──
    struct Plan {
        id: String,
        sku: Value,
        name: Value,
        unit_id: Option<String>,
        old: f64,
        new: f64,
    }
    let mut plans: Vec<Plan> = Vec::new();
    let mut skipped = Vec::new();
    let mut unchanged = 0usize;
    for r in &rows {
        let id: String = r.get("id");
        let sku = Value::from(r.get::<String, _>("sku"));
        let name = Value::from(r.get::<String, _>("name"));
        let unit_id: Option<String> = r.try_get("unit_id").unwrap_or(None);
        let cost: f64 = r.try_get::<Option<f64>, _>("cost_price").unwrap_or(None).unwrap_or(0.0);
        let whole: f64 = r.try_get::<Option<f64>, _>("wholesale_price").unwrap_or(None).unwrap_or(0.0);
        let price: Option<f64> = r.try_get("price").unwrap_or(None);
        let old = match target.as_str() {
            "price" => price.unwrap_or(0.0),
            "wholesale_price" => whole,
            _ => cost,
        };
        let base_val = match base.as_str() {
            "cost_price" => cost,
            "avg_hpp" => r.try_get::<Option<f64>, _>("avg_hpp").unwrap_or(None).unwrap_or(0.0),
            _ => old,
        };
        if target == "price" && unit_id.is_none() {
            skipped.push(json!({ "item_id": id, "sku": sku, "name": name, "reason": "item has no base unit" }));
            continue;
        }
        if op != "set" && op != "add" && base != "self" && base_val <= 0.0 {
            skipped.push(json!({ "item_id": id, "sku": sku, "name": name, "reason": format!("{} is 0 or missing, cannot compute from it", base) }));
            continue;
        }
        let raw = match op {
            "multiplier" => base_val * op_val,
            "percent" => base_val * (1.0 + op_val / 100.0),
            "add" => base_val + op_val,
            _ => op_val,
        };
        let new = round_value(raw.max(0.0), round_to, &round_mode);
        if (new - old).abs() < 0.005 {
            unchanged += 1;
            continue;
        }
        plans.push(Plan { id, sku, name, unit_id, old, new });
    }

    // ── apply (rolled back on dry run) ──
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mut changes = Vec::new();
    let mut errors = Vec::new();
    for p in &plans {
        savepoint_begin(&mut tx).await?;
        let res: Result<(), String> = async {
            match target.as_str() {
                "price" => upsert_price(&mut tx, &p.id, p.unit_id.as_deref().unwrap_or(""), "regular", p.new).await,
                "wholesale_price" => sqlx::query("UPDATE items SET wholesale_price = ?, updated_at = datetime('now') WHERE id = ?")
                    .bind(p.new)
                    .bind(&p.id)
                    .execute(&mut *tx)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                _ => sqlx::query("UPDATE items SET cost_price = ?, updated_at = datetime('now') WHERE id = ?")
                    .bind(p.new)
                    .bind(&p.id)
                    .execute(&mut *tx)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        }
        .await;
        match res {
            Ok(()) => {
                savepoint_release(&mut tx).await;
                changes.push(change(&p.id, &p.sku, &p.name, &target, json!(p.old), json!(p.new)));
            }
            Err(e) => {
                savepoint_rollback(&mut tx).await;
                errors.push(json!({ "item_id": p.id, "error": e }));
            }
        }
    }
    if dry_run {
        tx.rollback().await.map_err(|e| e.to_string())?;
    } else {
        tx.commit().await.map_err(|e| e.to_string())?;
    }

    let sum_old: f64 = plans.iter().map(|p| p.old).sum();
    let sum_new: f64 = plans.iter().map(|p| p.new).sum();
    let changed = changes.len();
    let mut report = finish_report("adjust", dry_run, rows.len(), changes, changed, skipped, errors, vec![]);
    report["rule"] = json!({
        "target": target, "base": base, "operation": op, "value": op_val,
        "round_to": round_to, "round_mode": round_mode, "filter": filter_desc
    });
    report["unchanged_items"] = json!(unchanged);
    report["sum_before"] = json!(round2(sum_old));
    report["sum_after"] = json!(round2(sum_new));
    Ok(report)
}

// ═════════════════════════════════════════════════════════════════════════════
// ANALYTICS
// ═════════════════════════════════════════════════════════════════════════════

const BASE_PRICE_SQL: &str = "(SELECT ip.price FROM item_prices ip JOIN item_units bu ON bu.id = ip.unit_id WHERE ip.item_id = i.id AND ip.customer_tier = 'regular' AND bu.is_base = 1 LIMIT 1)";
const HPP_SQL: &str = "COALESCE((SELECT sl.hpp_value FROM stock_ledger sl WHERE sl.item_id = i.id AND sl.hpp_value IS NOT NULL AND sl.hpp_value > 0 ORDER BY sl.created_at DESC LIMIT 1), NULLIF(i.cost_price, 0.0), 0.0)";
const STOCK_BRANCH_SQL: &str = "COALESCE((SELECT SUM(CASE s2.direction WHEN 'in' THEN s2.qty_change WHEN 'out' THEN -s2.qty_change ELSE 0.0 END) FROM stock_ledger s2 WHERE s2.item_id = i.id AND s2.branch_id = ?), 0.0)";

fn f(row: &sqlx::sqlite::SqliteRow, col: &str) -> f64 {
    row.try_get::<Option<f64>, _>(col).unwrap_or(None).unwrap_or(0.0)
}
fn st(row: &sqlx::sqlite::SqliteRow, col: &str) -> String {
    row.try_get::<Option<String>, _>(col).unwrap_or(None).unwrap_or_default()
}

async fn margin_report(pool: &SqlitePool, args: &Value) -> Result<Value, String> {
    let basis = arg_str(args, "basis").filter(|s| !s.is_empty()).unwrap_or_else(|| "avg_hpp".into());
    if !["avg_hpp", "cost_price"].contains(&basis.as_str()) {
        return Err("basis must be avg_hpp or cost_price".into());
    }
    let sort_by = arg_str(args, "sort_by")
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "margin_pct".into());
    if !["margin_pct", "markup_pct", "price", "cost", "profit_per_unit", "name"].contains(&sort_by.as_str()) {
        return Err("sort_by must be margin_pct, markup_pct, price, cost, profit_per_unit or name".into());
    }
    let sort_order = arg_str(args, "sort_order")
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "asc".into());
    if !["asc", "desc"].contains(&sort_order.as_str()) {
        return Err("sort_order must be asc or desc".into());
    }
    let limit = opt_limit(args);
    let max_m = arg_f64(args, "max_margin_pct");
    let min_m = arg_f64(args, "min_margin_pct");
    let target_m = arg_f64(args, "target_margin_pct");
    if let Some(t) = target_m {
        if !(0.0..100.0).contains(&t) {
            return Err("target_margin_pct must be >= 0 and < 100".into());
        }
    }
    let round_to = arg_f64(args, "round_to").unwrap_or(100.0).max(0.0);

    let mut sql = format!(
        "SELECT i.id, i.sku, i.name, i.cost_price, {price} AS price, {hpp} AS avg_hpp, c.name AS category_name \
         FROM items i LEFT JOIN categories c ON c.id = i.category_id WHERE i.is_active = 1",
        price = BASE_PRICE_SQL,
        hpp = HPP_SQL
    );
    let cat = arg_str(args, "category_name").filter(|s| !s.is_empty());
    if cat.is_some() {
        sql.push_str(" AND UPPER(c.name) = UPPER(?)");
    }
    let mut q = sqlx::query(&sql);
    if let Some(c) = &cat {
        q = q.bind(c);
    }
    let rows = q.fetch_all(pool).await.map_err(|e| e.to_string())?;

    let (mut no_price, mut no_cost, mut negative, mut analysed) = (0, 0, 0, 0);
    let (mut margin_sum, mut below_cost_value) = (0.0, 0.0);
    let mut listed: Vec<Value> = Vec::new();
    for r in &rows {
        let price = f(r, "price");
        let cost = if basis == "cost_price" { f(r, "cost_price") } else { f(r, "avg_hpp") };
        if price <= 0.0 {
            no_price += 1;
            continue;
        }
        if cost <= 0.0 {
            no_cost += 1;
            continue;
        }
        analysed += 1;
        let margin = (price - cost) / price * 100.0;
        let markup = (price - cost) / cost * 100.0;
        margin_sum += margin;
        if margin < 0.0 {
            negative += 1;
            below_cost_value += cost - price;
        }
        if max_m.map(|m| margin > m).unwrap_or(false) || min_m.map(|m| margin < m).unwrap_or(false) {
            continue;
        }
        let mut row = json!({
            "item_id": r.get::<String, _>("id"), "sku": st(r, "sku"), "name": st(r, "name"),
            "category": st(r, "category_name"),
            "price": price, "cost": cost, "profit_per_unit": round2(price - cost),
            "margin_pct": round2(margin), "markup_pct": round2(markup)
        });
        if let Some(t) = target_m {
            let raw = cost / (1.0 - t / 100.0);
            let sugg = if round_to > 0.0 { (raw / round_to).ceil() * round_to } else { round2(raw) };
            row["suggested_price"] = json!(sugg);
            row["price_change_needed"] = json!(round2(sugg - price));
        }
        listed.push(row);
    }
    let desc = sort_order == "desc";
    listed.sort_by(|a, b| {
        let ord = if sort_by == "name" {
            let na = a["name"].as_str().unwrap_or_default().to_lowercase();
            let nb = b["name"].as_str().unwrap_or_default().to_lowercase();
            na.cmp(&nb)
        } else {
            let va = a[sort_by.as_str()].as_f64().unwrap_or(0.0);
            let vb = b[sort_by.as_str()].as_f64().unwrap_or(0.0);
            va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal)
        };
        let ord = if desc { ord.reverse() } else { ord };
        ord.then_with(|| a["name"].as_str().unwrap_or_default().cmp(b["name"].as_str().unwrap_or_default()))
    });
    let matched = listed.len();
    if let Some(n) = limit {
        listed.truncate(n);
    }
    Ok(json!({
        "basis": basis,
        "sort_by": sort_by,
        "sort_order": sort_order,
        "summary": {
            "items_total": rows.len(),
            "items_analysed": analysed,
            "avg_margin_pct": if analysed > 0 { round2(margin_sum / analysed as f64) } else { 0.0 },
            "selling_below_cost": negative,
            "loss_per_unit_if_all_sold_below_cost": round2(below_cost_value),
            "missing_price": no_price,
            "missing_cost": no_cost
        },
        "matched": matched,
        "items": listed
    }))
}

/// `date_from`/`date_to` as given, else the last 90 days up to today.
async fn purchase_range(pool: &SqlitePool, args: &Value) -> Result<(String, String), String> {
    let given = |key: &str| arg_str(args, key).filter(|s| !s.is_empty());
    let (from, to): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT date(COALESCE(?, date(COALESCE(?, date('now','localtime')), '-90 days'))), \
                date(COALESCE(?, date('now','localtime')))",
    )
    .bind(given("date_from"))
    .bind(given("date_to"))
    .bind(given("date_to"))
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    from.zip(to).ok_or_else(|| "date_from and date_to must be YYYY-MM-DD".to_string())
}

fn matches_text(needle: &Option<String>, haystack: &[&str]) -> bool {
    needle.as_ref().is_none_or(|n| haystack.iter().any(|h| h.to_lowercase().contains(n)))
}

fn matches_supplier(wanted: &Option<String>, id: &str, name: &str) -> bool {
    wanted.as_ref().is_none_or(|w| id.to_lowercase() == *w || name.to_lowercase().contains(w))
}

fn lowercase_arg(args: &Value, key: &str) -> Option<String> {
    arg_str(args, key).filter(|s| !s.is_empty()).map(|s| s.to_lowercase())
}

async fn supplier_comparison(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let (from, to) = purchase_range(pool, args).await?;
    let rows = crate::commands::reports::supplier_price_rows(pool, branch_id, &from, &to).await?;
    let search = lowercase_arg(args, "search");
    let supplier = lowercase_arg(args, "supplier");
    let min_suppliers = args.get("min_suppliers").and_then(|v| v.as_i64()).unwrap_or(1).max(1) as usize;

    // Rows arrive grouped by item with the cheapest supplier first.
    let items: Vec<Value> = rows
        .chunk_by(|a, b| a.item_id == b.item_id)
        .filter(|group| group.len() >= min_suppliers)
        .filter(|group| matches_text(&search, &[&group[0].item_name, &group[0].sku]))
        .filter(|group| group.iter().any(|r| matches_supplier(&supplier, &r.supplier_id, &r.supplier_name)))
        .map(|group| {
            let cheapest = &group[0];
            let dearest = &group[group.len() - 1];
            json!({
                "item_id": cheapest.item_id,
                "name": cheapest.item_name,
                "sku": cheapest.sku,
                "unit": cheapest.unit_name,
                "supplier_count": group.len(),
                "cheapest_supplier": cheapest.supplier_name,
                "price_gap_pct": ((dearest.avg_price / cheapest.avg_price - 1.0) * 1000.0).round() / 10.0,
                "suppliers": group,
            })
        })
        .collect();

    Ok(json!({ "date_from": from, "date_to": to, "total": items.len(), "items": items }))
}

async fn purchase_history(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let (from, to) = purchase_range(pool, args).await?;
    let mut lines = crate::commands::reports::purchase_history_rows(pool, branch_id, &from, &to).await?;
    let search = lowercase_arg(args, "search");
    let supplier = lowercase_arg(args, "supplier");
    lines.retain(|r| {
        matches_supplier(&supplier, &r.supplier_id, &r.supplier_name) && matches_text(&search, &[&r.item_name, &r.sku])
    });
    let total = lines.len();
    if let Some(limit) = args.get("limit").and_then(|v| v.as_u64()).filter(|n| *n > 0) {
        lines.truncate(limit as usize);
    }
    Ok(json!({ "date_from": from, "date_to": to, "total": total, "lines": lines }))
}

async fn reorder_suggestions(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let lookback = args.get("lookback_days").and_then(|v| v.as_i64()).unwrap_or(30).max(1);
    let target_days = args.get("target_days").and_then(|v| v.as_i64()).unwrap_or(14).max(1);
    let limit = opt_limit(args);
    let sql = format!(
        "SELECT i.id, i.sku, i.name, i.min_stock, {hpp} AS avg_hpp, {stock} AS stock, \
         COALESCE((SELECT SUM(CASE s3.direction WHEN 'out' THEN s3.qty_change ELSE -s3.qty_change END) FROM stock_ledger s3 \
                   WHERE s3.item_id = i.id AND s3.branch_id = ? AND s3.source_type IN ('sale','sale_return') \
                   AND s3.created_at >= datetime('now','localtime', ?)), 0.0) AS sold \
         FROM items i WHERE i.is_active = 1",
        hpp = HPP_SQL,
        stock = STOCK_BRANCH_SQL
    );
    let rows = sqlx::query(&sql)
        .bind(branch_id)
        .bind(branch_id)
        .bind(format!("-{} days", lookback))
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut out: Vec<Value> = Vec::new();
    let mut total_cost = 0.0;
    for r in &rows {
        let stock = f(r, "stock");
        let min_stock = f(r, "min_stock");
        let sold = f(r, "sold").max(0.0);
        let daily = sold / lookback as f64;
        let by_velocity = daily * target_days as f64 - stock;
        let by_min = min_stock - stock;
        let suggest = by_velocity.max(by_min).max(0.0).ceil();
        if suggest <= 0.0 {
            continue;
        }
        let cost = f(r, "avg_hpp");
        let est = suggest * cost;
        total_cost += est;
        let cover = if daily > 0.0 { Some(round2(stock.max(0.0) / daily)) } else { None };
        out.push(json!({
            "item_id": r.get::<String, _>("id"), "sku": st(r, "sku"), "name": st(r, "name"),
            "stock": round2(stock), "min_stock": min_stock,
            "sold_in_window": round2(sold), "avg_daily_sales": round2(daily),
            "days_of_cover": cover,
            "reason": if stock <= 0.0 { "out_of_stock" } else if stock <= min_stock { "below_min_stock" } else { "low_cover" },
            "suggested_qty": suggest, "unit_cost": round2(cost), "estimated_cost": round2(est)
        }));
    }
    // Most urgent first: out of stock / least cover, then those with no sales data.
    out.sort_by(|a, b| {
        let ka = a["days_of_cover"].as_f64().unwrap_or(f64::MAX);
        let kb = b["days_of_cover"].as_f64().unwrap_or(f64::MAX);
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let total_items = out.len();
    if let Some(n) = limit {
        out.truncate(n);
    }
    Ok(json!({
        "branch_id": branch_id, "lookback_days": lookback, "target_days": target_days,
        "summary": { "items_to_reorder": total_items, "estimated_total_cost": round2(total_cost) },
        "items": out
    }))
}

async fn dead_stock(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let days = args.get("days").and_then(|v| v.as_i64()).unwrap_or(90).max(1);
    let limit = opt_limit(args);
    let sql = format!(
        "SELECT i.id, i.sku, i.name, {hpp} AS avg_hpp, {stock} AS stock, \
         (SELECT MAX(s4.created_at) FROM stock_ledger s4 WHERE s4.item_id = i.id AND s4.branch_id = ? AND s4.source_type = 'sale') AS last_sale \
         FROM items i WHERE i.is_active = 1",
        hpp = HPP_SQL,
        stock = STOCK_BRANCH_SQL
    );
    let rows = sqlx::query(&sql)
        .bind(branch_id)
        .bind(branch_id)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    let cutoff = chrono::Local::now() - chrono::Duration::days(days);
    let cutoff_s = cutoff.format("%Y-%m-%d %H:%M:%S").to_string();

    let mut out = Vec::new();
    let mut capital = 0.0;
    for r in &rows {
        let stock = f(r, "stock");
        if stock <= 0.0 {
            continue;
        }
        let last: Option<String> = r.try_get("last_sale").unwrap_or(None);
        if last.as_deref().map(|l| l >= cutoff_s.as_str()).unwrap_or(false) {
            continue;
        }
        let cost = f(r, "avg_hpp");
        let value = stock * cost;
        capital += value;
        out.push(json!({
            "item_id": r.get::<String, _>("id"), "sku": st(r, "sku"), "name": st(r, "name"),
            "stock": round2(stock), "unit_cost": round2(cost), "capital_tied": round2(value),
            "last_sale_at": last
        }));
    }
    out.sort_by(|a, b| b["capital_tied"].as_f64().partial_cmp(&a["capital_tied"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    let n = out.len();
    if let Some(lim) = limit {
        out.truncate(lim);
    }
    Ok(json!({
        "branch_id": branch_id, "no_sale_for_days": days,
        "summary": { "dead_items": n, "capital_tied": round2(capital) },
        "items": out
    }))
}

async fn abc_analysis(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let df = req_str(args, "date_from")?;
    let dt = req_str(args, "date_to")?;
    let limit = opt_limit(args);
    let rows = sqlx::query(
        r#"SELECT i.id, i.sku, i.name, SUM(sl.qty) AS qty, SUM(sl.subtotal) AS revenue,
                  SUM(sl.subtotal - sl.qty * sl.hpp_value) AS profit
           FROM sale_lines sl
           JOIN sales s ON s.id = sl.sale_id
           JOIN items i ON i.id = sl.item_id
           WHERE s.branch_id = ? AND s.status = 'completed'
             AND date(s.created_at) BETWEEN date(?) AND date(?)
           GROUP BY sl.item_id
           ORDER BY revenue DESC"#,
    )
    .bind(branch_id)
    .bind(&df)
    .bind(&dt)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let total: f64 = rows.iter().map(|r| f(r, "revenue")).sum();
    let mut cum = 0.0;
    let mut classes: HashMap<&str, (usize, f64, f64)> = HashMap::new();
    let mut listed = Vec::new();
    for r in &rows {
        let rev = f(r, "revenue");
        let class = if total <= 0.0 {
            "C"
        } else if cum / total < 0.80 {
            "A"
        } else if cum / total < 0.95 {
            "B"
        } else {
            "C"
        };
        cum += rev;
        let e = classes.entry(class).or_insert((0, 0.0, 0.0));
        e.0 += 1;
        e.1 += rev;
        e.2 += f(r, "profit");
        if limit.map_or(true, |n| listed.len() < n) {
            listed.push(json!({
                "item_id": r.get::<String, _>("id"), "sku": st(r, "sku"), "name": st(r, "name"),
                "class": class, "qty_sold": round2(f(r, "qty")), "revenue": round2(rev),
                "revenue_share_pct": if total > 0.0 { round2(rev / total * 100.0) } else { 0.0 },
                "cumulative_share_pct": if total > 0.0 { round2(cum / total * 100.0) } else { 0.0 },
                "gross_profit": round2(f(r, "profit"))
            }));
        }
    }
    let class_json = |c: &str| {
        let (n, rev, profit) = classes.get(c).copied().unwrap_or((0, 0.0, 0.0));
        json!({
            "items": n, "revenue": round2(rev), "gross_profit": round2(profit),
            "revenue_share_pct": if total > 0.0 { round2(rev / total * 100.0) } else { 0.0 },
            "items_share_pct": if rows.is_empty() { 0.0 } else { round2(n as f64 / rows.len() as f64 * 100.0) }
        })
    };
    Ok(json!({
        "branch_id": branch_id, "date_from": df, "date_to": dt,
        "total_revenue": round2(total), "items_sold": rows.len(),
        "classes": { "A": class_json("A"), "B": class_json("B"), "C": class_json("C") },
        "items": listed
    }))
}

async fn data_quality(pool: &SqlitePool, args: &Value, branch_id: &str) -> Result<Value, String> {
    let sample_limit = args.get("sample_size").and_then(|v| v.as_i64()).filter(|&n| n > 0);
    let price = BASE_PRICE_SQL;
    let hpp = HPP_SQL;
    let stock = STOCK_BRANCH_SQL;

    // (key, description, WHERE fragment over `items i`, needs branch bind)
    let checks: Vec<(&str, &str, String, bool)> = vec![
        ("missing_price", "Active items with no retail price (or 0).", format!("COALESCE({}, 0) <= 0", price), false),
        ("missing_cost", "Active items with no cost known (cost_price and ledger HPP both 0).", format!("{} <= 0", hpp), false),
        ("price_below_cost", "Retail price is lower than cost: every sale loses money.", format!("COALESCE({p}, 0) > 0 AND {h} > 0 AND {p} < {h}", p = price, h = hpp), false),
        ("missing_barcode", "No barcode.", "(i.barcode IS NULL OR i.barcode = '')".into(), false),
        ("missing_category", "No category.", "i.category_id IS NULL".into(), false),
        ("negative_stock", "Stock below zero in this branch (oversold or unrecorded purchase).", format!("{} < 0", stock), true),
        ("duplicate_barcodes", "Barcode shared with another active item.", "i.barcode IS NOT NULL AND i.barcode <> '' AND i.barcode IN (SELECT barcode FROM items WHERE is_active = 1 AND barcode <> '' GROUP BY barcode HAVING COUNT(*) > 1)".into(), false),
        ("duplicate_names", "Same name as another active item.", "LOWER(TRIM(i.name)) IN (SELECT LOWER(TRIM(name)) FROM items WHERE is_active = 1 GROUP BY LOWER(TRIM(name)) HAVING COUNT(*) > 1)".into(), false),
        ("no_base_unit", "No base unit, so it cannot be priced or sold.", "NOT EXISTS (SELECT 1 FROM item_units u WHERE u.item_id = i.id AND u.is_base = 1)".into(), false),
    ];

    let total_active: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE is_active = 1")
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut report = Map::new();
    let mut issues_total = 0i64;
    for (key, desc, cond, needs_branch) in checks {
        let count_sql = format!("SELECT COUNT(*) FROM items i WHERE i.is_active = 1 AND {}", cond);
        let sample_sql = match sample_limit {
            Some(n) => format!("SELECT i.id, i.sku, i.name FROM items i WHERE i.is_active = 1 AND {} ORDER BY i.name LIMIT {}", cond, n),
            None => format!("SELECT i.id, i.sku, i.name FROM items i WHERE i.is_active = 1 AND {} ORDER BY i.name", cond),
        };
        let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
        let mut sq = sqlx::query(&sample_sql);
        if needs_branch {
            cq = cq.bind(branch_id);
            sq = sq.bind(branch_id);
        }
        let count = cq.fetch_one(pool).await.map_err(|e| e.to_string())?;
        let sample: Vec<Value> = sq
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?
            .iter()
            .map(|r| json!({ "item_id": r.get::<String, _>("id"), "sku": st(r, "sku"), "name": st(r, "name") }))
            .collect();
        issues_total += count;
        report.insert(key.into(), json!({ "description": desc, "count": count, "sample": sample }));
    }
    Ok(json!({
        "branch_id": branch_id,
        "active_items": total_active,
        "issues_total": issues_total,
        "issues": report
    }))
}

// ═════════════════════════════════════════════════════════════════════════════
// MASTER DATA
// ═════════════════════════════════════════════════════════════════════════════

async fn update_category(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "category_id")?;
    let name = req_str(args, "name")?;
    let res = crate::commands::masters::update_category(id, name, state_of(app)).await?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

async fn count_where(pool: &SqlitePool, sql: &str, id: &str) -> Result<i64, String> {
    sqlx::query_scalar::<_, i64>(sql).bind(id).fetch_one(pool).await.map_err(|e| e.to_string())
}

async fn delete_category(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "category_id")?;
    let items = count_where(pool, "SELECT COUNT(*) FROM items WHERE category_id = ?", &id).await?;
    let children = count_where(pool, "SELECT COUNT(*) FROM categories WHERE parent_id = ?", &id).await?;
    if items > 0 || children > 0 {
        return Err(format!(
            "Category is in use by {} item(s) and {} sub-categor{}. Reassign them first (update_item category_name / bulk_update_items).",
            items,
            children,
            if children == 1 { "y" } else { "ies" }
        ));
    }
    crate::commands::masters::delete_category(id.clone(), state_of(app)).await?;
    Ok(json!({ "category_id": id, "deleted": true }))
}

async fn update_brand(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "brand_id")?;
    let name = req_str(args, "name")?;
    let res = crate::commands::masters::update_brand(id, name, state_of(app)).await?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

async fn delete_brand(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "brand_id")?;
    let items = count_where(pool, "SELECT COUNT(*) FROM items WHERE brand_id = ?", &id).await?;
    if items > 0 {
        return Err(format!("Brand is used by {} item(s). Reassign them first.", items));
    }
    crate::commands::masters::delete_brand(id.clone(), state_of(app)).await?;
    Ok(json!({ "brand_id": id, "deleted": true }))
}

/// Pick the new value when the key is present in args, otherwise keep the old one.
fn pick(args: &Value, key: &str, old: Option<String>) -> Option<String> {
    match arg_str(args, key) {
        Some(v) if v.is_empty() => None,
        Some(v) => Some(v),
        None => old,
    }
}

async fn update_supplier(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "supplier_id")?;
    let row = sqlx::query("SELECT name, contact_person, phone, email, address, payment_terms, notes FROM suppliers WHERE id = ?")
        .bind(&id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Supplier '{}' not found", id))?;
    let g = |c: &str| row.try_get::<Option<String>, _>(c).unwrap_or(None);
    let name = pick(args, "name", g("name")).ok_or("name cannot be empty")?;
    let res = crate::commands::suppliers::update_supplier(
        id,
        name,
        pick(args, "contact_person", g("contact_person")),
        pick(args, "phone", g("phone")),
        pick(args, "email", g("email")),
        pick(args, "address", g("address")),
        pick(args, "payment_terms", g("payment_terms")),
        pick(args, "notes", g("notes")),
        state_of(app),
    )
    .await?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

async fn toggle_active(pool: &SqlitePool, app: &AppHandle, args: &Value, table: &str, key: &str) -> Result<Value, String> {
    let id = req_str(args, key)?;
    let sql = format!("SELECT is_active FROM {} WHERE id = ?", table);
    let current: i64 = sqlx::query_scalar(&sql)
        .bind(&id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("'{}' not found", id))?;
    let want = arg_bool(args, "active");
    if want.map(|w| (w as i64) == current).unwrap_or(false) {
        return Ok(json!({ key: id, "is_active": current == 1, "changed": false }));
    }
    if table == "suppliers" {
        crate::commands::suppliers::toggle_supplier_active(id.clone(), state_of(app)).await?;
    } else {
        crate::commands::customers::toggle_customer_active(id.clone(), state_of(app)).await?;
    }
    Ok(json!({ key: id, "is_active": current != 1, "changed": true }))
}

async fn update_customer(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "customer_id")?;
    let row = sqlx::query("SELECT name, phone, email, address, region, customer_tier, notes, membership_expiry FROM customers WHERE id = ?")
        .bind(&id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Customer '{}' not found", id))?;
    let g = |c: &str| row.try_get::<Option<String>, _>(c).unwrap_or(None);
    let tier = pick(args, "customer_tier", g("customer_tier")).unwrap_or_else(|| "regular".into());
    if !["regular", "member", "vip"].contains(&tier.as_str()) {
        return Err("customer_tier must be regular, member or vip".into());
    }
    let name = pick(args, "name", g("name")).ok_or("name cannot be empty")?;
    let res = crate::commands::customers::update_customer(
        id,
        name,
        pick(args, "phone", g("phone")),
        pick(args, "email", g("email")),
        pick(args, "address", g("address")),
        pick(args, "region", g("region")),
        tier,
        pick(args, "notes", g("notes")),
        pick(args, "membership_expiry", g("membership_expiry")),
        state_of(app),
    )
    .await?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

async fn update_account(pool: &SqlitePool, app: &AppHandle, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "account_id")?;
    let row = sqlx::query("SELECT code, name, type, parent_id, normal_balance FROM accounts WHERE id = ?")
        .bind(&id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Account '{}' not found", id))?;
    let g = |c: &str| row.try_get::<Option<String>, _>(c).unwrap_or(None);
    let input = crate::db::models::accounting::CreateAccountInput {
        code: pick(args, "code", g("code")).ok_or("code cannot be empty")?,
        name: pick(args, "name", g("name")).ok_or("name cannot be empty")?,
        r#type: pick(args, "account_type", g("type")).ok_or("account_type cannot be empty")?,
        parent_id: pick(args, "parent_id", g("parent_id")),
        normal_balance: pick(args, "normal_balance", g("normal_balance")).ok_or("normal_balance cannot be empty")?,
    };
    let res = crate::commands::accounting::update_account(id, input, state_of(app)).await?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

// ═════════════════════════════════════════════════════════════════════════════
// PURCHASE ORDERS
// ═════════════════════════════════════════════════════════════════════════════

async fn create_purchase_order(pool: &SqlitePool, app: &AppHandle, args: &Value, branch_id: &str) -> Result<Value, String> {
    let supplier_id = req_str(args, "supplier_id")?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM suppliers WHERE id = ?")
        .bind(&supplier_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;
    if exists.is_none() {
        return Err(format!("Supplier '{}' not found", supplier_id));
    }
    let raw = args.get("lines").and_then(|v| v.as_array()).ok_or("lines array is required")?;
    if raw.is_empty() {
        return Err("lines is empty".into());
    }
    let mut lines = Vec::new();
    let mut estimate = 0.0;
    for (i, l) in raw.iter().enumerate() {
        let item_id = req_str(l, "item_id").map_err(|e| format!("line {}: {}", i + 1, e))?;
        let qty = arg_f64(l, "qty").ok_or_else(|| format!("line {}: qty is required", i + 1))?;
        let cost = arg_f64(l, "unit_cost").ok_or_else(|| format!("line {}: unit_cost is required", i + 1))?;
        if !qty.is_finite() || qty <= 0.0 {
            return Err(format!("line {}: qty must be > 0", i + 1));
        }
        non_negative(cost, "unit_cost").map_err(|e| format!("line {}: {}", i + 1, e))?;
        let unit_id = match arg_str(l, "unit_id").filter(|s| !s.is_empty()) {
            Some(u) => u,
            None => super::mcp::resolve_base_unit_id(pool, &item_id).await?,
        };
        estimate += qty * cost;
        lines.push(crate::db::models::purchasing::PoLineInput { item_id, unit_id, qty, price: cost });
    }
    let count = lines.len();
    let po_id = crate::commands::purchasing::create_purchase_order(
        branch_id.to_string(),
        supplier_id,
        arg_str(args, "expected_date").filter(|s| !s.is_empty()),
        arg_str(args, "notes").filter(|s| !s.is_empty()),
        lines,
        state_of(app),
    )
    .await?;
    Ok(json!({ "po_id": po_id, "status": "sent", "line_count": count, "estimated_total": round2(estimate) }))
}

fn is_blocked_kivo_internal(path: &std::path::Path, data_dir: Option<&std::path::Path>) -> bool {
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(fname.as_str(), "kivo.db" | "kivo.db-wal" | "kivo.db-shm" | "kivo.db-journal") {
        return true;
    }
    let norm = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if let Some(dir) = data_dir {
        let base = dir.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let base = base.trim_end_matches('/');
        if norm.starts_with(base) {
            if (fname.starts_with("mcp-") && fname.ends_with(".json")) || norm.ends_with("/.agents/mcp_config.json") {
                return true;
            }
        }
    }
    false
}

fn read_local_file_tool(app: Option<&AppHandle>, args: &Value) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let trimmed = raw_path.trim().trim_matches('"').trim_matches('\'');
    let path = std::path::PathBuf::from(trimmed);
    if !path.is_file() {
        return Err(format!("File tidak ditemukan: {}", trimmed));
    }
    let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let data_dir = app.and_then(|a| crate::db::connection::data_dir(a).ok());
    if is_blocked_kivo_internal(&canonical, data_dir.as_deref()) || is_blocked_kivo_internal(&path, data_dir.as_deref()) {
        return Err("File internal Kivo tidak boleh dibaca langsung lewat tool ini.".into());
    }
    let meta = std::fs::metadata(&path).map_err(|e| format!("Gagal membaca metadata file: {}", e))?;
    if meta.len() as usize > super::agent_files::MAX_FILE_BYTES {
        return Err("File terlalu besar (maksimal 50 MB).".into());
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let norm_path = path.to_string_lossy().replace('\\', "/");
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
        return Ok(json!({
            "name": name,
            "path": norm_path,
            "is_image": true,
            "hint": "This is an image file. Open it directly with your native visual file-reading tool (Read / read_file)."
        }));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Gagal membaca file: {}", e))?;
    let sheet = arg_str(args, "sheet").filter(|s| !s.is_empty());
    match super::agent_files::extract_sheet(&name, &bytes, sheet.as_deref()) {
        Ok(file) => {
            let offset = args.get("offset_chars").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let max_chars = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .map(|n| (n as usize).clamp(1_000, 300_000))
                .unwrap_or(100_000);
            let total_chars = file.text.chars().count();
            let slice: String = file.text.chars().skip(offset).take(max_chars).collect();
            let returned_chars = slice.chars().count();
            let has_more = offset.saturating_add(returned_chars) < total_chars;
            Ok(json!({
                "name": file.name,
                "path": norm_path,
                "note": file.note,
                "total_chars": total_chars,
                "offset_chars": offset,
                "returned_chars": returned_chars,
                "has_more": has_more,
                "text": slice
            }))
        }
        Err(reason) if ext == "pdf" || bytes.starts_with(b"%PDF") => Ok(json!({
            "name": name,
            "path": norm_path,
            "scanned_or_unreadable_text": true,
            "reason": reason,
            "hint": "This PDF has no extractable text layer (likely a scan or custom font encoding). Open the same path with your native visual file-reading tool (Read / read_file) to read it directly."
        })),
        Err(reason) => Err(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_tools_are_unique_and_well_formed() {
        let defs = definitions();
        let mut seen = HashSet::new();
        for d in &defs {
            let name = d["name"].as_str().unwrap();
            assert!(seen.insert(name.to_string()), "duplicate tool {}", name);
            assert_eq!(d["inputSchema"]["type"], "object");
            assert!(d["description"].as_str().unwrap().len() > 10);
            assert!(!super::super::mcp::is_blocked_admin_tool(name));
        }
        for w in WRITE_TOOLS {
            assert!(seen.contains(*w), "write tool {} has no definition", w);
        }
    }

    #[test]
    fn rounding_modes() {
        assert_eq!(round_value(12340.0, 100.0, "nearest"), 12300.0);
        assert_eq!(round_value(12341.0, 100.0, "up"), 12400.0);
        assert_eq!(round_value(12399.0, 100.0, "down"), 12300.0);
        assert_eq!(round_value(12.345, 0.0, "nearest"), 12.35);
    }

    #[test]
    fn unknown_patch_keys_are_rejected() {
        assert!(validate_keys(&json!({ "item_id": "x", "price": 1 })).is_ok());
        let err = validate_keys(&json!({ "item_id": "x", "retail_price": 1 })).unwrap_err();
        assert!(err.contains("retail_price"));
    }

    #[test]
    fn instructions_cover_key_topics() {
        for needle in ["Rupiah", "avg_hpp", "dry_run", "bulk_update_items"] {
            assert!(INSTRUCTIONS.contains(needle), "instructions missing {}", needle);
        }
    }

    #[test]
    fn get_file_content_reads_local_docs_and_blocks_kivo_db() {
        let dir = std::env::temp_dir().join(format!("kivo_file_tool_{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("faktur.csv");
        std::fs::write(&csv, "item,qty,harga\nSanmol,6,21368\n").unwrap();
        let out = read_local_file_tool(None, &json!({ "path": csv.to_string_lossy() })).unwrap();
        assert_eq!(out["name"], "faktur.csv");
        assert!(out["text"].as_str().unwrap().contains("Sanmol,6,21368"));
        assert_eq!(out["has_more"], false);

        let html_xls = dir.join("laporan.xls");
        std::fs::write(&html_xls, "<table><tr><td>Antimo</td><td>5739</td></tr></table>").unwrap();
        let out = read_local_file_tool(None, &json!({ "path": html_xls.to_string_lossy() })).unwrap();
        assert!(out["text"].as_str().unwrap().contains("Antimo\t5739"));

        let fake_db = dir.join("kivo.db");
        std::fs::write(&fake_db, b"SQLite format 3\0").unwrap();
        assert!(read_local_file_tool(None, &json!({ "path": fake_db.to_string_lossy() })).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
    // ── integration tests against a real database with the app's migrations ──

    async fn test_pool() -> SqlitePool {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
        let path = std::env::temp_dir().join(format!("kivo_mcp_test_{}.db", Uuid::new_v4()));
        let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
        let pool = SqlitePoolOptions::new().max_connections(3).connect_with(opts).await.unwrap();
        crate::db::connection::run_migrations(&pool).await.unwrap();
        pool
    }

    async fn seed_item(pool: &SqlitePool, id: &str, sku: &str, name: &str, cost: f64, price: f64, stock: f64) {
        sqlx::query("INSERT INTO items (id, sku, name, hpp_method, min_stock, cost_price, wholesale_price, is_active) VALUES (?, ?, ?, 'avg', 5, ?, 0, 1)")
            .bind(id).bind(sku).bind(name).bind(cost).execute(pool).await.unwrap();
        let unit = format!("u_{}", id);
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES (?, ?, 'Pcs', 1, 1)")
            .bind(&unit).bind(id).execute(pool).await.unwrap();
        if price > 0.0 {
            sqlx::query("INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES (?, ?, ?, 'regular', ?)")
                .bind(format!("p_{}", id)).bind(id).bind(&unit).bind(price).execute(pool).await.unwrap();
        }
        if stock != 0.0 {
            ledger(pool, id, &unit, stock.abs(), if stock > 0.0 { "in" } else { "out" }, "purchase", cost, "+0 days").await;
        }
    }

    async fn ledger(pool: &SqlitePool, item: &str, unit: &str, qty: f64, dir: &str, src: &str, hpp: f64, when: &str) {
        sqlx::query("INSERT INTO stock_ledger (id, item_id, unit_id, branch_id, qty_change, direction, source_type, hpp_value, created_at) VALUES (?, ?, ?, 'branch_001', ?, ?, ?, ?, datetime('now','localtime', ?))")
            .bind(Uuid::new_v4().to_string()).bind(item).bind(unit).bind(qty).bind(dir).bind(src).bind(hpp).bind(when)
            .execute(pool).await.unwrap();
    }

    async fn seed_purchase(pool: &SqlitePool, id: &str, supplier: &str, days_ago: i64, lines: &[(&str, &str, f64, f64)]) {
        sqlx::query("INSERT OR IGNORE INTO suppliers (id, name) VALUES (?, ?)")
            .bind(supplier).bind(format!("PT {}", supplier)).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO purchases (id, branch_id, supplier_id, total_amount, created_at) VALUES (?, 'branch_001', ?, 0, datetime('now', ?))")
            .bind(id).bind(supplier).bind(format!("-{} days", days_ago)).execute(pool).await.unwrap();
        for (i, (item, unit, qty, price)) in lines.iter().enumerate() {
            sqlx::query("INSERT INTO purchase_lines (id, purchase_id, item_id, unit_id, qty_received, price_per_unit) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(format!("{}_{}", id, i)).bind(id).bind(item).bind(unit).bind(qty).bind(price)
                .execute(pool).await.unwrap();
        }
    }

    #[tokio::test]
    async fn supplier_comparison_uses_base_units_ignores_free_goods_and_reads_invoices_without_a_po() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 0.0).await;
        seed_item(&pool, "b", "B-1", "Beta", 2000.0, 2600.0, 0.0).await;
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES ('box_a', 'a', 'Box', 10, 0)")
            .execute(&pool).await.unwrap();

        // Satu sells by the box (9000 = 900 a piece) and once gave free goods; Dua sells pieces.
        seed_purchase(&pool, "p1", "Satu", 20, &[("a", "box_a", 2.0, 9000.0)]).await;
        seed_purchase(&pool, "p2", "Satu", 5, &[("a", "u_a", 10.0, 1200.0), ("a", "u_a", 5.0, 0.0)]).await;
        seed_purchase(&pool, "p3", "Dua", 2, &[("a", "u_a", 10.0, 1100.0), ("b", "u_b", 1.0, 2000.0)]).await;
        seed_purchase(&pool, "old", "Dua", 200, &[("a", "u_a", 100.0, 1.0)]).await;

        let out = supplier_comparison(&pool, &json!({ "min_suppliers": 2 }), "branch_001").await.unwrap();
        assert_eq!(out["total"], 1, "Beta has one supplier");
        let item = &out["items"][0];
        assert_eq!(item["unit"], "Pcs");
        assert_eq!(item["cheapest_supplier"], "PT Satu");
        let satu = &item["suppliers"][0];
        assert_eq!(satu["qty"], 30.0);
        assert_eq!(satu["avg_price"], 1000.0);
        assert_eq!(satu["last_price"], 1200.0);
        assert_eq!(satu["min_price"], 900.0);
        assert_eq!(satu["purchase_count"], 2);
        assert_eq!(item["price_gap_pct"], 10.0);

        let history = purchase_history(&pool, &json!({ "supplier": "satu" }), "branch_001").await.unwrap();
        assert_eq!(history["total"], 3);
        assert_eq!(history["lines"][2]["unit_name"], "Box");
        assert_eq!(history["lines"][2]["without_po"], true);
    }

    fn price_of(rows: &[Value], field: &str) -> Vec<f64> {
        rows.iter().filter(|c| c["field"] == field).map(|c| c["to"].as_f64().unwrap()).collect()
    }

    #[tokio::test]
    async fn bulk_adjust_dry_run_previews_and_saves_nothing() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 10.0).await;
        seed_item(&pool, "b", "B-1", "Beta", 2000.0, 2600.0, 10.0).await;

        let args = json!({ "adjust": { "target": "price", "percent": 10, "round_to": 100, "filter": { "search": "a" } } });
        let out = bulk_adjust(&pool, &args).await.unwrap();
        assert_eq!(out["dry_run"], true, "adjust must default to dry run");
        assert_eq!(out["changed_items"], 2);
        let changes = out["changes"].as_array().unwrap();
        assert_eq!(price_of(changes, "price"), vec![1700.0, 2900.0]); // 1650->1700 (round nearest .5 up), 2860->2900
        let stored: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id = 'a'").fetch_one(&pool).await.unwrap();
        assert_eq!(stored, 1500.0, "dry run must roll back");
    }

    #[tokio::test]
    async fn bulk_adjust_applies_cost_plus_pricing_and_skips_items_without_cost() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 10.0).await;
        seed_item(&pool, "z", "Z-1", "Zero cost", 0.0, 900.0, 0.0).await;

        let args = json!({ "dry_run": false, "adjust": { "target": "price", "base": "cost_price", "multiplier": 1.25, "round_to": 50, "round_mode": "up", "filter": { "all": true } } });
        let out = bulk_adjust(&pool, &args).await.unwrap();
        assert_eq!(out["applied"], true);
        assert_eq!(out["changed_items"], 1);
        assert_eq!(out["skipped_count"], 1);
        let a: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id = 'a'").fetch_one(&pool).await.unwrap();
        assert_eq!(a, 1250.0);
        let z: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id = 'z'").fetch_one(&pool).await.unwrap();
        assert_eq!(z, 900.0, "item with no cost must be left alone");
    }

    #[tokio::test]
    async fn bulk_adjust_refuses_unfiltered_runs_and_ambiguous_rules() {
        let pool = test_pool().await;
        let no_filter = json!({ "adjust": { "target": "price", "multiplier": 2 } });
        assert!(bulk_adjust(&pool, &no_filter).await.unwrap_err().contains("EVERY active item"));
        let two_ops = json!({ "adjust": { "target": "price", "multiplier": 2, "add": 5, "filter": { "all": true } } });
        assert!(bulk_adjust(&pool, &two_ops).await.unwrap_err().contains("exactly one"));
    }

    #[tokio::test]
    async fn apply_patch_updates_fields_unit_prices_tiers_and_reports_changes() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 0.0).await;
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES ('box_a', 'a', 'Box', 10, 0)")
            .execute(&pool).await.unwrap();

        let patch = json!({
            "item_id": "a", "name": "Alpha Plus", "price": 1800, "wholesale_price": 1600, "barcode": "8991",
            "unit_prices": [{ "unit_name": "box", "customer_tier": "member", "price": 16000 }],
            "price_tiers": [{ "max_qty": 5, "price": 1700 }, { "max_qty": 20, "price": 1650 }]
        });
        let mut conn = pool.acquire().await.unwrap();
        let changes = apply_patch(&mut conn, &patch, &NameIds::default()).await.unwrap();
        drop(conn);
        let fields: Vec<&str> = changes.iter().map(|c| c["field"].as_str().unwrap()).collect();
        for f in ["name", "price", "wholesale_price", "barcode", "unit_price[Box/member]", "price_tiers"] {
            assert!(fields.contains(&f), "missing change for {}: {:?}", f, fields);
        }
        let tiers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item_price_tiers WHERE item_id='a'").fetch_one(&pool).await.unwrap();
        assert_eq!(tiers, 2);
        let box_price: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE unit_id='box_a' AND customer_tier='member'").fetch_one(&pool).await.unwrap();
        assert_eq!(box_price, 16000.0);

        // Deleting customer tier prices via price: null and delete: true removes the rows cleanly.
        let mut conn = pool.acquire().await.unwrap();
        let set_vip = apply_patch(&mut conn, &json!({
            "item_id": "a",
            "unit_prices": [{ "customer_tier": "vip", "price": 1700 }]
        }), &NameIds::default()).await.unwrap();
        assert_eq!(set_vip.len(), 1);
        let del_changes = apply_patch(&mut conn, &json!({
            "item_id": "a",
            "unit_prices": [
                { "unit_name": "box", "customer_tier": "member", "price": null },
                { "customer_tier": "vip", "delete": true }
            ]
        }), &NameIds::default()).await.unwrap();
        drop(conn);
        assert_eq!(del_changes.len(), 2);
        assert!(del_changes.iter().all(|c| c["to"].is_null()));
        let remaining_member: Option<f64> = sqlx::query_scalar("SELECT price FROM item_prices WHERE unit_id='box_a' AND customer_tier='member'").fetch_optional(&pool).await.unwrap();
        let remaining_vip: Option<f64> = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id='a' AND customer_tier='vip'").fetch_optional(&pool).await.unwrap();
        assert_eq!(remaining_member, None);
        assert_eq!(remaining_vip, None);

        // Validation: negative price and a typo'd field are rejected without touching the row.
        let mut conn = pool.acquire().await.unwrap();
        assert!(apply_patch(&mut conn, &json!({ "item_id": "a", "price": -5 }), &NameIds::default()).await.is_err());
        assert!(apply_patch(&mut conn, &json!({ "item_id": "a", "retail_price": 5 }), &NameIds::default()).await.unwrap_err().contains("unknown field"));
        assert!(apply_patch(&mut conn, &json!({ "item_id": "nope", "price": 5 }), &NameIds::default()).await.unwrap_err().contains("not found"));
    }

    #[tokio::test]
    async fn bulk_updates_roll_back_one_bad_item_but_keep_the_rest() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 0.0).await;
        seed_item(&pool, "b", "B-1", "Beta", 1000.0, 1500.0, 0.0).await;
        let ids = NameIds::default();
        let mut tx = pool.begin().await.unwrap();
        for patch in [
            json!({ "item_id": "a", "price": 2000 }),
            json!({ "item_id": "b", "sku": "A-1" }), // duplicate SKU violates UNIQUE
        ] {
            savepoint_begin(&mut tx).await.unwrap();
            match apply_patch(&mut tx, &patch, &ids).await {
                Ok(_) => savepoint_release(&mut tx).await,
                Err(_) => savepoint_rollback(&mut tx).await,
            }
        }
        tx.commit().await.unwrap();
        let a: f64 = sqlx::query_scalar("SELECT price FROM item_prices WHERE item_id='a'").fetch_one(&pool).await.unwrap();
        let b_sku: String = sqlx::query_scalar("SELECT sku FROM items WHERE id='b'").fetch_one(&pool).await.unwrap();
        assert_eq!(a, 2000.0);
        assert_eq!(b_sku, "B-1");
    }

    #[tokio::test]
    async fn margin_report_flags_below_cost_and_suggests_target_price() {
        let pool = test_pool().await;
        seed_item(&pool, "good", "G", "Good", 1000.0, 1500.0, 1.0).await;
        seed_item(&pool, "loss", "L", "Loss", 2000.0, 1800.0, 1.0).await;
        seed_item(&pool, "nop", "N", "No price", 500.0, 0.0, 1.0).await;
        let out = margin_report(&pool, &json!({ "target_margin_pct": 30, "round_to": 100 })).await.unwrap();
        assert_eq!(out["summary"]["selling_below_cost"], 1);
        assert_eq!(out["summary"]["missing_price"], 1);
        let items = out["items"].as_array().unwrap();
        assert_eq!(items[0]["name"], "Loss", "lowest margin first");
        assert_eq!(items[0]["margin_pct"].as_f64().unwrap(), -11.11);
        assert_eq!(items[0]["suggested_price"].as_f64().unwrap(), 2900.0); // 2000/0.7 = 2857 -> up to 2900
        let good = items.iter().find(|i| i["name"] == "Good").unwrap();
        assert_eq!(good["margin_pct"].as_f64().unwrap(), 33.33);

        // Sort by selling price descending / ascending.
        let by_price_desc = margin_report(&pool, &json!({ "sort_by": "price", "sort_order": "desc" })).await.unwrap();
        let desc_names: Vec<&str> = by_price_desc["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(desc_names, vec!["Loss", "Good"], "1800 before 1500");

        let by_price_asc = margin_report(&pool, &json!({ "sort_by": "price", "sort_order": "asc" })).await.unwrap();
        let asc_names: Vec<&str> = by_price_asc["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(asc_names, vec!["Good", "Loss"], "1500 before 1800");

        let by_margin_desc = margin_report(&pool, &json!({ "sort_by": "margin_pct", "sort_order": "desc", "limit": 1 })).await.unwrap();
        assert_eq!(by_margin_desc["items"].as_array().unwrap().len(), 1);
        assert_eq!(by_margin_desc["items"][0]["name"], "Good");

        assert!(margin_report(&pool, &json!({ "sort_by": "bogus" })).await.is_err());
        assert!(margin_report(&pool, &json!({ "sort_order": "sideways" })).await.is_err());
    }

    #[tokio::test]
    async fn reorder_dead_stock_and_data_quality_run_against_real_schema() {
        let pool = test_pool().await;
        seed_item(&pool, "fast", "F", "Fast mover", 1000.0, 1500.0, 0.0).await;
        seed_item(&pool, "slow", "S", "Slow mover", 1000.0, 1500.0, 20.0).await;
        seed_item(&pool, "neg", "N", "Oversold", 1000.0, 1500.0, -3.0).await;
        // fast: bought 30, sold 28 in the last 10 days -> 2 left
        ledger(&pool, "fast", "u_fast", 30.0, "in", "purchase", 1000.0, "-20 days").await;
        ledger(&pool, "fast", "u_fast", 28.0, "out", "sale", 1000.0, "-5 days").await;
        // slow: its only sale was 200 days ago
        ledger(&pool, "slow", "u_slow", 1.0, "out", "sale", 1000.0, "-200 days").await;
        ledger(&pool, "slow", "u_slow", 1.0, "in", "purchase", 1000.0, "-300 days").await;

        let r = reorder_suggestions(&pool, &json!({ "lookback_days": 30, "target_days": 14 }), "branch_001").await.unwrap();
        let items = r["items"].as_array().unwrap();
        let fast = items.iter().find(|i| i["name"] == "Fast mover").expect("fast mover must be suggested");
        assert!(fast["suggested_qty"].as_f64().unwrap() >= 10.0, "{:?}", fast);
        assert!(items.iter().all(|i| i["name"] != "Slow mover"), "slow mover has 20 in stock and no demand");

        let d = dead_stock(&pool, &json!({ "days": 90 }), "branch_001").await.unwrap();
        let dead = d["items"].as_array().unwrap();
        assert!(dead.iter().any(|i| i["name"] == "Slow mover"));
        assert!(dead.iter().all(|i| i["name"] != "Fast mover"));
        assert!(d["summary"]["capital_tied"].as_f64().unwrap() > 0.0);

        let q = data_quality(&pool, &json!({}), "branch_001").await.unwrap();
        assert_eq!(q["issues"]["negative_stock"]["count"], 1);
        assert_eq!(q["issues"]["missing_barcode"]["count"], 3);
        assert_eq!(q["issues"]["missing_category"]["count"], 3);
        assert_eq!(q["issues"]["no_base_unit"]["count"], 0);
    }

    #[tokio::test]
    async fn abc_analysis_classifies_by_cumulative_revenue() {
        let pool = test_pool().await;
        for (id, price) in [("big", 1000.0), ("mid", 150.0), ("small", 50.0)] {
            seed_item(&pool, id, id, id, 10.0, price, 0.0).await;
        }
        sqlx::query("INSERT INTO sales (id, transaction_no, branch_id, total_amount, grand_total, status) VALUES ('s1', 'T1', 'branch_001', 1200, 1200, 'completed')")
            .execute(&pool).await.unwrap();
        for (item, rev) in [("big", 1000.0), ("mid", 150.0), ("small", 50.0)] {
            sqlx::query("INSERT INTO sale_lines (id, sale_id, item_id, unit_id, qty, price, subtotal, hpp_value) VALUES (?, 's1', ?, ?, 1, ?, ?, 10)")
                .bind(format!("l_{}", item)).bind(item).bind(format!("u_{}", item)).bind(rev).bind(rev)
                .execute(&pool).await.unwrap();
        }
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let out = abc_analysis(&pool, &json!({ "date_from": today, "date_to": today }), "branch_001").await.unwrap();
        assert_eq!(out["items_sold"], 3);
        let items = out["items"].as_array().unwrap();
        assert_eq!(items[0]["class"], "A");
        assert_eq!(items[1]["class"], "B"); // cumulative before = 1000/1200 = 83% -> B
        assert_eq!(items[2]["class"], "C"); // cumulative before = 1150/1200 = 95.8% -> C
        assert_eq!(out["classes"]["A"]["revenue"].as_f64().unwrap(), 1000.0);
    }

    #[tokio::test]
    async fn search_listing_omits_image_blob_but_keeps_price_tiers_array() {
        let pool = test_pool().await;
        seed_item(&pool, "a", "A-1", "Alpha", 1000.0, 1500.0, 5.0).await;
        // The items sync trigger cannot serialise a BLOB into JSON, so drop it for this fixture only.
        sqlx::query("DROP TRIGGER IF EXISTS trg_items_update").execute(&pool).await.unwrap();
        sqlx::query("UPDATE items SET image_blob = ? WHERE id = 'a'").bind(vec![1u8, 2, 3]).execute(&pool).await.unwrap();
        let slim = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 25, None, None, false).await.unwrap();
        assert!(slim.items[0].image_blob.is_none());
        assert_eq!(slim.items[0].price_tiers.as_ref().map(|t| t.len()), Some(0), "price_tiers must be [] not null");
        assert_eq!(slim.items[0].current_stock, Some(5.0));
        assert_eq!(slim.items[0].price, Some(1500.0));
        let full = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 25, None, None, true).await.unwrap();
        assert_eq!(full.items[0].image_blob.as_deref(), Some(&[1u8, 2, 3][..]));

        seed_item(&pool, "b", "B-1", "Beta", 500.0, 900.0, 2.0).await;
        let all = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 0, None, None, false).await.unwrap();
        assert_eq!(all.items.len(), 2);
        assert_eq!(all.total, 2);
    }
    /// Run with: cargo test --lib perf_smoke -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn perf_smoke() {
        use std::time::Instant;
        let pool = test_pool().await;
        let mut tx = pool.begin().await.unwrap();
        for i in 0..3000 {
            let id = format!("i{}", i);
            sqlx::query("INSERT INTO items (id, sku, name, hpp_method, min_stock, cost_price, is_active) VALUES (?, ?, ?, 'avg', 5, 1000, 1)")
                .bind(&id).bind(format!("SKU{}", i)).bind(format!("Item {:05}", i)).execute(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES (?, ?, 'Pcs', 1, 1)")
                .bind(format!("u{}", i)).bind(&id).execute(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES (?, ?, ?, 'regular', 1500)")
                .bind(format!("p{}", i)).bind(&id).bind(format!("u{}", i)).execute(&mut *tx).await.unwrap();
            for k in 0..30 {
                sqlx::query("INSERT INTO stock_ledger (id, item_id, unit_id, branch_id, qty_change, direction, source_type, hpp_value, created_at) VALUES (?, ?, ?, 'branch_001', ?, ?, ?, 1000, datetime('now','localtime', ?))")
                    .bind(format!("l{}_{}", i, k)).bind(&id).bind(format!("u{}", i)).bind(5.0)
                    .bind(if k % 3 == 0 { "in" } else { "out" }).bind(if k % 3 == 0 { "purchase" } else { "sale" })
                    .bind(format!("-{} days", k)).execute(&mut *tx).await.unwrap();
            }
        }
        tx.commit().await.unwrap();

        let t = Instant::now();
        let page = crate::commands::items::get_items_page(&pool, None, None, None, true, 1, 100, None, None, false).await.unwrap();
        println!("PERF search 100/page: {:?} (rows {})", t.elapsed(), page.items.len());
        let t = Instant::now();
        let _ = margin_report(&pool, &json!({})).await.unwrap();
        println!("PERF margin_report (3000 items): {:?}", t.elapsed());
        let t = Instant::now();
        let _ = reorder_suggestions(&pool, &json!({}), "branch_001").await.unwrap();
        println!("PERF reorder_suggestions: {:?}", t.elapsed());
        let t = Instant::now();
        let _ = data_quality(&pool, &json!({}), "branch_001").await.unwrap();
        println!("PERF data_quality: {:?}", t.elapsed());
        let t = Instant::now();
        let out = bulk_adjust(&pool, &json!({ "adjust": { "target": "price", "percent": 5, "round_to": 100, "filter": { "all": true } } })).await.unwrap();
        println!("PERF bulk_adjust dry-run 3000 items: {:?} (changed {})", t.elapsed(), out["changed_items"]);
        let t = Instant::now();
        let out = bulk_adjust(&pool, &json!({ "dry_run": false, "adjust": { "target": "price", "percent": 5, "round_to": 100, "filter": { "all": true } } })).await.unwrap();
        println!("PERF bulk_adjust APPLY 3000 items: {:?} (changed {})", t.elapsed(), out["changed_items"]);
    }
}
