use crate::db::models::sales::{CreateSaleInput, Sale};
use crate::AppState;
use chrono::Local;
use tauri::State;
use uuid::Uuid;

pub async fn generate_unique_transaction_no(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    branch_id: &str,
) -> Result<String, String> {
    // 1. Determine monthly period identifier e.g. "202609" and short format "2609"
    let date_str = Local::now().format("%Y%m").to_string();
    let display_date = Local::now().format("%y%m").to_string();

    // 2. Fetch current counter for this branch and month, or initialize
    let mut counter: i64 = match sqlx::query_scalar::<_, i64>(
        "SELECT counter FROM transaction_counters WHERE branch_id = ? AND date_str = ?"
    )
    .bind(branch_id)
    .bind(&date_str)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| e.to_string())? {
        Some(c) => c,
        None => 0,
    };

    // 3. Increment and verify uniqueness against existing sales
    loop {
        counter += 1;
        let candidate_no = format!("{:04}/KSR/{}", counter, display_date);

        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sales WHERE transaction_no = ?")
            .bind(&candidate_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|e| e.to_string())?;

        if exists.is_none() {
            // Update counter in transaction_counters table
            sqlx::query(
                "INSERT INTO transaction_counters (branch_id, date_str, counter) VALUES (?, ?, ?)
                 ON CONFLICT(branch_id, date_str) DO UPDATE SET counter = excluded.counter"
            )
            .bind(branch_id)
            .bind(&date_str)
            .bind(counter)
            .execute(&mut **tx)
            .await
            .map_err(|e| e.to_string())?;

            return Ok(candidate_no);
        }
    }
}

