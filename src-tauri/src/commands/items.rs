use crate::db::models::item::{Item, ItemDetail, ItemPrice, ItemUnit, PaginatedItems};
use crate::AppState;
use tauri::State;
use uuid::Uuid;

// ==========================================
// CORE ITEM CRUD
// ==========================================

#[tauri::command]
pub async fn get_items_filtered(
    search: Option<String>,
    category_id: Option<String>,
    brand_id: Option<String>,
    active_only: bool,
    page: i64,
    per_page: i64,
    sort_by: Option<String>,
    sort_order: Option<String>,
    state: State<'_, AppState>,
) -> Result<PaginatedItems, String> {
    get_items_page(
        &state.db_pool,
        search,
        category_id,
        brand_id,
        active_only,
        page,
        per_page,
        sort_by,
        sort_order,
        true,
    )
    .await
}

/// Pool-based item listing shared by the Tauri command and the MCP server.
/// `include_image = false` skips the (potentially large) `image_blob` column so
/// list views stay small.
pub async fn get_items_page(
    pool: &sqlx::SqlitePool,
    search: Option<String>,
    category_id: Option<String>,
    brand_id: Option<String>,
    active_only: bool,
    page: i64,
    per_page: i64,
    sort_by: Option<String>,
    sort_order: Option<String>,
    include_image: bool,
) -> Result<PaginatedItems, String> {
    let page = page.max(1);
    let unlimited = per_page <= 0;
    let offset = if unlimited { 0 } else { (page - 1) * per_page };

    // Base queries
    let mut query_str = String::from(
        r#"
        SELECT items.id, items.sku, items.barcode, items.name, items.generic_name,
               items.category_id, items.brand_id, items.hpp_method, __IMAGE__,
               items.min_stock, items.has_expiry, items.requires_prescription, items.notes,
               items.is_active, items.created_at, items.updated_at, items.cost_price,
               items.rack_location, items.item_type, items.wholesale_price,
               (SELECT price FROM item_prices WHERE item_id = items.id AND customer_tier = 'regular' LIMIT 1) as price,
               (SELECT id FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_id,
               (SELECT unit_name FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_name,
               (SELECT name FROM categories WHERE id = items.category_id) as category_name,
               COALESCE((SELECT sl.hpp_value FROM stock_ledger sl WHERE sl.item_id = items.id AND sl.hpp_value IS NOT NULL AND sl.hpp_value > 0 ORDER BY sl.created_at DESC LIMIT 1), NULLIF(items.cost_price, 0.0), 0.0) as avg_hpp,
               COALESCE((SELECT SUM(CASE sl.direction WHEN 'in' THEN sl.qty_change WHEN 'out' THEN -sl.qty_change ELSE 0.0 END) FROM stock_ledger sl WHERE sl.item_id = items.id), 0.0) as current_stock
        FROM items WHERE 1=1
    "#,
    );
    query_str = query_str.replace(
        "__IMAGE__",
        if include_image { "items.image_blob" } else { "NULL AS image_blob" },
    );
    let mut count_str = String::from("SELECT COUNT(*) FROM items WHERE 1=1");

    if active_only {
        query_str.push_str(" AND is_active = 1");
        count_str.push_str(" AND is_active = 1");
    }

    if let Some(_) = category_id {
        query_str.push_str(" AND category_id = ?");
        count_str.push_str(" AND category_id = ?");
    }

    if let Some(_) = brand_id {
        query_str.push_str(" AND brand_id = ?");
        count_str.push_str(" AND brand_id = ?");
    }

    if let Some(ref s) = search {
        if !s.trim().is_empty() {
            let search_clause =
                " AND (name LIKE ? OR sku LIKE ? OR barcode LIKE ? OR generic_name LIKE ?)";
            query_str.push_str(search_clause);
            count_str.push_str(search_clause);
        }
    }

    let order_dir = match sort_order.as_deref().map(|s| s.to_lowercase()).as_deref() {
        Some("desc") => "DESC",
        _ => "ASC",
    };

    let order_clause = match sort_by.as_deref().map(|s| s.to_lowercase()).as_deref() {
        Some("category") | Some("category_name") => format!(
            "ORDER BY (SELECT name FROM categories WHERE id = items.category_id) {}, name ASC",
            order_dir
        ),
        Some("sku") => format!("ORDER BY sku {}, name ASC", order_dir),
        Some("price") => format!("ORDER BY price {}, name ASC", order_dir),
        _ => format!("ORDER BY name {}", order_dir),
    };

    if unlimited {
        query_str.push_str(&format!(" {}", order_clause));
    } else {
        query_str.push_str(&format!(
            " {} LIMIT {} OFFSET {}",
            order_clause, per_page, offset
        ));
    }

    // Build the execution queries dynamically
    let mut query = sqlx::query_as::<_, Item>(&query_str);
    let mut count_query = sqlx::query_scalar::<_, i64>(&count_str);

    // Bind parameters in order (CRITICAL FIX: Passing ownership instead of borrowing)
    if let Some(ref cid) = category_id {
        query = query.bind(cid.clone());
        count_query = count_query.bind(cid.clone());
    }

    if let Some(ref bid) = brand_id {
        query = query.bind(bid.clone());
        count_query = count_query.bind(bid.clone());
    }

    if let Some(ref s) = search {
        if !s.trim().is_empty() {
            let search_val = format!("%{}%", s.trim());
            // Because we have 4 LIKE clauses, we must bind the value 4 times!
            query = query
                .bind(search_val.clone())
                .bind(search_val.clone())
                .bind(search_val.clone())
                .bind(search_val.clone());

            count_query = count_query
                .bind(search_val.clone())
                .bind(search_val.clone())
                .bind(search_val.clone())
                .bind(search_val.clone());
        }
    }

    let mut items = query
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;

    if !items.is_empty() {
        let item_ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        let mut tiers_map: std::collections::HashMap<String, Vec<crate::db::models::item::ItemPriceTier>> = std::collections::HashMap::new();
        // Chunk IN (...) binds so huge catalogues never exceed SQLite's bind-variable limit.
        for chunk in item_ids.chunks(500) {
            let placeholders = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let tiers_query_str = format!(
                "SELECT * FROM item_price_tiers WHERE item_id IN ({}) AND deleted_at IS NULL ORDER BY tier_level ASC",
                placeholders
            );
            let mut tiers_query = sqlx::query_as::<_, crate::db::models::item::ItemPriceTier>(&tiers_query_str);
            for id in chunk {
                tiers_query = tiers_query.bind(id);
            }
            // A failed read must not look like "this item has no tiers": the cashier would silently sell at the base price.
            let rows = tiers_query.fetch_all(pool).await.map_err(|e| format!("Gagal membaca harga bertingkat: {}", e))?;
            for tier in rows {
                tiers_map.entry(tier.item_id.clone()).or_default().push(tier);
            }
        }

        for item in items.iter_mut() {
            let tiers = tiers_map.remove(&item.id).unwrap_or_default();
            item.price_tiers = Some(tiers);
        }
    }

    let total = count_query.fetch_one(pool).await.unwrap_or(0);

    Ok(PaginatedItems {
        items,
        total,
        page: if unlimited { 1 } else { page },
        per_page: if unlimited { total } else { per_page },
    })
}
#[tauri::command]
pub async fn get_item(id: String, state: State<'_, AppState>) -> Result<ItemDetail, String> {
    let query_str = r#"
        SELECT items.*, 
               (SELECT price FROM item_prices WHERE item_id = items.id AND customer_tier = 'regular' LIMIT 1) as price,
               (SELECT id FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_id,
               (SELECT unit_name FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_name,
               (SELECT name FROM categories WHERE id = items.category_id) as category_name,
               COALESCE((SELECT sl.hpp_value FROM stock_ledger sl WHERE sl.item_id = items.id AND sl.hpp_value IS NOT NULL AND sl.hpp_value > 0 ORDER BY sl.created_at DESC LIMIT 1), NULLIF(items.cost_price, 0.0), 0.0) as avg_hpp,
               COALESCE((SELECT SUM(CASE sl.direction WHEN 'in' THEN sl.qty_change WHEN 'out' THEN -sl.qty_change ELSE 0.0 END) FROM stock_ledger sl WHERE sl.item_id = items.id), 0.0) as current_stock
        FROM items WHERE id = ?
    "#;
    let mut item = sqlx::query_as::<_, Item>(query_str)
        .bind(&id)
        .fetch_one(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;

    let units = sqlx::query_as::<_, ItemUnit>(
        "SELECT * FROM item_units WHERE item_id = ? ORDER BY conversion ASC",
    )
    .bind(&id)
    .fetch_all(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    let prices = sqlx::query_as::<_, ItemPrice>("SELECT * FROM item_prices WHERE item_id = ?")
        .bind(&id)
        .fetch_all(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;

    let price_tiers = sqlx::query_as::<_, crate::db::models::item::ItemPriceTier>(
        "SELECT * FROM item_price_tiers WHERE item_id = ? AND deleted_at IS NULL ORDER BY tier_level ASC",
    )
    .bind(&id)
    .fetch_all(&state.db_pool)
    .await
    .unwrap_or_default();
    // Keep `item.price_tiers` and the root `price_tiers` identical (never null).
    item.price_tiers = Some(price_tiers.clone());

    let active_batches = sqlx::query_as::<_, crate::db::models::item::ActiveBatch>(
        r#"
        SELECT batch_no, expiry_date, 
               SUM(CASE WHEN direction = 'in' THEN qty_change ELSE 0 END) - 
               SUM(CASE WHEN direction = 'out' THEN qty_change ELSE 0 END) as current_qty 
        FROM stock_ledger 
        WHERE item_id = ? 
        GROUP BY batch_no, expiry_date 
        HAVING current_qty > 0
        ORDER BY expiry_date ASC
        "#
    )
    .bind(&id)
    .fetch_all(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(ItemDetail {
        item,
        units,
        prices,
        price_tiers,
        active_batches,
    })
}

#[tauri::command]
pub async fn add_item(
    sku: String,
    barcode: Option<String>,
    name: String,
    generic_name: Option<String>,
    category_id: Option<String>,
    brand_id: Option<String>,
    hpp_method: String,
    min_stock: f64,
    has_expiry: i32,
    requires_prescription: i32,
    cost_price: Option<f64>,
    rack_location: Option<String>,
    item_type: Option<String>,
    notes: Option<String>,
    state: State<'_, AppState>,
) -> Result<Item, String> {
    let id = Uuid::new_v4().to_string();
    let cost_val = cost_price.unwrap_or(0.0);
    let rack_val = rack_location.unwrap_or_default();
    let type_val = item_type.unwrap_or_else(|| "INV".to_string());
    sqlx::query(
        r#"INSERT INTO items (id, sku, barcode, name, generic_name, category_id, brand_id, hpp_method, min_stock, has_expiry, requires_prescription, cost_price, rack_location, item_type, notes, is_active) 
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)"#
    )
    .bind(&id).bind(&sku).bind(&barcode).bind(&name).bind(&generic_name)
    .bind(&category_id).bind(&brand_id).bind(&hpp_method).bind(min_stock)
    .bind(has_expiry).bind(requires_prescription).bind(cost_val).bind(&rack_val).bind(&type_val).bind(&notes)
    .execute(&state.db_pool).await.map_err(|e| e.to_string())?;

    get_item_by_id(&id, &state).await
}

#[tauri::command]
pub async fn update_item(
    id: String,
    sku: String,
    barcode: Option<String>,
    name: String,
    generic_name: Option<String>,
    category_id: Option<String>,
    brand_id: Option<String>,
    hpp_method: String,
    min_stock: f64,
    has_expiry: i32,
    requires_prescription: i32,
    cost_price: Option<f64>,
    rack_location: Option<String>,
    item_type: Option<String>,
    notes: Option<String>,
    state: State<'_, AppState>,
) -> Result<Item, String> {
    let cost_val = cost_price.unwrap_or(0.0);
    let rack_val = rack_location.unwrap_or_default();
    let type_val = item_type.unwrap_or_else(|| "INV".to_string());
    sqlx::query(
        r#"UPDATE items SET sku=?, barcode=?, name=?, generic_name=?, category_id=?, brand_id=?, 
           hpp_method=?, min_stock=?, has_expiry=?, requires_prescription=?, cost_price=?, rack_location=?, item_type=?, notes=?, updated_at=datetime('now') WHERE id=?"#
    )
    .bind(&sku).bind(&barcode).bind(&name).bind(&generic_name).bind(&category_id)
    .bind(&brand_id).bind(&hpp_method).bind(min_stock).bind(has_expiry)
    .bind(requires_prescription).bind(cost_val).bind(&rack_val).bind(&type_val).bind(&notes).bind(&id)
    .execute(&state.db_pool).await.map_err(|e| e.to_string())?;

    get_item_by_id(&id, &state).await
}

#[tauri::command]
pub async fn set_item_cost_price(
    id: String,
    cost_price: f64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    sqlx::query("UPDATE items SET cost_price = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(cost_price)
        .bind(&id)
        .execute(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn delete_item(id: String, state: State<'_, AppState>) -> Result<(), String> {
    sqlx::query("UPDATE items SET is_active = 0, updated_at=datetime('now') WHERE id = ?")
        .bind(&id)
        .execute(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn toggle_item_active(id: String, state: State<'_, AppState>) -> Result<(), String> {
    sqlx::query("UPDATE items SET is_active = CASE WHEN is_active = 1 THEN 0 ELSE 1 END, updated_at=datetime('now') WHERE id = ?")
        .bind(&id).execute(&state.db_pool).await.map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn bulk_update_category(
    item_ids: Vec<String>,
    category_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut tx = state.db_pool.begin().await.map_err(|e| e.to_string())?;
    for id in item_ids {
        sqlx::query("UPDATE items SET category_id = ?, updated_at=datetime('now') WHERE id = ?")
            .bind(&category_id)
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}

// ==========================================
// ITEM UNITS
// ==========================================

pub(crate) async fn add_item_unit_pool(
    pool: &sqlx::SqlitePool,
    item_id: &str,
    unit_name: &str,
    conversion: f64,
    is_base: i32,
    barcode: Option<&str>,
) -> Result<ItemUnit, String> {
    let trimmed = unit_name.trim();
    if trimmed.is_empty() {
        return Err("Nama satuan tidak boleh kosong.".to_string());
    }
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    // Reuse an existing unit with the same name (case-insensitive) instead of creating "PCS" next to "Pcs".
    let existing_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM item_units WHERE item_id = ? AND deleted_at IS NULL AND LOWER(TRIM(unit_name)) = LOWER(?) LIMIT 1",
    )
    .bind(item_id)
    .bind(trimmed)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    let saved_id = if let Some(eid) = existing_id {
        if is_base == 1 {
            sqlx::query("UPDATE item_units SET is_base = 0 WHERE item_id = ? AND id != ? AND is_base = 1")
                .bind(item_id)
                .bind(&eid)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        }
        sqlx::query("UPDATE item_units SET unit_name = ?, conversion = ?, is_base = ?, barcode = COALESCE(?, barcode) WHERE id = ?")
            .bind(trimmed)
            .bind(conversion)
            .bind(is_base)
            .bind(barcode)
            .bind(&eid)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        eid
    } else {
        if is_base == 1 {
            sqlx::query("UPDATE item_units SET is_base = 0 WHERE item_id = ? AND is_base = 1")
                .bind(item_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        }
        let id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base, barcode) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&id)
            .bind(item_id)
            .bind(trimmed)
            .bind(conversion)
            .bind(is_base)
            .bind(barcode)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        id
    };

    tx.commit().await.map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ItemUnit>("SELECT * FROM item_units WHERE id = ?")
        .bind(&saved_id)
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) async fn update_item_unit_pool(
    pool: &sqlx::SqlitePool,
    id: &str,
    unit_name: &str,
    conversion: f64,
    is_base: i32,
    barcode: Option<&str>,
) -> Result<ItemUnit, String> {
    let trimmed = unit_name.trim();
    if trimmed.is_empty() {
        return Err("Nama satuan tidak boleh kosong.".to_string());
    }
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    let item_id: String = sqlx::query_scalar("SELECT item_id FROM item_units WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    let dup: Option<String> = sqlx::query_scalar(
        "SELECT unit_name FROM item_units WHERE item_id = ? AND id != ? AND deleted_at IS NULL AND LOWER(TRIM(unit_name)) = LOWER(?) LIMIT 1",
    )
    .bind(&item_id)
    .bind(id)
    .bind(trimmed)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if let Some(other) = dup {
        return Err(format!("Satuan '{}' sudah ada pada barang ini.", other));
    }

    if is_base == 1 {
        sqlx::query("UPDATE item_units SET is_base = 0 WHERE item_id = ? AND id != ? AND is_base = 1")
            .bind(&item_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }

    sqlx::query("UPDATE item_units SET unit_name=?, conversion=?, is_base=?, barcode=? WHERE id=?")
        .bind(trimmed)
        .bind(conversion)
        .bind(is_base)
        .bind(barcode)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ItemUnit>("SELECT * FROM item_units WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_item_unit(
    item_id: String,
    unit_name: String,
    conversion: f64,
    is_base: i32,
    barcode: Option<String>,
    state: State<'_, AppState>,
) -> Result<ItemUnit, String> {
    add_item_unit_pool(&state.db_pool, &item_id, &unit_name, conversion, is_base, barcode.as_deref()).await
}

#[tauri::command]
pub async fn update_item_unit(
    id: String,
    unit_name: String,
    conversion: f64,
    is_base: i32,
    barcode: Option<String>,
    state: State<'_, AppState>,
) -> Result<ItemUnit, String> {
    update_item_unit_pool(&state.db_pool, &id, &unit_name, conversion, is_base, barcode.as_deref()).await
}

#[tauri::command]
pub async fn delete_item_unit(id: String, state: State<'_, AppState>) -> Result<(), String> {
    sqlx::query("DELETE FROM item_units WHERE id = ?")
        .bind(&id)
        .execute(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ==========================================
// ITEM PRICES
// ==========================================

#[tauri::command]
pub async fn set_item_price(
    item_id: String,
    unit_id: String,
    customer_tier: String,
    price: f64,
    state: State<'_, AppState>,
) -> Result<ItemPrice, String> {
    let id = Uuid::new_v4().to_string();

    // UPSERT: Insert or Update if the unique constraint (item_id, unit_id, customer_tier) is hit
    sqlx::query(
        r#"
        INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) 
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT(item_id, unit_id, customer_tier) 
        DO UPDATE SET price = excluded.price
        "#,
    )
    .bind(&id)
    .bind(&item_id)
    .bind(&unit_id)
    .bind(&customer_tier)
    .bind(price)
    .execute(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;

    sqlx::query_as::<_, ItemPrice>(
        "SELECT * FROM item_prices WHERE item_id = ? AND unit_id = ? AND customer_tier = ?",
    )
    .bind(&item_id)
    .bind(&unit_id)
    .bind(&customer_tier)
    .fetch_one(&state.db_pool)
    .await
    .map_err(|e| e.to_string())
}

// Helper function
async fn get_item_by_id(id: &str, state: &State<'_, AppState>) -> Result<Item, String> {
    let query_str = r#"
        SELECT items.*, 
               (SELECT price FROM item_prices WHERE item_id = items.id AND customer_tier = 'regular' LIMIT 1) as price,
               (SELECT id FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_id,
               (SELECT unit_name FROM item_units WHERE item_id = items.id AND is_base = 1 LIMIT 1) as base_unit_name,
               (SELECT name FROM categories WHERE id = items.category_id) as category_name,
               COALESCE((SELECT sl.hpp_value FROM stock_ledger sl WHERE sl.item_id = items.id AND sl.hpp_value IS NOT NULL AND sl.hpp_value > 0 ORDER BY sl.created_at DESC LIMIT 1), NULLIF(items.cost_price, 0.0), 0.0) as avg_hpp,
               COALESCE((SELECT SUM(CASE sl.direction WHEN 'in' THEN sl.qty_change WHEN 'out' THEN -sl.qty_change ELSE 0.0 END) FROM stock_ledger sl WHERE sl.item_id = items.id), 0.0) as current_stock
        FROM items WHERE id = ?
    "#;
    sqlx::query_as::<_, Item>(query_str)
        .bind(id)
        .fetch_one(&state.db_pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_item_wholesale_price(
    id: String,
    wholesale_price: f64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    sqlx::query("UPDATE items SET wholesale_price = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(wholesale_price)
        .bind(&id)
        .execute(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn save_item_price_tiers(
    item_id: String,
    unit_id: Option<String>,
    tiers: Vec<serde_json::Value>,
    state: State<'_, AppState>,
) -> Result<Vec<crate::db::models::item::ItemPriceTier>, String> {
    let mut tx = state.db_pool.begin().await.map_err(|e| e.to_string())?;

    // Delete existing tiers for this item
    sqlx::query("DELETE FROM item_price_tiers WHERE item_id = ?")
        .bind(&item_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("Failed to clear price tiers: {}", e))?;

    for (idx, t) in tiers.iter().enumerate() {
        let max_qty = t.get("max_qty").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let price = t.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if max_qty > 0.0 && price > 0.0 {
            let id = Uuid::new_v4().to_string();
            let tier_level = (idx + 1) as i64;
            sqlx::query(
                "INSERT INTO item_price_tiers (id, item_id, unit_id, tier_level, max_qty, price) VALUES (?, ?, ?, ?, ?, ?)"
            )
            .bind(&id)
            .bind(&item_id)
            .bind(&unit_id)
            .bind(tier_level)
            .bind(max_qty)
            .bind(price)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("Failed to save price tier: {}", e))?;
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;

    sqlx::query_as::<_, crate::db::models::item::ItemPriceTier>(
        "SELECT * FROM item_price_tiers WHERE item_id = ? AND deleted_at IS NULL ORDER BY tier_level ASC",
    )
    .bind(&item_id)
    .fetch_all(&state.db_pool)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_item_price_tiers(
    item_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<crate::db::models::item::ItemPriceTier>, String> {
    sqlx::query_as::<_, crate::db::models::item::ItemPriceTier>(
        "SELECT * FROM item_price_tiers WHERE item_id = ? AND deleted_at IS NULL ORDER BY tier_level ASC",
    )
    .bind(&item_id)
    .fetch_all(&state.db_pool)
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn unit_pool() -> sqlx::SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE item_units (
                id TEXT PRIMARY KEY,
                item_id TEXT NOT NULL,
                unit_name TEXT NOT NULL,
                conversion REAL NOT NULL DEFAULT 1.0,
                is_base INTEGER NOT NULL DEFAULT 0,
                barcode TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                deleted_at TEXT
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool
    }

    #[tokio::test]
    async fn add_item_unit_prevents_case_insensitive_duplicates_and_double_base_units() {
        let pool = unit_pool().await;
        let u1 = add_item_unit_pool(&pool, "it1", "Pcs", 1.0, 1, None).await.unwrap();
        let u2 = add_item_unit_pool(&pool, "it1", "PCS", 1.0, 1, Some("123")).await.unwrap();
        assert_eq!(u1.id, u2.id, "PCS must reuse existing Pcs unit instead of duplicating");

        let box_u = add_item_unit_pool(&pool, "it1", "Box", 10.0, 1, None).await.unwrap();
        assert_ne!(box_u.id, u1.id);
        let bases: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item_units WHERE item_id = 'it1' AND is_base = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(bases, 1, "an item must never have more than one base unit");

        let rename_err = update_item_unit_pool(&pool, &box_u.id, "pcs", 10.0, 0, None).await;
        assert!(rename_err.is_err(), "renaming a unit to an existing unit name (case-insensitive) must fail");
    }
}

