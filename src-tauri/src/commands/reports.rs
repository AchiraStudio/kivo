// commands/reports.rs
// Phase 8 — Business Intelligence Reports

use crate::AppState;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tauri::State;

// ============================================================
// OUTPUT TYPES
// ============================================================

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct SalesSummaryRow {
    pub period_label: String,
    pub transaction_count: i64,
    pub total_revenue: f64,
    pub total_discount: f64,
    pub total_cogs: f64,
    pub gross_profit: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct TopItemRow {
    pub item_name: String,
    pub sku: String,
    pub category_name: Option<String>,
    pub qty_sold: f64,
    pub total_revenue: f64,
    pub total_cogs: f64,
    pub gross_margin: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct PaymentMethodRow {
    pub method: String,
    pub transaction_count: i64,
    pub total_amount: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct StockValuationRow {
    pub item_name: String,
    pub sku: String,
    pub category_name: Option<String>,
    pub unit_name: Option<String>,
    pub current_qty: f64,
    pub avg_hpp: f64,
    pub total_value: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct ExpiringItemRow {
    pub item_name: String,
    pub sku: String,
    pub category_name: Option<String>,
    pub batch_no: Option<String>,
    pub expiry_date: String,
    pub qty: f64,
    pub days_left: i64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct OutstandingPayableRow {
    pub purchase_id: String,
    pub supplier_name: String,
    pub invoice_no: Option<String>,
    pub total_amount: f64,
    pub paid_amount: f64,
    pub balance: f64,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct PurchaseSummaryRow {
    pub supplier_name: String,
    pub purchase_count: i64,
    pub total_amount: f64,
    pub paid_amount: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct CustomerReportRow {
    pub customer_name: String,
    pub customer_tier: String,
    pub transaction_count: i64,
    pub total_spent: f64,
}

// ============================================================
// REPORT COMMANDS
// ============================================================

/// Laporan Penjualan — Sales summary grouped by day
#[tauri::command]
pub async fn get_sales_summary(
    branch_id: String,
    date_from: String,
    date_to: String,
    state: State<'_, AppState>,
) -> Result<Vec<SalesSummaryRow>, String> {
    let query = r#"
        SELECT
            strftime('%Y-%m-%d', s.created_at) AS period_label,
            COUNT(DISTINCT s.id)               AS transaction_count,
            CAST(COALESCE(SUM(s.grand_total), 0.0) AS REAL)    AS total_revenue,
            CAST(COALESCE(SUM(s.discount_amount), 0.0) AS REAL) AS total_discount,
            CAST(COALESCE(SUM(sl.line_cogs), 0.0) AS REAL)     AS total_cogs,
            CAST(COALESCE(SUM(s.grand_total), 0.0) - COALESCE(SUM(sl.line_cogs), 0.0) AS REAL) AS gross_profit
        FROM sales s
        LEFT JOIN (
            SELECT sale_id, SUM(qty * hpp_value) AS line_cogs
            FROM sale_lines
            GROUP BY sale_id
        ) sl ON sl.sale_id = s.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
          AND date(s.created_at) BETWEEN date(?) AND date(?)
        GROUP BY strftime('%Y-%m-%d', s.created_at)
        ORDER BY period_label ASC
    "#;

    sqlx::query_as::<_, SalesSummaryRow>(query)
        .bind(&branch_id)
        .bind(&date_from)
        .bind(&date_to)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Item Terlaris — Top selling items by revenue
#[tauri::command]
pub async fn get_top_selling_items(
    branch_id: String,
    date_from: String,
    date_to: String,
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<TopItemRow>, String> {
    let query = r#"
        SELECT
            i.name                           AS item_name,
            i.sku,
            c.name                           AS category_name,
            CAST(COALESCE(SUM(sl.qty), 0.0) AS REAL)                      AS qty_sold,
            CAST(COALESCE(SUM(sl.subtotal), 0.0) AS REAL)                 AS total_revenue,
            CAST(COALESCE(SUM(sl.qty * sl.hpp_value), 0.0) AS REAL)       AS total_cogs,
            CASE
                WHEN SUM(sl.subtotal) > 0
                THEN ROUND((SUM(sl.subtotal) - SUM(sl.qty * sl.hpp_value)) / SUM(sl.subtotal) * 100, 1)
                ELSE 0.0
            END                              AS gross_margin
        FROM sale_lines sl
        JOIN sales s ON sl.sale_id = s.id
        JOIN items i ON sl.item_id = i.id
        LEFT JOIN categories c ON i.category_id = c.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
          AND date(s.created_at) BETWEEN date(?) AND date(?)
        GROUP BY sl.item_id
        ORDER BY total_revenue DESC
        LIMIT ?
    "#;

    sqlx::query_as::<_, TopItemRow>(query)
        .bind(&branch_id)
        .bind(&date_from)
        .bind(&date_to)
        .bind(limit)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Metode Pembayaran — Sales by payment method
#[tauri::command]
pub async fn get_sales_by_payment_method(
    branch_id: String,
    date_from: String,
    date_to: String,
    state: State<'_, AppState>,
) -> Result<Vec<PaymentMethodRow>, String> {
    let query = r#"
        SELECT
            sp.method,
            COUNT(DISTINCT sp.sale_id) AS transaction_count,
            CAST(COALESCE(SUM(sp.amount), 0.0) AS REAL) AS total_amount
        FROM sale_payments sp
        JOIN sales s ON sp.sale_id = s.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
          AND date(s.created_at) BETWEEN date(?) AND date(?)
        GROUP BY sp.method
        ORDER BY total_amount DESC
    "#;

    sqlx::query_as::<_, PaymentMethodRow>(query)
        .bind(&branch_id)
        .bind(&date_from)
        .bind(&date_to)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// SQLite types each value on its own: a bare `0` is an INTEGER and sqlx refuses to read an INTEGER as f64, which
/// broke the report for shops whose items had no costed purchase yet. Everything numeric is cast to REAL.
const STOCK_VALUATION_SQL: &str = r#"
        SELECT
            i.name                          AS item_name,
            i.sku,
            cat.name                        AS category_name,
            iu.unit_name,
            CAST(COALESCE(SUM(
                CASE sl.direction
                    WHEN 'in'  THEN  sl.qty_change
                    WHEN 'out' THEN -sl.qty_change
                    ELSE 0.0
                END
            ), 0.0) AS REAL)                AS current_qty,
            CAST(COALESCE(
                (SELECT sl2.hpp_value
                 FROM stock_ledger sl2
                 WHERE sl2.item_id = i.id AND sl2.branch_id = ? AND sl2.hpp_value IS NOT NULL AND sl2.hpp_value > 0
                 ORDER BY sl2.created_at DESC LIMIT 1),
                0.0
            ) AS REAL)                      AS avg_hpp,
            CAST(COALESCE(SUM(
                CASE sl.direction
                    WHEN 'in'  THEN  sl.qty_change
                    WHEN 'out' THEN -sl.qty_change
                    ELSE 0.0
                END
            ), 0.0) * COALESCE(
                (SELECT sl3.hpp_value
                 FROM stock_ledger sl3
                 WHERE sl3.item_id = i.id AND sl3.branch_id = ? AND sl3.hpp_value IS NOT NULL AND sl3.hpp_value > 0
                 ORDER BY sl3.created_at DESC LIMIT 1),
                0.0
            ) AS REAL)                      AS total_value
        FROM items i
        LEFT JOIN item_units iu  ON iu.item_id = i.id AND iu.is_base = 1
        LEFT JOIN categories cat ON cat.id = i.category_id
        LEFT JOIN stock_ledger sl ON sl.item_id = i.id AND sl.unit_id = iu.id AND sl.branch_id = ?
        WHERE i.is_active = 1
        GROUP BY i.id, iu.id
        HAVING current_qty > 0
        ORDER BY total_value DESC
    "#;

/// Laporan Valuasi Stok — Current stock with HPP value
#[tauri::command]
pub async fn get_stock_valuation(
    branch_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<StockValuationRow>, String> {
    let query = STOCK_VALUATION_SQL;

    sqlx::query_as::<_, StockValuationRow>(query)
        .bind(&branch_id)
        .bind(&branch_id)
        .bind(&branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Kadaluarsa — Items expiring within N days
#[tauri::command]
pub async fn get_expiring_items(
    branch_id: String,
    days_ahead: i64,
    state: State<'_, AppState>,
) -> Result<Vec<ExpiringItemRow>, String> {
    let query = r#"
        SELECT
            i.name                          AS item_name,
            i.sku,
            (SELECT name FROM categories WHERE id = i.category_id) AS category_name,
            sl.batch_no,
            sl.expiry_date,
            CAST(COALESCE(SUM(sl.qty_change), 0.0) AS REAL) AS qty,
            CAST(julianday(sl.expiry_date) - julianday('now') AS INTEGER) AS days_left
        FROM stock_ledger sl
        JOIN items i ON sl.item_id = i.id
        WHERE sl.branch_id = ?
          AND sl.direction = 'in'
          AND sl.expiry_date IS NOT NULL
          AND sl.expiry_date != ''
          AND date(sl.expiry_date) <= date('now','localtime', '+' || ? || ' days')
          AND date(sl.expiry_date) >= date('now','localtime')
        GROUP BY sl.item_id, sl.batch_no, sl.expiry_date
        HAVING qty > 0
        ORDER BY sl.expiry_date ASC
    "#;

    sqlx::query_as::<_, ExpiringItemRow>(query)
        .bind(&branch_id)
        .bind(days_ahead)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Hutang Dagang — Outstanding payables to suppliers
#[tauri::command]
pub async fn get_outstanding_payables(
    branch_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<OutstandingPayableRow>, String> {
    let query = r#"
        SELECT
            p.id                                            AS purchase_id,
            s.name                                         AS supplier_name,
            p.invoice_no,
            p.total_amount,
            CAST(COALESCE(SUM(pp.amount), 0.0) AS REAL)                    AS paid_amount,
            CAST(COALESCE(p.total_amount, 0.0) - COALESCE(SUM(pp.amount), 0.0) AS REAL) AS balance,
            p.created_at
        FROM purchases p
        JOIN suppliers s ON p.supplier_id = s.id
        LEFT JOIN purchase_payments pp ON pp.purchase_id = p.id
        WHERE p.branch_id = ?
          AND p.status != 'paid'
        GROUP BY p.id
        HAVING balance > 0
        ORDER BY p.created_at ASC
    "#;

    sqlx::query_as::<_, OutstandingPayableRow>(query)
        .bind(&branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Pembelian — Purchase summary per supplier
#[tauri::command]
pub async fn get_purchase_summary(
    branch_id: String,
    date_from: String,
    date_to: String,
    state: State<'_, AppState>,
) -> Result<Vec<PurchaseSummaryRow>, String> {
    let query = r#"
        SELECT
            s.name                        AS supplier_name,
            COUNT(p.id)                   AS purchase_count,
            CAST(COALESCE(SUM(p.total_amount), 0.0) AS REAL) AS total_amount,
            CAST(COALESCE(SUM(pp.paid), 0.0) AS REAL)     AS paid_amount
        FROM purchases p
        JOIN suppliers s ON p.supplier_id = s.id
        LEFT JOIN (
            SELECT purchase_id, SUM(amount) AS paid
            FROM purchase_payments
            GROUP BY purchase_id
        ) pp ON pp.purchase_id = p.id
        WHERE p.branch_id = ?
          AND date(p.created_at, 'localtime') BETWEEN date(?) AND date(?)
        GROUP BY p.supplier_id
        ORDER BY total_amount DESC
    "#;

    sqlx::query_as::<_, PurchaseSummaryRow>(query)
        .bind(&branch_id)
        .bind(&date_from)
        .bind(&date_to)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// What one supplier charged for one item. Prices and quantities are in the item's base unit,
/// so a supplier who invoices by the box compares fairly with one who invoices by the piece.
#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct SupplierPriceRow {
    pub item_id: String,
    pub item_name: String,
    pub sku: String,
    pub unit_name: Option<String>,
    pub supplier_id: String,
    pub supplier_name: String,
    pub purchase_count: i64,
    pub qty: f64,
    pub total_value: f64,
    pub avg_price: f64,
    pub min_price: f64,
    pub max_price: f64,
    pub last_price: f64,
    pub last_date: String,
}

/// Reads goods actually received (with or without a PO). Free goods (price 0) are left out,
/// otherwise a bonus line would make its supplier look like the cheapest.
pub(crate) async fn supplier_price_rows(
    pool: &sqlx::SqlitePool,
    branch_id: &str,
    date_from: &str,
    date_to: &str,
) -> Result<Vec<SupplierPriceRow>, String> {
    let query = r#"
        WITH bought AS (
            SELECT
                pl.item_id, p.supplier_id, p.id AS purchase_id, p.created_at, p.rowid AS seq,
                pl.qty_received * CASE WHEN u.conversion > 0 THEN u.conversion ELSE 1 END AS qty,
                pl.price_per_unit / CASE WHEN u.conversion > 0 THEN u.conversion ELSE 1 END AS price,
                pl.qty_received * pl.price_per_unit AS value
            FROM purchase_lines pl
            JOIN purchases p ON p.id = pl.purchase_id
            LEFT JOIN item_units u ON u.id = pl.unit_id
            WHERE p.branch_id = ?
              AND p.deleted_at IS NULL AND pl.deleted_at IS NULL
              AND date(p.created_at, 'localtime') BETWEEN date(?) AND date(?)
              AND pl.qty_received > 0 AND pl.price_per_unit > 0
        ),
        ranked AS (
            SELECT *, ROW_NUMBER() OVER (PARTITION BY item_id, supplier_id ORDER BY created_at DESC, seq DESC) AS newest
            FROM bought
        )
        SELECT
            r.item_id,
            i.name AS item_name,
            i.sku,
            (SELECT unit_name FROM item_units WHERE item_id = r.item_id AND is_base = 1 LIMIT 1) AS unit_name,
            r.supplier_id,
            s.name AS supplier_name,
            COUNT(DISTINCT r.purchase_id) AS purchase_count,
            CAST(SUM(r.qty) AS REAL) AS qty,
            CAST(SUM(r.value) AS REAL) AS total_value,
            CAST(SUM(r.value) / SUM(r.qty) AS REAL) AS avg_price,
            CAST(MIN(r.price) AS REAL) AS min_price,
            CAST(MAX(r.price) AS REAL) AS max_price,
            CAST(MAX(CASE WHEN r.newest = 1 THEN r.price END) AS REAL) AS last_price,
            MAX(CASE WHEN r.newest = 1 THEN date(r.created_at, 'localtime') END) AS last_date
        FROM ranked r
        JOIN items i ON i.id = r.item_id
        JOIN suppliers s ON s.id = r.supplier_id
        GROUP BY r.item_id, r.supplier_id
        ORDER BY i.name COLLATE NOCASE, r.item_id, avg_price
    "#;

    sqlx::query_as::<_, SupplierPriceRow>(query)
        .bind(branch_id)
        .bind(date_from)
        .bind(date_to)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Banding Harga Pemasok — buying price per item, side by side per supplier
#[tauri::command]
pub async fn get_supplier_price_comparison(
    branch_id: String,
    date_from: String,
    date_to: String,
    state: State<'_, AppState>,
) -> Result<Vec<SupplierPriceRow>, String> {
    supplier_price_rows(&state.db_pool, &branch_id, &date_from, &date_to).await
}

/// One received invoice line, for the assistant's purchase-history tool.
#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct PurchaseHistoryRow {
    pub date: String,
    pub invoice_no: Option<String>,
    pub supplier_id: String,
    pub supplier_name: String,
    pub item_id: String,
    pub item_name: String,
    pub sku: String,
    pub unit_name: Option<String>,
    pub qty: f64,
    pub price_per_unit: f64,
    pub subtotal: f64,
    pub without_po: bool,
}

pub(crate) async fn purchase_history_rows(
    pool: &sqlx::SqlitePool,
    branch_id: &str,
    date_from: &str,
    date_to: &str,
) -> Result<Vec<PurchaseHistoryRow>, String> {
    let query = r#"
        SELECT
            date(p.created_at, 'localtime') AS date,
            p.invoice_no,
            p.supplier_id,
            s.name AS supplier_name,
            pl.item_id,
            i.name AS item_name,
            i.sku,
            u.unit_name,
            CAST(pl.qty_received AS REAL) AS qty,
            CAST(pl.price_per_unit AS REAL) AS price_per_unit,
            CAST(pl.qty_received * pl.price_per_unit AS REAL) AS subtotal,
            p.po_id IS NULL AS without_po
        FROM purchase_lines pl
        JOIN purchases p ON p.id = pl.purchase_id
        JOIN suppliers s ON s.id = p.supplier_id
        JOIN items i ON i.id = pl.item_id
        LEFT JOIN item_units u ON u.id = pl.unit_id
        WHERE p.branch_id = ?
          AND p.deleted_at IS NULL AND pl.deleted_at IS NULL
          AND date(p.created_at, 'localtime') BETWEEN date(?) AND date(?)
          AND pl.qty_received > 0
        ORDER BY p.created_at DESC, p.rowid DESC, i.name COLLATE NOCASE
    "#;

    sqlx::query_as::<_, PurchaseHistoryRow>(query)
        .bind(branch_id)
        .bind(date_from)
        .bind(date_to)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Pelanggan — Customer spending report
#[tauri::command]
pub async fn get_customer_report(
    branch_id: String,
    date_from: String,
    date_to: String,
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<CustomerReportRow>, String> {
    let query = r#"
        SELECT
            COALESCE(c.name, 'Pelanggan Umum') AS customer_name,
            COALESCE(c.customer_tier, 'regular') AS customer_tier,
            COUNT(s.id)                        AS transaction_count,
            CAST(COALESCE(SUM(s.grand_total), 0.0) AS REAL) AS total_spent
        FROM sales s
        LEFT JOIN customers c ON s.customer_id = c.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
          AND date(s.created_at) BETWEEN date(?) AND date(?)
        GROUP BY s.customer_id
        ORDER BY total_spent DESC
        LIMIT ?
    "#;

    sqlx::query_as::<_, CustomerReportRow>(query)
        .bind(&branch_id)
        .bind(&date_from)
        .bind(&date_to)
        .bind(limit)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

// ============================================================
// COMPREHENSIVE DETAILED SALES REPORTS (OVERHAUL)
// ============================================================

#[derive(Debug, Deserialize)]
pub struct SalesReportFilter {
    pub branch_id: String,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub tx_from: Option<String>,
    pub tx_to: Option<String>,
    pub customer_id: Option<String>,
    pub user_id: Option<String>,
    pub payment_method: Option<String>,
    pub category_id: Option<String>,
    pub price_type: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct SalesRecapReportRow {
    pub sale_id: String,
    pub transaction_no: String,
    pub created_at: String,
    pub status: String,
    pub price_type: String,
    pub customer_name: String,
    pub customer_tier: String,
    pub cashier_name: String,
    pub total_amount: f64,
    pub discount_amount: f64,
    pub tax_amount: f64,
    pub grand_total: f64,
    pub total_cogs: f64,
    pub gross_profit: f64,
    pub gross_margin: f64,
    pub payment_methods: String,
    pub total_items: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct SalesLineReportRow {
    pub sale_id: String,
    pub transaction_no: String,
    pub created_at: String,
    pub status: String,
    pub price_type: String,
    pub customer_name: String,
    pub cashier_name: String,
    pub line_id: String,
    pub item_id: String,
    pub item_name: String,
    pub sku: String,
    pub category_name: String,
    pub qty: f64,
    pub unit_name: String,
    pub price: f64,
    pub line_discount: f64,
    pub subtotal: f64,
    pub hpp_value: f64,
    pub line_cogs: f64,
    pub line_profit: f64,
    pub payment_methods: String,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct CashierSalesReportRow {
    pub user_id: String,
    pub cashier_name: String,
    pub role: String,
    pub transaction_count: i64,
    pub total_cash: f64,
    pub total_non_cash: f64,
    pub total_revenue: f64,
    pub total_discount: f64,
    pub total_cogs: f64,
    pub gross_profit: f64,
}

#[derive(Debug, Serialize, Deserialize, FromRow)]
pub struct DailySalesRecapRow {
    pub date: String,
    pub date_label: String,
    pub transaction_count: i64,
    pub total_cash: f64,
    pub total_non_cash: f64,
    pub total_revenue: f64,
    pub total_discount: f64,
    pub total_cogs: f64,
    pub gross_profit: f64,
    pub gross_margin: f64,
}

/// Laporan Penjualan Rekap (per Faktur / Nota)
#[tauri::command]
pub async fn get_sales_recap_report(
    filter: SalesReportFilter,
    state: State<'_, AppState>,
) -> Result<Vec<SalesRecapReportRow>, String> {
    let mut query = String::from(r#"
        SELECT
            s.id AS sale_id,
            s.transaction_no,
            s.created_at,
            s.status,
            s.price_type,
            COALESCE(c.name, 'Pelanggan Umum') AS customer_name,
            COALESCE(c.customer_tier, 'regular') AS customer_tier,
            COALESCE(u.name, u.username, 'Kasir') AS cashier_name,
            s.total_amount,
            s.discount_amount,
            s.tax_amount,
            s.grand_total,
            COALESCE(cogs.total_cogs, 0.0) AS total_cogs,
            (s.grand_total - COALESCE(cogs.total_cogs, 0.0)) AS gross_profit,
            CASE 
                WHEN s.grand_total > 0 THEN ROUND(((s.grand_total - COALESCE(cogs.total_cogs, 0.0)) / s.grand_total) * 100.0, 1)
                ELSE 0.0 
            END AS gross_margin,
            COALESCE((
                SELECT GROUP_CONCAT(DISTINCT method) FROM sale_payments WHERE sale_id = s.id
            ), 'cash') AS payment_methods,
            COALESCE(cogs.total_items, 0.0) AS total_items
        FROM sales s
        LEFT JOIN customers c ON s.customer_id = c.id
        LEFT JOIN users u ON s.user_id = u.id
        LEFT JOIN (
            SELECT sale_id, SUM(qty * hpp_value) AS total_cogs, SUM(qty) AS total_items
            FROM sale_lines
            GROUP BY sale_id
        ) cogs ON cogs.sale_id = s.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
    "#);

    if let Some(ref from) = filter.date_from {
        if !from.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at >= '{}'", from.replace("'", "''")));
        }
    }
    if let Some(ref to) = filter.date_to {
        if !to.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at <= '{}'", to.replace("'", "''")));
        }
    }
    if let Some(ref tx_from) = filter.tx_from {
        if !tx_from.trim().is_empty() {
            query.push_str(&format!(" AND s.transaction_no >= '{}'", tx_from.replace("'", "''")));
        }
    }
    if let Some(ref tx_to) = filter.tx_to {
        if !tx_to.trim().is_empty() {
            query.push_str(&format!(" AND s.transaction_no <= '{}'", tx_to.replace("'", "''")));
        }
    }
    if let Some(ref cust_id) = filter.customer_id {
        if !cust_id.trim().is_empty() {
            query.push_str(&format!(" AND s.customer_id = '{}'", cust_id.replace("'", "''")));
        }
    }
    if let Some(ref uid) = filter.user_id {
        if !uid.trim().is_empty() {
            query.push_str(&format!(" AND s.user_id = '{}'", uid.replace("'", "''")));
        }
    }
    if let Some(ref method) = filter.payment_method {
        if !method.trim().is_empty() && method != "all" {
            query.push_str(&format!(" AND EXISTS (SELECT 1 FROM sale_payments sp WHERE sp.sale_id = s.id AND sp.method = '{}')", method.replace("'", "''")));
        }
    }
    if let Some(ref p_type) = filter.price_type {
        if !p_type.trim().is_empty() && p_type != "all" {
            query.push_str(&format!(" AND s.price_type = '{}'", p_type.replace("'", "''")));
        }
    }

    query.push_str(" ORDER BY s.created_at DESC");

    sqlx::query_as::<_, SalesRecapReportRow>(&query)
        .bind(&filter.branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Penjualan Detail (Rincian Item per Baris Penjualan)
#[tauri::command]
pub async fn get_detailed_sales_lines(
    filter: SalesReportFilter,
    state: State<'_, AppState>,
) -> Result<Vec<SalesLineReportRow>, String> {
    let mut query = String::from(r#"
        SELECT
            s.id AS sale_id,
            s.transaction_no,
            s.created_at,
            s.status,
            s.price_type,
            COALESCE(c.name, 'Pelanggan Umum') AS customer_name,
            COALESCE(u.name, u.username, 'Kasir') AS cashier_name,
            sl.id AS line_id,
            sl.item_id,
            COALESCE(i.name, sl.item_id) AS item_name,
            COALESCE(i.sku, '-') AS sku,
            COALESCE(cat.name, 'Umum') AS category_name,
            sl.qty,
            COALESCE(iu.unit_name, sl.unit_id) AS unit_name,
            sl.price,
            sl.discount_amount AS line_discount,
            sl.subtotal,
            sl.hpp_value,
            (sl.qty * sl.hpp_value) AS line_cogs,
            (sl.subtotal - (sl.qty * sl.hpp_value)) AS line_profit,
            COALESCE((
                SELECT GROUP_CONCAT(DISTINCT method) FROM sale_payments WHERE sale_id = s.id
            ), 'cash') AS payment_methods
        FROM sales s
        JOIN sale_lines sl ON sl.sale_id = s.id
        LEFT JOIN items i ON sl.item_id = i.id
        LEFT JOIN item_units iu ON sl.unit_id = iu.id
        LEFT JOIN categories cat ON i.category_id = cat.id
        LEFT JOIN customers c ON s.customer_id = c.id
        LEFT JOIN users u ON s.user_id = u.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
    "#);

    if let Some(ref from) = filter.date_from {
        if !from.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at >= '{}'", from.replace("'", "''")));
        }
    }
    if let Some(ref to) = filter.date_to {
        if !to.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at <= '{}'", to.replace("'", "''")));
        }
    }
    if let Some(ref tx_from) = filter.tx_from {
        if !tx_from.trim().is_empty() {
            query.push_str(&format!(" AND s.transaction_no >= '{}'", tx_from.replace("'", "''")));
        }
    }
    if let Some(ref tx_to) = filter.tx_to {
        if !tx_to.trim().is_empty() {
            query.push_str(&format!(" AND s.transaction_no <= '{}'", tx_to.replace("'", "''")));
        }
    }
    if let Some(ref cust_id) = filter.customer_id {
        if !cust_id.trim().is_empty() {
            query.push_str(&format!(" AND s.customer_id = '{}'", cust_id.replace("'", "''")));
        }
    }
    if let Some(ref uid) = filter.user_id {
        if !uid.trim().is_empty() {
            query.push_str(&format!(" AND s.user_id = '{}'", uid.replace("'", "''")));
        }
    }
    if let Some(ref cat_id) = filter.category_id {
        if !cat_id.trim().is_empty() {
            query.push_str(&format!(" AND i.category_id = '{}'", cat_id.replace("'", "''")));
        }
    }
    if let Some(ref method) = filter.payment_method {
        if !method.trim().is_empty() && method != "all" {
            query.push_str(&format!(" AND EXISTS (SELECT 1 FROM sale_payments sp WHERE sp.sale_id = s.id AND sp.method = '{}')", method.replace("'", "''")));
        }
    }

    query.push_str(" ORDER BY s.created_at DESC, sl.id ASC");

    sqlx::query_as::<_, SalesLineReportRow>(&query)
        .bind(&filter.branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Jual Per Kasir / User
#[tauri::command]
pub async fn get_sales_by_cashier_summary(
    filter: SalesReportFilter,
    state: State<'_, AppState>,
) -> Result<Vec<CashierSalesReportRow>, String> {
    let mut query = String::from(r#"
        SELECT
            COALESCE(u.id, 'unknown') AS user_id,
            COALESCE(u.name, u.username, 'Kasir Umum') AS cashier_name,
            COALESCE(u.role, 'cashier') AS role,
            COUNT(DISTINCT s.id) AS transaction_count,
            COALESCE(SUM(sp_cash.cash_amt), 0.0) AS total_cash,
            COALESCE(SUM(sp_noncash.noncash_amt), 0.0) AS total_non_cash,
            COALESCE(SUM(s.grand_total), 0.0) AS total_revenue,
            COALESCE(SUM(s.discount_amount), 0.0) AS total_discount,
            COALESCE(SUM(sl_cogs.cogs_amt), 0.0) AS total_cogs,
            COALESCE(SUM(s.grand_total), 0.0) - COALESCE(SUM(sl_cogs.cogs_amt), 0.0) AS gross_profit
        FROM sales s
        LEFT JOIN users u ON s.user_id = u.id
        LEFT JOIN (
            SELECT sale_id, SUM(amount) AS cash_amt
            FROM sale_payments
            WHERE method = 'cash'
            GROUP BY sale_id
        ) sp_cash ON sp_cash.sale_id = s.id
        LEFT JOIN (
            SELECT sale_id, SUM(amount) AS noncash_amt
            FROM sale_payments
            WHERE method != 'cash'
            GROUP BY sale_id
        ) sp_noncash ON sp_noncash.sale_id = s.id
        LEFT JOIN (
            SELECT sale_id, SUM(qty * hpp_value) AS cogs_amt
            FROM sale_lines
            GROUP BY sale_id
        ) sl_cogs ON sl_cogs.sale_id = s.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
    "#);

    if let Some(ref from) = filter.date_from {
        if !from.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at >= '{}'", from.replace("'", "''")));
        }
    }
    if let Some(ref to) = filter.date_to {
        if !to.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at <= '{}'", to.replace("'", "''")));
        }
    }
    if let Some(ref uid) = filter.user_id {
        if !uid.trim().is_empty() {
            query.push_str(&format!(" AND s.user_id = '{}'", uid.replace("'", "''")));
        }
    }

    query.push_str(" GROUP BY s.user_id ORDER BY total_revenue DESC");

    sqlx::query_as::<_, CashierSalesReportRow>(&query)
        .bind(&filter.branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

/// Laporan Penjualan Harian
#[tauri::command]
pub async fn get_daily_sales_recap(
    filter: SalesReportFilter,
    state: State<'_, AppState>,
) -> Result<Vec<DailySalesRecapRow>, String> {
    let mut query = String::from(r#"
        SELECT
            strftime('%Y-%m-%d', s.created_at) AS date,
            strftime('%d/%m/%Y', s.created_at) AS date_label,
            COUNT(DISTINCT s.id) AS transaction_count,
            COALESCE(SUM(sp_cash.cash_amt), 0.0) AS total_cash,
            COALESCE(SUM(sp_noncash.noncash_amt), 0.0) AS total_non_cash,
            COALESCE(SUM(s.grand_total), 0.0) AS total_revenue,
            COALESCE(SUM(s.discount_amount), 0.0) AS total_discount,
            COALESCE(SUM(sl_cogs.cogs_amt), 0.0) AS total_cogs,
            COALESCE(SUM(s.grand_total), 0.0) - COALESCE(SUM(sl_cogs.cogs_amt), 0.0) AS gross_profit,
            CASE 
                WHEN SUM(s.grand_total) > 0 THEN ROUND(((SUM(s.grand_total) - COALESCE(SUM(sl_cogs.cogs_amt), 0.0)) / SUM(s.grand_total)) * 100.0, 1)
                ELSE 0.0 
            END AS gross_margin
        FROM sales s
        LEFT JOIN (
            SELECT sale_id, SUM(amount) AS cash_amt
            FROM sale_payments
            WHERE method = 'cash'
            GROUP BY sale_id
        ) sp_cash ON sp_cash.sale_id = s.id
        LEFT JOIN (
            SELECT sale_id, SUM(amount) AS noncash_amt
            FROM sale_payments
            WHERE method != 'cash'
            GROUP BY sale_id
        ) sp_noncash ON sp_noncash.sale_id = s.id
        LEFT JOIN (
            SELECT sale_id, SUM(qty * hpp_value) AS cogs_amt
            FROM sale_lines
            GROUP BY sale_id
        ) sl_cogs ON sl_cogs.sale_id = s.id
        WHERE s.branch_id = ?
          AND s.status = 'completed'
    "#);

    if let Some(ref from) = filter.date_from {
        if !from.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at >= '{}'", from.replace("'", "''")));
        }
    }
    if let Some(ref to) = filter.date_to {
        if !to.trim().is_empty() {
            query.push_str(&format!(" AND s.created_at <= '{}'", to.replace("'", "''")));
        }
    }
    if let Some(ref cust_id) = filter.customer_id {
        if !cust_id.trim().is_empty() {
            query.push_str(&format!(" AND s.customer_id = '{}'", cust_id.replace("'", "''")));
        }
    }
    if let Some(ref uid) = filter.user_id {
        if !uid.trim().is_empty() {
            query.push_str(&format!(" AND s.user_id = '{}'", uid.replace("'", "''")));
        }
    }

    query.push_str(" GROUP BY strftime('%Y-%m-%d', s.created_at) ORDER BY date DESC");

    sqlx::query_as::<_, DailySalesRecapRow>(&query)
        .bind(&filter.branch_id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}


#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[tokio::test]
    async fn stock_valuation_reads_items_that_have_no_costed_purchase_yet() {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        for ddl in [
            "CREATE TABLE categories (id TEXT PRIMARY KEY, name TEXT)",
            "CREATE TABLE items (id TEXT PRIMARY KEY, name TEXT, sku TEXT, category_id TEXT, is_active INTEGER DEFAULT 1)",
            "CREATE TABLE item_units (id TEXT PRIMARY KEY, item_id TEXT, unit_name TEXT, is_base INTEGER)",
            "CREATE TABLE stock_ledger (item_id TEXT, unit_id TEXT, branch_id TEXT, direction TEXT, qty_change INTEGER, hpp_value INTEGER, created_at TEXT)",
            "INSERT INTO items (id, name, sku) VALUES ('free', 'Tanpa harga beli', 'A'), ('costed', 'Ada harga beli', 'B')",
            "INSERT INTO item_units VALUES ('u1', 'free', 'pcs', 1), ('u2', 'costed', 'pcs', 1)",
            // Whole numbers in INTEGER columns, and no costed entry at all for the first item.
            "INSERT INTO stock_ledger VALUES ('free', 'u1', 'b1', 'in', 5, 0, '2026-01-01'), ('costed', 'u2', 'b1', 'in', 10, 3000, '2026-01-01')",
        ] {
            sqlx::query(ddl).execute(&pool).await.unwrap();
        }
        let rows = sqlx::query_as::<_, StockValuationRow>(STOCK_VALUATION_SQL)
            .bind("b1")
            .bind("b1")
            .bind("b1")
            .fetch_all(&pool)
            .await
            .expect("the valuation must decode whatever types SQLite stored");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].item_name.as_str(), rows[0].current_qty, rows[0].avg_hpp, rows[0].total_value), ("Ada harga beli", 10.0, 3000.0, 30000.0));
        assert_eq!((rows[1].avg_hpp, rows[1].total_value), (0.0, 0.0));
    }
}
