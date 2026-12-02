//! Cost of goods (HPP) rules shared by sales and purchasing.
//!
//! The recurring failure these guard against: a cost of 0. The ledger only carries a cost once a
//! costed purchase has been received, but an item usually already has a cost price (typed on the
//! item, imported from Excel, or entered with its opening stock). Ignoring that price made every
//! such sale report an HPP of 0, hid the COGS journal and showed a 100% margin.

/// The first positive cost among: the latest costed ledger entry, the cost the caller supplied,
/// and the item's own cost price. Returns 0 only when none of them is known.
pub fn pick_cost(ledger: Option<f64>, supplied: f64, item_cost_price: f64) -> f64 {
    [ledger.unwrap_or(0.0), supplied, item_cost_price]
        .into_iter()
        .find(|c| *c > 0.0)
        .unwrap_or(0.0)
}

/// Weighted (moving) average cost after receiving `qty_in` at `price_in`.
///
/// `on_hand` is clamped at zero: stock that was oversold (negative) must not drag the average
/// below the price actually paid.
pub fn moving_average(on_hand: f64, current_cost: f64, qty_in: f64, price_in: f64) -> f64 {
    let on_hand = on_hand.max(0.0);
    let total = on_hand + qty_in;
    if total <= 0.0 {
        return price_in;
    }
    (on_hand * current_cost + qty_in * price_in) / total
}

/// A cost quoted per purchase unit (say per box of 10) expressed per base unit (per piece).
/// `conversion` is how many base units one purchase unit holds; anything non-positive means 1.
pub fn cost_per_base_unit(cost_per_unit: f64, conversion: f64) -> f64 {
    let conversion = if conversion > 0.0 { conversion } else { 1.0 };
    cost_per_unit / conversion
}