#[tauri::command]
pub async fn get_next_transaction_no(
    branch_id: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let display_date = Local::now().format("%y%m").to_string();
    let date_str = Local::now().format("%Y%m").to_string();

    let mut counter: i64 = sqlx::query_scalar(
        "SELECT counter FROM transaction_counters WHERE branch_id = ? AND date_str = ?"
    )
    .bind(&branch_id)
    .bind(&date_str)
    .fetch_optional(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?
    .unwrap_or(0);

    // Preview next available number without committing
    loop {
        counter += 1;
        let candidate_no = format!("{:04}/KSR/{}", counter, display_date);
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sales WHERE transaction_no = ?")
            .bind(&candidate_no)
            .fetch_optional(&state.db_pool)
            .await
            .map_err(|e| e.to_string())?;

        if exists.is_none() {
            return Ok(candidate_no);
        }
    }
}

/// Returns `requested` if it is a real branch, otherwise the database's first branch (the one
/// `create_sale` falls back to), otherwise `requested` unchanged.
pub(crate) async fn resolve_existing_branch(pool: &sqlx::SqlitePool, requested: String) -> String {
    let exists: Option<String> = sqlx::query_scalar("SELECT id FROM branches WHERE id = ?")
        .bind(&requested)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
    if exists.is_some() {
        return requested;
    }
    sqlx::query_scalar("SELECT id FROM branches LIMIT 1")
        .fetch_optional(pool)
        .await
        .unwrap_or(None)
        .unwrap_or(requested)
}

#[tauri::command]
pub async fn create_sale(
    input: CreateSaleInput,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let mut tx = state.db_pool.begin().await.map_err(|e| e.to_string())?;

    let sale_id = Uuid::new_v4().to_string();

    // 1. Resolve and validate branch_id against branches table
    let valid_branch_id: String = {
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM branches WHERE id = ?")
            .bind(&input.branch_id)
            .fetch_optional(&mut *tx)
            .await
            .unwrap_or(None);
        if let Some(b) = exists {
            b
        } else {
            let first_branch: Option<String> = sqlx::query_scalar("SELECT id FROM branches LIMIT 1")
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
            match first_branch {
                Some(b) => b,
                None => {
                    let _ = sqlx::query("INSERT OR IGNORE INTO branches (id, name, mode) VALUES ('branch_001', 'Kivo Main HQ', 'local')")
                        .execute(&mut *tx)
                        .await;
                    "branch_001".to_string()
                }
            }
        }
    };

    let transaction_no = generate_unique_transaction_no(&mut tx, &valid_branch_id).await?;

    // 2. Resolve and validate user_id against users table
    let valid_user_id: Option<String> = if let Some(ref uid) = input.user_id {
        let trimmed = uid.trim();
        if trimmed.is_empty() {
            None
        } else {
            let exists: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE id = ?")
                .bind(trimmed)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
            if exists.is_some() {
                Some(trimmed.to_string())
            } else {
                sqlx::query_scalar("SELECT id FROM users LIMIT 1")
                    .fetch_optional(&mut *tx)
                    .await
                    .unwrap_or(None)
            }
        }
    } else {
        sqlx::query_scalar("SELECT id FROM users LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .unwrap_or(None)
    };

    // 3. Resolve and validate customer_id against customers table
    let valid_customer_id: Option<String> = if let Some(ref cid) = input.customer_id {
        let trimmed = cid.trim();
        if trimmed.is_empty() {
            None
        } else {
            let exists: Option<String> = sqlx::query_scalar("SELECT id FROM customers WHERE id = ?")
                .bind(trimmed)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
            if exists.is_some() {
                Some(trimmed.to_string())
            } else {
                None
            }
        }
    } else {
        None
    };

    // Call discount engine for double-checking and applying promos
    let lines_for_discount = input
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| crate::db::models::promos::CartLineForDiscount {
            item_id: l.item_id.clone(),
            unit_id: l.unit_id.clone(),
            category_id: None,
            qty: l.qty,
            price: l.price,
            line_index: i,
        })
        .collect();

    // Get customer tier if not walk-in
    let customer_tier = if let Some(ref cid) = valid_customer_id {
        let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE customer_id = ?")
            .bind(cid)
            .fetch_optional(&mut *tx)
            .await
            .unwrap_or(None);

        if member.is_some() {
            Some("member".to_string())
        } else {
            Some("regular".to_string())
        }
    } else {
        None
    };

    let discount_res = crate::commands::promos::calculate_discounts_internal(
        &state.db_pool,
        lines_for_discount,
        customer_tier,
    )
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query(
        r#"INSERT INTO sales (id, transaction_no, branch_id, customer_id, user_id, total_amount, discount_amount, tax_amount, grand_total, status, price_type, notes)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'completed', ?, ?)"#
    )
    .bind(&sale_id).bind(&transaction_no).bind(&valid_branch_id).bind(&valid_customer_id).bind(&valid_user_id)
    .bind(input.total_amount).bind(input.discount_amount).bind(input.tax_amount).bind(input.grand_total)
    .bind(&input.price_type).bind(&input.notes)
    .execute(&mut *tx).await.map_err(|e| e.to_string())?;

    // Record applied promos (only if promo_id actually exists in promos table)
    for applied in discount_res.line_discounts {
        let promo_exists: Option<String> = sqlx::query_scalar("SELECT id FROM promos WHERE id = ?")
            .bind(&applied.promo_id)
            .fetch_optional(&mut *tx)
            .await
            .unwrap_or(None);
        if let Some(pid) = promo_exists {
            let spa_id = Uuid::new_v4().to_string();
            let _ = sqlx::query(
                "INSERT INTO sale_promo_applications (id, sale_id, promo_id, discount_amount, applied_to) VALUES (?, ?, ?, ?, ?)"
            )
            .bind(&spa_id).bind(&sale_id).bind(&pid).bind(applied.discount_amount).bind("line_id_placeholder")
            .execute(&mut *tx).await;
        }
    }

    if discount_res.cart_discount > 0.0 {
        if let Some(ref pid) = discount_res.cart_discount_promo_id {
            let promo_exists: Option<String> = sqlx::query_scalar("SELECT id FROM promos WHERE id = ?")
                .bind(pid)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
            if let Some(p) = promo_exists {
                let spa_id = Uuid::new_v4().to_string();
                let _ = sqlx::query(
                    "INSERT INTO sale_promo_applications (id, sale_id, promo_id, discount_amount, applied_to) VALUES (?, ?, ?, ?, ?)"
                )
                .bind(&spa_id).bind(&sale_id).bind(&p).bind(discount_res.cart_discount).bind("cart")
                .execute(&mut *tx).await;
            }
        }
    }

    // Fetch global HPP method
    let hpp_method: String = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'hpp_method'")
        .fetch_optional(&mut *tx).await.unwrap_or(None).unwrap_or_else(|| "avg".to_string());

    let mut actual_cogs_total = 0.0;

    for line in &input.lines {
        // Validate and resolve unit_id in item_units table
        let valid_unit_id: String = {
            let unit_exists: Option<String> = sqlx::query_scalar("SELECT id FROM item_units WHERE id = ?")
                .bind(&line.unit_id)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);

            if let Some(uid) = unit_exists {
                uid
            } else {
                let item_unit: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM item_units WHERE item_id = ? ORDER BY is_base DESC LIMIT 1"
                )
                .bind(&line.item_id)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);

                if let Some(uid) = item_unit {
                    uid
                } else {
                    let new_uid = Uuid::new_v4().to_string();
                    let _ = sqlx::query(
                        "INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES (?, ?, 'PCS', 1.0, 1)"
                    )
                    .bind(&new_uid)
                    .bind(&line.item_id)
                    .execute(&mut *tx)
                    .await;
                    new_uid
                }
            }
        };

        let mut line_hpp_value = line.hpp_value; // fallback to frontend value
        // The item's own cost price: the last resort before a sale would be booked at cost 0.
        let item_cost = crate::commands::costing::item_cost_price(&mut *tx, &line.item_id).await;

        if hpp_method == "avg" {
            // Keep using the latest moving average from ledger or frontend
            let latest_hpp: Option<f64> = sqlx::query_scalar(
                "SELECT hpp_value FROM stock_ledger WHERE item_id = ? AND hpp_value > 0 ORDER BY created_at DESC LIMIT 1"
            )
            .bind(&line.item_id)
            .fetch_optional(&mut *tx).await.unwrap_or(None);
            
            line_hpp_value = crate::commands::costing::pick_cost(latest_hpp, line.hpp_value, item_cost);
        } else {
            // FIFO or LIFO
            let order_dir = if hpp_method == "lifo" { "DESC" } else { "ASC" };
            let query = format!(
                "SELECT id, (qty_change - qty_consumed) as remaining, hpp_value 
                 FROM stock_ledger 
                 WHERE item_id = ? AND branch_id = ? AND direction = 'in' AND (qty_change - qty_consumed) > 0 
                 ORDER BY created_at {}", order_dir
            );
            
            let layers: Vec<(String, f64, f64)> = sqlx::query_as(&query)
                .bind(&line.item_id).bind(&valid_branch_id)
                .fetch_all(&mut *tx).await.unwrap_or_default();

            let mut qty_to_consume = line.qty;
            let mut total_cost_for_line = 0.0;

            // A layer received without a cost (opening stock) would otherwise sell at 0.
            let zero_cost_fallback = crate::commands::costing::pick_cost(None, line.hpp_value, item_cost);

            for (layer_id, remaining, cost) in layers {
                if qty_to_consume <= 0.0 { break; }

                let consume = if remaining > qty_to_consume { qty_to_consume } else { remaining };
                let layer_cost = if cost > 0.0 { cost } else { zero_cost_fallback };
                total_cost_for_line += consume * layer_cost;
                qty_to_consume -= consume;

                let _ = sqlx::query("UPDATE stock_ledger SET qty_consumed = qty_consumed + ? WHERE id = ?")
                    .bind(consume).bind(&layer_id)
                    .execute(&mut *tx).await;
            }
            
            // If there's still qty_to_consume (selling more than we have layers for), use the last known cost for the remainder
            if qty_to_consume > 0.0 {
                let ledger_fallback: Option<f64> = sqlx::query_scalar(
                    "SELECT hpp_value FROM stock_ledger WHERE item_id = ? AND hpp_value > 0 ORDER BY created_at DESC LIMIT 1"
                )
                .bind(&line.item_id)
                .fetch_optional(&mut *tx).await.unwrap_or(None);

                let fallback = crate::commands::costing::pick_cost(ledger_fallback, line.hpp_value, item_cost);
                total_cost_for_line += qty_to_consume * fallback;
            }

            // Average out the HPP for this specific sale line record
            if line.qty > 0.0 {
                line_hpp_value = total_cost_for_line / line.qty;
            }
        }

        actual_cogs_total += line.qty * line_hpp_value;

        let line_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"INSERT INTO sale_lines (id, sale_id, item_id, unit_id, qty, price_type, price, discount_amount, subtotal, hpp_value)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#
        )
        .bind(&line_id).bind(&sale_id).bind(&line.item_id).bind(&valid_unit_id)
        .bind(line.qty).bind(&line.price_type).bind(line.price).bind(line.discount_amount)
        .bind(line.qty * line.price - line.discount_amount).bind(line_hpp_value)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;

        // Update Stock Ledger (OUT)
        let ledger_id = Uuid::new_v4().to_string();
        let notes = format!("Sale {}", transaction_no);
        sqlx::query(
            "INSERT INTO stock_ledger (id, item_id, unit_id, branch_id, qty_change, direction, source_type, source_id, notes, hpp_value) VALUES (?, ?, ?, ?, ?, 'out', 'sale', ?, ?, ?)"
        )
        .bind(ledger_id).bind(&line.item_id).bind(&valid_unit_id).bind(&valid_branch_id)
        .bind(line.qty).bind(&sale_id).bind(&notes).bind(line_hpp_value)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Record Payments
    for payment in &input.payments {
        let payment_id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO sale_payments (id, sale_id, amount, method, reference) VALUES (?, ?, ?, ?, ?)"
        )
        .bind(&payment_id).bind(&sale_id).bind(payment.amount).bind(&payment.method).bind(&payment.reference)
        .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // -----------------------------------------------------
    // POST JOURNAL (Double Entry Accounting)
    // -----------------------------------------------------
    let mut journal_lines = Vec::new();

    let tax_mode: String = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'tax_mode'")
        .fetch_optional(&mut *tx).await.unwrap_or(None).unwrap_or_else(|| "none".to_string());

    let mut actual_sales_revenue = input.total_amount;
    if tax_mode == "include" && input.tax_amount > 0.0 {
        actual_sales_revenue -= input.tax_amount;
    }

    // 1. Credit Sales (Income) -> grand_total before discount if using full price logic, but simpler:
    // Actually, Penjualan is total_amount (before tax/discount), adjusted for include tax
    journal_lines.push(("acc_sales", 0.0, actual_sales_revenue, Some("Sales Revenue")));

    // 2. Debit Diskon Penjualan (Expense/Contra-Revenue)
    if input.discount_amount > 0.0 {
        journal_lines.push((
            "acc_disc",
            input.discount_amount,
            0.0,
            Some("Sales Discount"),
        ));
    }
    
    // 2.5 Credit Tax Payable (Liability)
    if input.tax_amount > 0.0 {
        journal_lines.push((
            "acc_tax",
            0.0,
            input.tax_amount,
            Some("Tax Payable"),
        ));
    }

    // 3. Debit Bank/Kas (Assets) based on payments
    for p in &input.payments {
        let acc = if p.method == "cash" {
            "acc_kas"
        } else {
            "acc_bank"
        };
        journal_lines.push((acc, p.amount, 0.0, Some("Payment Received")));
    }

    // Note: If payments don't match grand_total (e.g. they paid less, the rest is AR)
    let total_paid: f64 = input.payments.iter().map(|p| p.amount).sum();
    let change = total_paid - input.grand_total;
    // In POS we assume total_paid >= grand_total, and change is given back in cash
    if change > 0.0 {
        journal_lines.push(("acc_kas", 0.0, change, Some("Change Given")));
    } else if change < -0.01 {
        // Underpaid -> Accounts Receivable
        journal_lines.push((
            "acc_ar",
            input.grand_total - total_paid,
            0.0,
            Some("Accounts Receivable"),
        ));
    }

    // 4. COGS (Debit) and Inventory (Credit)
    let total_cogs = actual_cogs_total;
    if total_cogs > 0.0 {
        journal_lines.push(("acc_cogs", total_cogs, 0.0, Some("Cost of Goods Sold")));
        journal_lines.push(("acc_inv", 0.0, total_cogs, Some("Inventory Out")));
    }

    let notes = format!("Sale {}", transaction_no);
    if let Err(e) = crate::commands::accounting::post_journal(
        &mut tx,
        "sale",
        &sale_id,
        Some(&valid_branch_id),
        &notes,
        journal_lines,
    )
    .await {
        eprintln!("⚠️ [Sale Accounting] Non-fatal journal posting error: {}", e);
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    crate::commands::lan::notify_mutation("sales");

    Ok(sale_id)
}