/// After a purchase, store what it cost on the item itself.
///
/// The item list, item detail and POS read `items.cost_price`, but purchasing only ever wrote the
/// cost into the stock ledger, so a completed purchase still showed HPP 0 on screen. A cost of 0
/// (or less) is ignored: a missing price must never wipe out a cost that was known.
pub async fn record_purchase_cost(
    conn: &mut sqlx::SqliteConnection,
    item_id: &str,
    unit_id: &str,
    cost_per_unit: f64,
) {
    if !(cost_per_unit > 0.0) {
        return;
    }
    let conversion = sqlx::query_scalar::<_, Option<f64>>("SELECT conversion FROM item_units WHERE id = ?")
        .bind(unit_id)
        .fetch_optional(&mut *conn)
        .await
        .ok()
        .flatten()
        .flatten()
        .unwrap_or(1.0);

    let _ = sqlx::query("UPDATE items SET cost_price = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(cost_per_base_unit(cost_per_unit, conversion))
        .bind(item_id)
        .execute(&mut *conn)
        .await;
}

/// The item's own cost price, or 0 when it has none or does not exist.
pub async fn item_cost_price(conn: &mut sqlx::SqliteConnection, item_id: &str) -> f64 {
    sqlx::query_scalar::<_, Option<f64>>("SELECT cost_price FROM items WHERE id = ?")
        .bind(item_id)
        .fetch_optional(conn)
        .await
        .ok()
        .flatten()
        .flatten()
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;
    use sqlx::SqlitePool;

    #[test]
    fn ledger_cost_wins_when_present() {
        assert_eq!(pick_cost(Some(4200.0), 3000.0, 5000.0), 4200.0);
    }

    #[test]
    fn falls_back_to_supplied_then_to_the_item_cost_price() {
        assert_eq!(pick_cost(None, 3000.0, 5000.0), 3000.0);
        // This is the "HPP shows 0" case: nothing in the ledger, nothing supplied.
        assert_eq!(pick_cost(None, 0.0, 5000.0), 5000.0);
        assert_eq!(pick_cost(Some(0.0), 0.0, 5000.0), 5000.0);
    }

    #[test]
    fn only_a_truly_unknown_cost_is_zero() {
        assert_eq!(pick_cost(None, 0.0, 0.0), 0.0);
        assert_eq!(pick_cost(Some(-1.0), -2.0, -3.0), 0.0);
    }

    #[test]
    fn moving_average_weights_by_quantity() {
        // 10 on hand at 1000, receive 10 at 2000 -> 1500
        assert_eq!(moving_average(10.0, 1000.0, 10.0, 2000.0), 1500.0);
        // 30 at 1000 + 10 at 2000 -> 1250
        assert_eq!(moving_average(30.0, 1000.0, 10.0, 2000.0), 1250.0);
    }

    #[test]
    fn first_receipt_sets_the_cost_to_the_price_paid() {
        assert_eq!(moving_average(0.0, 0.0, 12.0, 1700.0), 1700.0);
    }

    #[test]
    fn oversold_stock_does_not_pull_the_average_down() {
        // -5 on hand (sold before it was received) must not count as negative weight.
        assert_eq!(moving_average(-5.0, 1000.0, 10.0, 2000.0), 2000.0);
    }

    #[test]
    fn opening_stock_without_a_cost_no_longer_dilutes_the_average() {
        // Old behaviour: 100 pcs on hand with no ledger cost (treated as 0) + 100 bought at 1000
        // gave an average of 500. With the item's cost price (800) as the basis it is 900.
        let basis = pick_cost(None, 0.0, 800.0);
        assert_eq!(moving_average(100.0, basis, 100.0, 1000.0), 900.0);
    }

    async fn pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory db");
        sqlx::query("CREATE TABLE items (id TEXT PRIMARY KEY, cost_price REAL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE stock_ledger (item_id TEXT, hpp_value REAL, created_at TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[test]
    fn box_cost_is_converted_to_a_cost_per_piece() {
        assert_eq!(cost_per_base_unit(12000.0, 10.0), 1200.0);
        assert_eq!(cost_per_base_unit(500.0, 1.0), 500.0);
        // A missing or broken conversion must not divide by zero or flip the sign.
        assert_eq!(cost_per_base_unit(500.0, 0.0), 500.0);
        assert_eq!(cost_per_base_unit(500.0, -3.0), 500.0);
    }

    #[tokio::test]
    async fn a_purchase_updates_the_item_cost_price_the_screens_show() {
        let pool = pool().await;
        sqlx::query("ALTER TABLE items ADD COLUMN updated_at TEXT").execute(&pool).await.unwrap();
        sqlx::query("CREATE TABLE item_units (id TEXT PRIMARY KEY, conversion REAL)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO items (id, cost_price) VALUES ('a', 0), ('b', 800), ('c', 0)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO item_units (id, conversion) VALUES ('pcs', 1), ('box', 10)")
            .execute(&pool)
            .await
            .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        // The reported bug: item at HPP 0, purchase completes, HPP must no longer be 0.
        record_purchase_cost(&mut conn, "a", "pcs", 1500.0).await;
        assert_eq!(item_cost_price(&mut conn, "a").await, 1500.0);

        // Bought by the box: stored per piece.
        record_purchase_cost(&mut conn, "c", "box", 12000.0).await;
        assert_eq!(item_cost_price(&mut conn, "c").await, 1200.0);

        // A purchase received with no price must not wipe out a known cost.
        record_purchase_cost(&mut conn, "b", "pcs", 0.0).await;
        assert_eq!(item_cost_price(&mut conn, "b").await, 800.0);
    }

    #[tokio::test]
    async fn reads_an_items_cost_price() {
        let pool = pool().await;
        sqlx::query("INSERT INTO items (id, cost_price) VALUES ('a', 5000), ('b', NULL)")
            .execute(&pool)
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(item_cost_price(&mut conn, "a").await, 5000.0);
        assert_eq!(item_cost_price(&mut conn, "b").await, 0.0);
        assert_eq!(item_cost_price(&mut conn, "missing").await, 0.0);
    }

    /// Runs the REAL `avg_hpp` expression taken from items.rs (not a copy) so a regression in the
    /// query itself is caught: item cost price when the ledger has no cost, ledger cost otherwise.
    #[tokio::test]
    async fn item_list_hpp_uses_cost_price_until_a_costed_purchase_exists() {
        let src = include_str!("items.rs");
        let start = src.find("COALESCE((SELECT sl.hpp_value").expect("avg_hpp expression in items.rs");
        let len = src[start..].find(" as avg_hpp").expect("end of avg_hpp expression");
        let expr = &src[start..start + len];

        let pool = pool().await;
        sqlx::query("INSERT INTO items (id, cost_price) VALUES ('new_item', 5000), ('bought', 5000), ('free', 0)")
            .execute(&pool)
            .await
            .unwrap();
        // 'bought' has a zero-cost opening row and later a costed purchase.
        sqlx::query(
            "INSERT INTO stock_ledger (item_id, hpp_value, created_at) VALUES
             ('bought', 0, '2026-01-01 08:00:00'), ('bought', 4200, '2026-01-02 08:00:00')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let sql = format!("SELECT {expr} AS avg_hpp FROM items WHERE id = ?");
        let hpp = |id: &'static str| {
            let pool = pool.clone();
            let sql = sql.clone();
            async move { sqlx::query_scalar::<_, f64>(&sql).bind(id).fetch_one(&pool).await.unwrap() }
        };

        assert_eq!(hpp("new_item").await, 5000.0, "no ledger cost: falls back to the item's cost price");
        assert_eq!(hpp("bought").await, 4200.0, "a costed purchase takes over");
        assert_eq!(hpp("free").await, 0.0, "no cost anywhere is still 0");
    }
}