pub(crate) async fn get_sales_pool(
    pool: &sqlx::SqlitePool,
    branch_id: String,
    customer_id: Option<String>,
    since: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<Sale>, String> {
    // create_sale stores a sale under the database's first branch when the requested branch does
    // not exist (e.g. a database imported from another PC with a different branch id). The UI
    // always asks for 'branch_001', so apply the same fallback here or those sales never show up.
    let branch_id = resolve_existing_branch(pool, branch_id).await;
    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let limit_clean = limit.filter(|&n| n > 0);

    // Filter and limit sales FIRST so the COGS lookup only runs for the rows actually returned.
    let mut inner = String::from("SELECT * FROM sales WHERE branch_id = ?");
    if customer_id.is_some() {
        inner.push_str(" AND customer_id = ?");
    }
    if since_clean.is_some() {
        inner.push_str(" AND COALESCE(datetime(created_at), created_at) >= datetime(?)");
    }
    inner.push_str(" ORDER BY COALESCE(datetime(created_at), created_at) DESC, rowid DESC");
    if limit_clean.is_some() {
        inner.push_str(" LIMIT ?");
    }

    let query = format!(
        "SELECT s.*,
                COALESCE((SELECT SUM(qty * hpp_value) FROM sale_lines WHERE sale_id = s.id), 0.0) as total_cogs
         FROM ({}) s",
        inner
    );

    let mut q = sqlx::query_as::<_, Sale>(&query).bind(&branch_id);
    if let Some(ref cid) = customer_id {
        q = q.bind(cid);
    }
    if let Some(ref s) = since_clean {
        q = q.bind(s);
    }
    if let Some(lim) = limit_clean {
        q = q.bind(lim);
    }

    q.fetch_all(pool).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_sales(
    branch_id: String,
    customer_id: Option<String>,
    since: Option<String>,
    limit: Option<i64>,
    state: State<'_, AppState>,
) -> Result<Vec<Sale>, String> {
    get_sales_pool(&state.db_pool, branch_id, customer_id, since, limit).await
}

/// Fast batch history loader for POS Riwayat (F7): fetches sales in the requested window plus all
/// their line items, payments, and cashier names in 4 indexed queries so opening and browsing
/// transaction details is instant.
pub(crate) async fn get_sales_history_pool(
    pool: &sqlx::SqlitePool,
    branch_id: String,
    since: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<crate::db::models::sales::SaleDetail>, String> {
    use std::collections::{HashMap, HashSet};

    let branch_id = resolve_existing_branch(pool, branch_id).await;
    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let limit_clean = limit.filter(|&n| n > 0);

    let mut sql = String::from("SELECT * FROM sales WHERE branch_id = ?");
    if since_clean.is_some() {
        sql.push_str(" AND COALESCE(datetime(created_at), created_at) >= datetime(?)");
    }
    sql.push_str(" ORDER BY COALESCE(datetime(created_at), created_at) DESC, rowid DESC");
    if limit_clean.is_some() {
        sql.push_str(" LIMIT ?");
    }

    let mut q = sqlx::query_as::<_, Sale>(&sql).bind(&branch_id);
    if let Some(ref s) = since_clean {
        q = q.bind(s);
    }
    if let Some(lim) = limit_clean {
        q = q.bind(lim);
    }
    let sales = q.fetch_all(pool).await.map_err(|e| e.to_string())?;
    if sales.is_empty() {
        return Ok(Vec::new());
    }

    let sale_ids: Vec<String> = sales.iter().map(|s| s.id.clone()).collect();
    let mut lines_by_sale: HashMap<String, Vec<crate::db::models::sales::SaleLine>> = HashMap::new();
    let mut payments_by_sale: HashMap<String, Vec<crate::db::models::sales::SalePayment>> = HashMap::new();

    // Chunk IN (...) clauses to stay well below SQLite's bind parameter limit.
    for chunk in sale_ids.chunks(400) {
        let placeholders = std::iter::repeat("?").take(chunk.len()).collect::<Vec<_>>().join(",");

        let lines_sql = format!(
            "SELECT sl.*, i.name as item_name, u.unit_name
             FROM sale_lines sl
             LEFT JOIN items i ON sl.item_id = i.id
             LEFT JOIN item_units u ON sl.unit_id = u.id
             WHERE sl.sale_id IN ({})",
            placeholders
        );
        let mut lq = sqlx::query_as::<_, crate::db::models::sales::SaleLine>(&lines_sql);
        for id in chunk {
            lq = lq.bind(id);
        }
        let rows = lq.fetch_all(pool).await.map_err(|e| e.to_string())?;
        for row in rows {
            lines_by_sale.entry(row.sale_id.clone()).or_default().push(row);
        }

        let pay_sql = format!(
            "SELECT * FROM sale_payments WHERE sale_id IN ({}) ORDER BY created_at ASC",
            placeholders
        );
        let mut pq = sqlx::query_as::<_, crate::db::models::sales::SalePayment>(&pay_sql);
        for id in chunk {
            pq = pq.bind(id);
        }
        let pays = pq.fetch_all(pool).await.map_err(|e| e.to_string())?;
        for pay in pays {
            payments_by_sale.entry(pay.sale_id.clone()).or_default().push(pay);
        }
    }

    let user_ids: Vec<String> = sales
        .iter()
        .filter_map(|s| s.user_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut cashier_names: HashMap<String, String> = HashMap::new();
    if !user_ids.is_empty() {
        for chunk in user_ids.chunks(400) {
            let placeholders = std::iter::repeat("?").take(chunk.len()).collect::<Vec<_>>().join(",");
            let user_sql = format!("SELECT id, name FROM users WHERE id IN ({})", placeholders);
            let mut uq = sqlx::query_as::<_, (String, String)>(&user_sql);
            for uid in chunk {
                uq = uq.bind(uid);
            }
            if let Ok(rows) = uq.fetch_all(pool).await {
                for (uid, name) in rows {
                    cashier_names.insert(uid, name);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(sales.len());
    for mut sale in sales {
        let lines = lines_by_sale.remove(&sale.id).unwrap_or_default();
        let payments = payments_by_sale.remove(&sale.id).unwrap_or_default();
        sale.total_cogs = Some(lines.iter().map(|l| l.qty * l.hpp_value).sum());
        let cashier_name = sale.user_id.as_ref().and_then(|uid| cashier_names.get(uid).cloned());
        out.push(crate::db::models::sales::SaleDetail {
            sale,
            lines,
            payments,
            cashier_name,
        });
    }

    Ok(out)
}

#[tauri::command]
pub async fn get_sales_history(
    branch_id: String,
    since: Option<String>,
    limit: Option<i64>,
    state: State<'_, AppState>,
) -> Result<Vec<crate::db::models::sales::SaleDetail>, String> {
    get_sales_history_pool(&state.db_pool, branch_id, since, limit).await
}

pub(crate) async fn resolve_sale_id(
    pool: &sqlx::SqlitePool,
    sale_id: Option<&str>,
    transaction_no: Option<&str>,
) -> Result<String, String> {
    if let Some(id) = sale_id.map(str::trim).filter(|s| !s.is_empty()) {
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM sales WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(found) = found {
            return Ok(found);
        }
        // Fallback: callers sometimes pass transaction_no in sale_id.
        let by_no: Option<String> = sqlx::query_scalar("SELECT id FROM sales WHERE transaction_no = ? LIMIT 1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
        return by_no.ok_or_else(|| format!("Transaksi '{}' tidak ditemukan.", id));
    }
    if let Some(no) = transaction_no.map(str::trim).filter(|s| !s.is_empty()) {
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM sales WHERE transaction_no = ? LIMIT 1")
            .bind(no)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
        return found.ok_or_else(|| format!("Transaksi '{}' tidak ditemukan.", no));
    }
    Err("sale_id atau transaction_no harus diisi.".to_string())
}

pub(crate) async fn get_sale_detail_pool(
    pool: &sqlx::SqlitePool,
    id: &str,
) -> Result<crate::db::models::sales::SaleDetail, String> {
    let mut sale = sqlx::query_as::<_, Sale>("SELECT * FROM sales WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;

    let lines = sqlx::query_as::<_, crate::db::models::sales::SaleLine>(
        r#"SELECT sl.*, i.name as item_name, u.unit_name 
           FROM sale_lines sl
           LEFT JOIN items i ON sl.item_id = i.id
           LEFT JOIN item_units u ON sl.unit_id = u.id
           WHERE sl.sale_id = ?"#,
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    sale.total_cogs = Some(lines.iter().map(|l| l.qty * l.hpp_value).sum());

    let payments = sqlx::query_as::<_, crate::db::models::sales::SalePayment>(
        "SELECT * FROM sale_payments WHERE sale_id = ? ORDER BY created_at ASC",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let cashier_name: Option<String> = if let Some(ref uid) = sale.user_id {
        sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
            .bind(uid)
            .fetch_optional(pool)
            .await
            .unwrap_or(None)
    } else {
        None
    };

    Ok(crate::db::models::sales::SaleDetail {
        sale,
        lines,
        payments,
        cashier_name,
    })
}

#[tauri::command]
pub async fn get_sale_detail(
    id: String,
    state: State<'_, AppState>,
) -> Result<crate::db::models::sales::SaleDetail, String> {
    get_sale_detail_pool(&state.db_pool, &id).await
}

#[tauri::command]
pub async fn create_sale_return(
    sale_id: String,
    lines: Vec<crate::db::models::sales::SaleReturnLineInput>,
    reason: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut tx = state.db_pool.begin().await.map_err(|e| e.to_string())?;

    let return_id = Uuid::new_v4().to_string();
    let sale = sqlx::query_as::<_, Sale>("SELECT * FROM sales WHERE id = ?")
        .bind(&sale_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query("INSERT INTO sale_returns (id, sale_id, branch_id, reason) VALUES (?, ?, ?, ?)")
        .bind(&return_id)
        .bind(&sale_id)
        .bind(&sale.branch_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    for line in &lines {
        let line_id = Uuid::new_v4().to_string();
        let refund_amount = line.qty * line.price;
        sqlx::query("INSERT INTO sale_return_lines (id, return_id, sale_line_id, item_id, qty, refund_amount) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&line_id).bind(&return_id).bind(&line.sale_line_id).bind(&line.item_id).bind(line.qty).bind(refund_amount)
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;

        // Reverse stock ledger (IN)
        let ledger_id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO stock_ledger (id, item_id, unit_id, branch_id, qty_change, direction, source_type, source_id, notes) VALUES (?, ?, ?, ?, ?, 'in', 'sale_return', ?, ?)")
            .bind(ledger_id).bind(&line.item_id).bind(&line.unit_id).bind(&sale.branch_id).bind(line.qty).bind(&return_id).bind("Customer return")
            .execute(&mut *tx).await.map_err(|e| e.to_string())?;
    }

    // Return amount (Assume refund from Cash for now, or reduce AR)
    let total_refund: f64 = lines.iter().map(|l| l.qty * l.price).sum();
    if total_refund > 0.0 {
        let mut journal_lines = Vec::new();
        journal_lines.push(("acc_sales", total_refund, 0.0, Some("Sales Return"))); // Debit Sales
        journal_lines.push(("acc_kas", 0.0, total_refund, Some("Refund to Customer"))); // Credit Cash

        let total_cogs: f64 = lines.iter().map(|l| l.qty * l.hpp_value).sum();
        if total_cogs > 0.0 {
            journal_lines.push(("acc_inv", total_cogs, 0.0, Some("Inventory Return"))); // Debit Inventory
            journal_lines.push(("acc_cogs", 0.0, total_cogs, Some("COGS Reversal")));
            // Credit COGS
        }

        crate::commands::accounting::post_journal(
            &mut tx,
            "return",
            &return_id,
            Some(&sale.branch_id),
            &format!("Sale Return for {}", sale.transaction_no),
            journal_lines,
        )
        .await?;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    crate::commands::lan::notify_mutation("sales");
    Ok(())
}

#[tauri::command]
pub async fn open_cash_drawer() -> Result<String, String> {
    // Phase 10: Placeholder for ESC/POS printer drawer kick
    println!("🔔 Cash drawer triggered via shortcut (F2)!");
    Ok("Drawer triggered".to_string())
}

#[tauri::command]
pub async fn delete_sale(
    id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut tx = state.db_pool.begin().await.map_err(|e| e.to_string())?;

    // 1. Delete journal entries of any returns for this sale
    sqlx::query(
        "DELETE FROM journal_entries WHERE source_type = 'return' AND source_id IN (SELECT id FROM sale_returns WHERE sale_id = ?)"
    )
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // 2. Delete stock ledger entries of any returns for this sale
    sqlx::query(
        "DELETE FROM stock_ledger WHERE source_type = 'sale_return' AND source_id IN (SELECT id FROM sale_returns WHERE sale_id = ?)"
    )
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // 2b. Delete sale_return_lines of any returns for this sale
    sqlx::query(
        "DELETE FROM sale_return_lines WHERE return_id IN (SELECT id FROM sale_returns WHERE sale_id = ?)"
    )
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // 2c. Delete sale_returns for this sale
    sqlx::query("DELETE FROM sale_returns WHERE sale_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // 3. Delete journal entries for the sale itself
    sqlx::query("DELETE FROM journal_entries WHERE source_type = 'sale' AND source_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // 4. Delete stock ledger entries for the sale itself
    sqlx::query("DELETE FROM stock_ledger WHERE source_type = 'sale' AND source_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    // 5. Delete the sale itself (Cascades to sale_lines, sale_payments, sale_returns, sale_promo_applications)
    sqlx::query("DELETE FROM sales WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    crate::commands::lan::notify_mutation("sales");
    Ok(())
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CorrectSaleHppLine {
    pub sale_line_id: Option<String>,
    pub item_id: Option<String>,
    pub hpp_value: f64,
}

pub(crate) async fn correct_sale_hpp_pool(
    pool: &sqlx::SqlitePool,
    sale_id: Option<&str>,
    transaction_no: Option<&str>,
    lines: Vec<CorrectSaleHppLine>,
) -> Result<serde_json::Value, String> {
    if lines.is_empty() {
        return Err("Minimal 1 baris koreksi HPP harus diisi.".to_string());
    }
    for line in &lines {
        if !line.hpp_value.is_finite() || line.hpp_value < 0.0 {
            return Err(format!("Nilai HPP tidak valid: {}", line.hpp_value));
        }
        let has_line = line.sale_line_id.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_item = line.item_id.as_deref().is_some_and(|s| !s.trim().is_empty());
        if !has_line && !has_item {
            return Err("Setiap baris koreksi harus menyertakan sale_line_id atau item_id.".to_string());
        }
    }

    let resolved_id = resolve_sale_id(pool, sale_id, transaction_no).await?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let tx_no: String = sqlx::query_scalar("SELECT transaction_no FROM sales WHERE id = ?")
        .bind(&resolved_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    let existing: Vec<(String, String, String, f64, f64)> = sqlx::query_as(
        "SELECT id, item_id, unit_id, qty, hpp_value FROM sale_lines WHERE sale_id = ?",
    )
    .bind(&resolved_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let old_total_cogs: f64 = existing.iter().map(|(_, _, _, qty, hpp)| qty * hpp).sum();
    let mut changes: Vec<serde_json::Value> = Vec::new();

    for req in &lines {
        let targets: Vec<&(String, String, String, f64, f64)> = if let Some(lid) = req.sale_line_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            existing.iter().filter(|(id, _, _, _, _)| id == lid).collect()
        } else if let Some(iid) = req.item_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            existing.iter().filter(|(_, item_id, _, _, _)| item_id == iid).collect()
        } else {
            Vec::new()
        };

        if targets.is_empty() {
            return Err(format!(
                "Baris item tidak ditemukan pada transaksi {} ({:?} / {:?}).",
                tx_no, req.sale_line_id, req.item_id
            ));
        }

        for (line_id, item_id, unit_id, qty, old_hpp) in targets {
            sqlx::query("UPDATE sale_lines SET hpp_value = ? WHERE id = ?")
                .bind(req.hpp_value)
                .bind(line_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;

            // Keep matching outbound stock_ledger row in sync so ledger HPP reports match too.
            let _ = sqlx::query(
                "UPDATE stock_ledger SET hpp_value = ?
                 WHERE source_type = 'sale' AND source_id = ? AND item_id = ? AND unit_id = ?",
            )
            .bind(req.hpp_value)
            .bind(&resolved_id)
            .bind(item_id)
            .bind(unit_id)
            .execute(&mut *tx)
            .await;

            changes.push(serde_json::json!({
                "sale_line_id": line_id,
                "item_id": item_id,
                "qty": qty,
                "old_hpp": old_hpp,
                "new_hpp": req.hpp_value,
                "old_line_cogs": qty * old_hpp,
                "new_line_cogs": qty * req.hpp_value
            }));
        }
    }

    let new_total_cogs: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(qty * hpp_value), 0.0) FROM sale_lines WHERE sale_id = ?",
    )
    .bind(&resolved_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    // Sync COGS & Inventory journal lines on the sale's journal entry so P&L and Balance Sheet stay balanced.
    let journal_entry_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM journal_entries WHERE source_type = 'sale' AND source_id = ? LIMIT 1",
    )
    .bind(&resolved_id)
    .fetch_optional(&mut *tx)
    .await
    .unwrap_or(None);

    let mut journal_updated = false;
    if let Some(entry_id) = journal_entry_id {
        sqlx::query(
            "DELETE FROM journal_lines WHERE journal_entry_id = ? AND account_id IN ('acc_cogs', 'acc_inv')",
        )
        .bind(&entry_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        if new_total_cogs > 0.0 {
            let _ = sqlx::query(
                "INSERT OR IGNORE INTO accounts (id, code, name, type, parent_id, normal_balance, is_system, is_active) VALUES
                 ('acc_inv',  '1-1200', 'Persediaan', 'asset',   NULL, 'debit', 1, 1),
                 ('acc_cogs', '5-5000', 'HPP',        'expense', NULL, 'debit', 1, 1)",
            )
            .execute(&mut *tx)
            .await;

            sqlx::query(
                "INSERT INTO journal_lines (id, journal_entry_id, account_id, debit, credit, notes) VALUES (?, ?, 'acc_cogs', ?, 0.0, 'Cost of Goods Sold')",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&entry_id)
            .bind(new_total_cogs)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

            sqlx::query(
                "INSERT INTO journal_lines (id, journal_entry_id, account_id, debit, credit, notes) VALUES (?, ?, 'acc_inv', 0.0, ?, 'Inventory Out')",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&entry_id)
            .bind(new_total_cogs)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
        journal_updated = true;
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    crate::commands::lan::notify_mutation("sales");

    Ok(serde_json::json!({
        "sale_id": resolved_id,
        "transaction_no": tx_no,
        "old_total_cogs": old_total_cogs,
        "new_total_cogs": new_total_cogs,
        "cogs_delta": new_total_cogs - old_total_cogs,
        "journal_updated": journal_updated,
        "changes": changes
    }))
}

#[tauri::command]
pub async fn correct_sale_hpp(
    sale_id: Option<String>,
    transaction_no: Option<String>,
    lines: Vec<CorrectSaleHppLine>,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    correct_sale_hpp_pool(&state.db_pool, sale_id.as_deref(), transaction_no.as_deref(), lines).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn sales_pool() -> sqlx::SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE users (id TEXT PRIMARY KEY, name TEXT)",
            "CREATE TABLE items (id TEXT PRIMARY KEY, name TEXT)",
            "CREATE TABLE item_units (id TEXT PRIMARY KEY, unit_name TEXT)",
            "CREATE TABLE sales (id TEXT PRIMARY KEY, transaction_no TEXT, branch_id TEXT, customer_id TEXT, user_id TEXT, total_amount REAL, discount_amount REAL, tax_amount REAL, grand_total REAL, status TEXT, price_type TEXT, notes TEXT, created_at TEXT)",
            "CREATE TABLE sale_lines (id TEXT PRIMARY KEY, sale_id TEXT, item_id TEXT, unit_id TEXT, qty REAL, price_type TEXT, price REAL, discount_amount REAL, subtotal REAL, hpp_value REAL, notes TEXT)",
            "CREATE TABLE sale_payments (id TEXT PRIMARY KEY, sale_id TEXT, amount REAL, method TEXT, reference TEXT, created_at TEXT)",
            "CREATE TABLE stock_ledger (id TEXT PRIMARY KEY, item_id TEXT, unit_id TEXT, branch_id TEXT, qty_change REAL, direction TEXT, source_type TEXT, source_id TEXT, hpp_value REAL)",
            "CREATE TABLE accounts (id TEXT PRIMARY KEY, code TEXT, name TEXT, type TEXT, parent_id TEXT, normal_balance TEXT, is_system INTEGER, is_active INTEGER)",
            "CREATE TABLE journal_entries (id TEXT PRIMARY KEY, entry_no TEXT, date TEXT, description TEXT, source_type TEXT, source_id TEXT, branch_id TEXT)",
            "CREATE TABLE journal_lines (id TEXT PRIMARY KEY, journal_entry_id TEXT, account_id TEXT, debit REAL, credit REAL, notes TEXT)",
            "INSERT INTO users VALUES ('u1', 'Kasir 1')",
            "INSERT INTO items VALUES ('item_preg', 'PREGABALIN 150 MG')",
            "INSERT INTO item_units VALUES ('u_pcs', 'PCS')",
            "INSERT INTO sales VALUES ('sale_1', '0712/KSR/2612', 'branch_001', NULL, 'u1', 94000, 0, 0, 94000, 'completed', 'retail', NULL, '2026-12-14 10:00:00')",
            "INSERT INTO sale_lines VALUES ('sl_1', 'sale_1', 'item_preg', 'u_pcs', 14, 'retail', 6714.28, 0, 94000, 62000, NULL)",
            "INSERT INTO sale_payments VALUES ('sp_1', 'sale_1', 94000, 'cash', NULL, '2026-12-14 10:00:00')",
            "INSERT INTO stock_ledger VALUES ('st_1', 'item_preg', 'u_pcs', 'branch_001', 14, 'out', 'sale', 'sale_1', 62000)",
            "INSERT INTO journal_entries VALUES ('je_1', '0001/JV/2612', '2026-12-14 10:00:00', 'Sale 0712/KSR/2612', 'sale', 'sale_1', 'branch_001')",
            "INSERT INTO journal_lines VALUES ('jl_sales', 'je_1', 'acc_sales', 0, 94000, 'Sales Revenue')",
            "INSERT INTO journal_lines VALUES ('jl_kas', 'je_1', 'acc_kas', 94000, 0, 'Payment Received')",
            "INSERT INTO journal_lines VALUES ('jl_cogs', 'je_1', 'acc_cogs', 868000, 0, 'Cost of Goods Sold')",
            "INSERT INTO journal_lines VALUES ('jl_inv', 'je_1', 'acc_inv', 0, 868000, 'Inventory Out')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        pool
    }

    #[tokio::test]
    async fn correct_sale_hpp_updates_lines_ledger_and_balances_journal() {
        let pool = sales_pool().await;

        let detail = get_sale_detail_pool(&pool, "sale_1").await.unwrap();
        assert_eq!(detail.sale.total_cogs, Some(868000.0));

        // Fix Pregabalin HPP by transaction_no + item_id (from 62000 -> 4428.57)
        let res = correct_sale_hpp_pool(
            &pool,
            None,
            Some("0712/KSR/2612"),
            vec![CorrectSaleHppLine {
                sale_line_id: None,
                item_id: Some("item_preg".into()),
                hpp_value: 4428.57,
            }],
        )
        .await
        .unwrap();

        assert_eq!(res["old_total_cogs"].as_f64().unwrap(), 868000.0);
        let new_cogs = res["new_total_cogs"].as_f64().unwrap();
        assert!((new_cogs - 61999.98).abs() < 0.01);
        assert_eq!(res["journal_updated"], true);

        let ledger_hpp: f64 = sqlx::query_scalar("SELECT hpp_value FROM stock_ledger WHERE id = 'st_1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!((ledger_hpp - 4428.57).abs() < 1e-6);

        let (sum_debit, sum_credit): (f64, f64) = sqlx::query_as(
            "SELECT SUM(debit), SUM(credit) FROM journal_lines WHERE journal_entry_id = 'je_1'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!((sum_debit - sum_credit).abs() < 0.01, "journal must stay balanced");
        assert!((sum_debit - (94000.0 + new_cogs)).abs() < 0.01);

        // Zeroing HPP removes COGS/Inventory lines cleanly without breaking balance.
        correct_sale_hpp_pool(
            &pool,
            Some("sale_1"),
            None,
            vec![CorrectSaleHppLine {
                sale_line_id: Some("sl_1".into()),
                item_id: None,
                hpp_value: 0.0,
            }],
        )
        .await
        .unwrap();
        let cogs_rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM journal_lines WHERE journal_entry_id = 'je_1' AND account_id IN ('acc_cogs', 'acc_inv')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cogs_rows, 0);

        // Negative HPP is rejected.
        let bad = correct_sale_hpp_pool(
            &pool,
            Some("sale_1"),
            None,
            vec![CorrectSaleHppLine {
                sale_line_id: Some("sl_1".into()),
                item_id: None,
                hpp_value: -100.0,
            }],
        )
        .await;
        assert!(bad.is_err());
    }

    #[tokio::test]
    async fn sales_history_filters_by_since_and_batches_lines_and_payments() {
        let pool = sales_pool().await;
        sqlx::query("CREATE TABLE branches (id TEXT PRIMARY KEY)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO branches VALUES ('branch_001')")
            .execute(&pool)
            .await
            .unwrap();
        // Add a newer sale on Dec 24; sale_1 is on Dec 14 and should be excluded by a 1-day cutoff.
        sqlx::query(
            "INSERT INTO sales VALUES ('sale_2', '0900/KSR/2612', 'branch_001', NULL, 'u1', 30000, 0, 0, 30000, 'completed', 'retail', NULL, '2026-12-24 09:30:00')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sale_lines VALUES ('sl_2', 'sale_2', 'item_preg', 'u_pcs', 2, 'retail', 15000, 0, 30000, 10000, NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sale_payments VALUES ('sp_2', 'sale_2', 30000, 'qris', NULL, '2026-12-24 09:30:00')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let recent = get_sales_history_pool(&pool, "branch_001".into(), Some("2026-12-23 11:00:00".into()), None)
            .await
            .unwrap();
        assert_eq!(recent.len(), 1, "only transactions within the 1-day window are returned");
        assert_eq!(recent[0].sale.id, "sale_2");
        assert_eq!(recent[0].sale.total_cogs, Some(20000.0));
        assert_eq!(recent[0].lines.len(), 1);
        assert_eq!(recent[0].lines[0].item_name.as_deref(), Some("PREGABALIN 150 MG"));
        assert_eq!(recent[0].payments.len(), 1);
        assert_eq!(recent[0].cashier_name.as_deref(), Some("Kasir 1"));

        let limited = get_sales_pool(&pool, "branch_001".into(), None, None, Some(1))
            .await
            .unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, "sale_2");
    }
}

