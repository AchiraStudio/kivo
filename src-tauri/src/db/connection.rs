use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    SqlitePool,
};
use std::fs;
use std::path::PathBuf;
use tauri::Manager;

/// Where Kivo keeps its data. A debug build can be pointed at another folder with `KIVO_DATA_DIR`, so a test
/// run never touches the real database. Release builds ignore it.
pub fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, tauri::Error> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("KIVO_DATA_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    app.path().app_data_dir()
}

pub async fn establish_connection(app_handle: &tauri::AppHandle) -> Result<SqlitePool, String> {
    let app_dir: PathBuf = match data_dir(app_handle) {
        Ok(dir) => dir,
        Err(_) => {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                PathBuf::from(appdata).join("com.kivo.app")
            } else {
                PathBuf::from(".").join("data")
            }
        }
    };

    if !app_dir.exists() {
        fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;
    }

    let db_path = app_dir.join("kivo.db");

    println!("🗄️ DATABASE IS LOCATED AT: {}", db_path.display());

    match apply_incoming_database(&db_path) {
        Ok(Some(backup)) => println!("📥 Database from the main PC is now in use. Previous one saved to {}", backup.display()),
        Ok(None) => {}
        Err(e) => eprintln!("⚠️ Could not switch to the copied database: {}", e),
    }

    let connect_options = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(connect_options)
        .await
        .map_err(|e| format!("Failed to connect to SQLite at {}: {}", db_path.display(), e))?;

    if let Err(e) = backup_before_local_time_shift(&pool, &db_path).await {
        eprintln!("⚠️ Pre-update backup skipped: {}", e);
    }

    if let Err(e) = backup_before_new_version(&pool, &db_path, env!("CARGO_PKG_VERSION")).await {
        eprintln!("⚠️ Pre-update backup skipped: {}", e);
    }

    run_migrations(&pool).await?;

    Ok(pool)
}

/// A database copied from the main PC waits as `kivo.incoming.db` until the next start, when nothing
/// has the old file open. The old database is renamed to `kivo.backup-before-copy-<date>.db`.
pub(crate) fn apply_incoming_database(db_path: &std::path::Path) -> Result<Option<PathBuf>, String> {
    let incoming = db_path.with_file_name(crate::commands::online::INCOMING_DB);
    if !incoming.exists() {
        return Ok(None);
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup = db_path.with_file_name(format!("kivo.backup-before-copy-{}.db", stamp));
    let sibling = |path: &std::path::Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    if db_path.exists() {
        // After a restart the previous process may hold the file for a moment longer.
        let mut tries = 0;
        while let Err(e) = fs::rename(db_path, &backup) {
            tries += 1;
            if tries == 20 {
                return Err(e.to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        // Recent writes may still live in the -wal file; it has to travel with its database.
        let wal = sibling(db_path, "-wal");
        if wal.exists() {
            fs::rename(&wal, sibling(&backup, "-wal")).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_file(sibling(db_path, "-shm"));
    }
    fs::rename(&incoming, db_path).map_err(|e| e.to_string())?;
    Ok(Some(backup))
}

/// Before the one-time move of existing timestamps to local time, saves a copy of the database next
/// to it (`kivo.backup-before-localtime-<date>.db`). Does nothing for fresh databases, empty ones,
/// and any database that was already moved.
pub(crate) async fn backup_before_local_time_shift(pool: &SqlitePool, db_path: &std::path::Path) -> Result<(), String> {
    let has_version_table: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_schema_version'")
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
    if has_version_table.is_none() {
        return Ok(()); // brand-new database: nothing to protect
    }
    let already_moved: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM _schema_version WHERE version = ?")
            .bind(LOCAL_TIME_SHIFT_MARKER)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
    if already_moved.is_some() {
        return Ok(());
    }
    let has_sales: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sales'")
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;
    if has_sales.is_none() {
        return Ok(());
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sales").fetch_one(pool).await.map_err(|e| e.to_string())?;
    if rows == 0 {
        return Ok(());
    }

    let backup = db_path.with_file_name(format!(
        "kivo.backup-before-localtime-{}.db",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    let target = backup.to_string_lossy().replace('\'', "''");
    sqlx::query(&format!("VACUUM INTO '{}'", target))
        .execute(pool)
        .await
        .map_err(|e| format!("could not write {}: {}", backup.display(), e))?;
    println!("💾 Backup saved before moving timestamps to local time: {}", backup.display());
    Ok(())
}

const UPDATE_BACKUP_PREFIX: &str = "kivo.backup-before-v";
const UPDATE_BACKUPS_KEPT: usize = 3;

/// The first time a new app version opens the database, saves a copy next to it
/// (`kivo.backup-before-v1.9.0.db`) before anything changes, and keeps the newest three.
/// Does nothing while there are no products yet.
pub(crate) async fn backup_before_new_version(
    pool: &SqlitePool,
    db_path: &std::path::Path,
    version: &str,
) -> Result<(), String> {
    let backup = db_path.with_file_name(format!("{}{}.db", UPDATE_BACKUP_PREFIX, version));
    if backup.exists() {
        return Ok(());
    }
    let items: i64 = match sqlx::query_scalar("SELECT COUNT(*) FROM items").fetch_one(pool).await {
        Ok(n) => n,
        Err(_) => return Ok(()), // brand-new database
    };
    if items == 0 {
        return Ok(());
    }
    let target = backup.to_string_lossy().replace('\'', "''");
    sqlx::query(&format!("VACUUM INTO '{}'", target))
        .execute(pool)
        .await
        .map_err(|e| format!("could not write {}: {}", backup.display(), e))?;
    println!("💾 Backup saved before running version {}: {}", version, backup.display());

    let Some(dir) = db_path.parent() else { return Ok(()) };
    let mut backups: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(UPDATE_BACKUP_PREFIX))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    backups.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in backups.into_iter().skip(UPDATE_BACKUPS_KEPT) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// Starts the database, trying again a few times before giving up.
///
/// Right after a launch or an app update the database file can be briefly busy or locked (the
/// previous process still shutting down, the write-ahead log being recovered, storage waking up).
/// One such blip used to be fatal at startup: the app closed instantly with no message.
pub async fn establish_connection_with_retry(app_handle: &tauri::AppHandle) -> Result<SqlitePool, String> {
    retry_with_backoff(&[400, 1200, 2500], || establish_connection(app_handle)).await
}

pub(crate) async fn retry_with_backoff<T, F, Fut>(delays_ms: &[u64], mut op: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut last_error = match op().await {
        Ok(value) => return Ok(value),
        Err(e) => e,
    };
    for (attempt, delay) in delays_ms.iter().enumerate() {
        eprintln!(
            "⚠️ Database start failed (attempt {}), retrying in {} ms: {}",
            attempt + 1,
            delay,
            last_error
        );
        tokio::time::sleep(std::time::Duration::from_millis(*delay)).await;
        match op().await {
            Ok(value) => return Ok(value),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

pub(crate) async fn run_migrations(pool: &SqlitePool) -> Result<(), String> {
    // Acquire a single dedicated connection for all migration steps.
    // This ensures PRAGMA foreign_keys = OFF is consistently respected across all DDL statements
    // and prevents cross-connection schema cache / lock inconsistencies.
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;

    // Enable performance PRAGMAs
    sqlx::query("PRAGMA cache_size=-32000;")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("PRAGMA temp_store=MEMORY;")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    // Disable foreign keys during migrations to allow table alterations and trigger updates
    sqlx::query("PRAGMA foreign_keys=OFF;")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    // Schema version table: ensures each migration runs only once
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS _schema_version (
            version    INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        )",
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| e.to_string())?;

    // All migrations in order (sql content, version number)
    let migrations: &[(&str, i32)] = &[
        (include_str!("./migrations/001_init.sql"), 1),
        (include_str!("./migrations/002_master_data.sql"), 2),
        (include_str!("./migrations/003_inventory.sql"), 3),
        (include_str!("./migrations/004_purchasing.sql"), 4),
        (include_str!("./migrations/005_fix_source_type.sql"), 5),
        (include_str!("./migrations/006_sales_and_members.sql"), 6),
        (include_str!("./migrations/007_promos.sql"), 7),
        (include_str!("./migrations/008_alter_items.sql"), 8),
        (include_str!("./migrations/009_health.sql"), 9),
        (include_str!("./migrations/010_promo_advanced.sql"), 10),
        (include_str!("./migrations/011_accounting.sql"), 11),
        (include_str!("./migrations/012_fix_and_seed.sql"), 12),
        (include_str!("./migrations/013_auth_and_roles.sql"), 13),
        (include_str!("./migrations/014_sync_queue.sql"), 14),
        (include_str!("./migrations/015_sync_triggers.sql"), 15),
        (include_str!("./migrations/016_sync_triggers_fix.sql"), 16),
        (include_str!("./migrations/017_admin_v1.sql"), 17),
        (include_str!("./migrations/018_hpp_engine.sql"), 18),
        (include_str!("./migrations/019_stock_opname.sql"), 19),
        (include_str!("./migrations/021_tax_account.sql"), 21),
        (include_str!("./migrations/022_users_created_at.sql"), 22),
        (include_str!("./migrations/023_fix_stock_ledger_trigger.sql"), 23),
        (include_str!("./migrations/024_master_data_sync.sql"), 24),
        (include_str!("./migrations/025_fix_sales_sync_trigger.sql"), 25),
        (include_str!("./migrations/026_workspace.sql"), 26),
        (include_str!("./migrations/027_deduplicate_masters.sql"), 27),
        (include_str!("./migrations/028_fix_sales_sync_payload.sql"), 28),
        (include_str!("./migrations/029_staff_role_and_settings.sql"), 29),
        (include_str!("./migrations/030_sync_queue_retry_count.sql"), 30),
        (include_str!("./migrations/031_sync_queue_workspace_id.sql"), 31),
        (include_str!("./migrations/032_workspace_settings_seed.sql"), 32),
        (include_str!("./migrations/033_payments_sync_trigger.sql"), 33),
        (include_str!("./migrations/034_promo_bundles.sql"), 34),
        (include_str!("./migrations/035_fix_promo_check.sql"), 35),
        (include_str!("./migrations/036_fix_promos_category_fk.sql"), 36),
        (include_str!("./migrations/037_user_workspace_assign.sql"), 37),
        (include_str!("./migrations/038_member_expiry_and_tier_discount.sql"), 38),
        (include_str!("./migrations/039_soft_deletes.sql"), 39),
        (include_str!("./migrations/040_full_sync_triggers.sql"), 40),
        (include_str!("./migrations/041_fix_delete_sync.sql"), 41),
        (include_str!("./migrations/042_fix_missing_columns.sql"), 42),
        (include_str!("./migrations/043_force_fix_columns.sql"), 43),
        (include_str!("./migrations/044_default_workspace_seed.sql"), 44),
        (include_str!("./migrations/045_clean_sales_sync_queue.sql"), 45),
        (include_str!("./migrations/046_clean_sales_net_amount.sql"), 46),
        (include_str!("./migrations/047_fix_null_is_active.sql"), 47),
        (include_str!("./migrations/048_quantity_price_tiers.sql"), 48),
        (include_str!("./migrations/049_clean_sync_queue_errors.sql"), 49),
        (include_str!("./migrations/050_auto_sync_setting.sql"), 50),
        (include_str!("./migrations/051_role_permissions.sql"), 51),
        (include_str!("./migrations/052_performance_indexes.sql"), 52),
        (include_str!("./migrations/053_sync_items_and_tiers_triggers.sql"), 53),
        (include_str!("./migrations/054_lan_sync_config.sql"), 54),
        (include_str!("./migrations/055_sync_users_and_permissions.sql"), 55),
        (include_str!("./migrations/056_openai_settings.sql"), 56),
        (include_str!("./migrations/057_disable_auto_sync.sql"), 57),
        (include_str!("./migrations/058_staff_lan_permission.sql"), 58),
        (include_str!("./migrations/059_disable_auto_connect.sql"), 59),
        (include_str!("./migrations/060_disable_network_sync_defaults.sql"), 60),
        (include_str!("./migrations/061_member_health.sql"), 61),
        (include_str!("./migrations/062_mcp_query_indexes.sql"), 62),
        (include_str!("./migrations/063_item_price_tiers_updated_by.sql"), 63),
        (include_str!("./migrations/064_stock_opname_fix.sql"), 64),
    ];

    for (sql, version) in migrations {
        // Skip if already applied
        let already_applied: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM _schema_version WHERE version = ?")
                .bind(version)
                .fetch_optional(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;

        if already_applied.is_some() {
            continue;
        }

        // Execute statement-by-statement to prevent early aborts on idempotent errors
        let statements = split_sql_statements(sql);
        for stmt in statements {
            if let Err(e) = sqlx::query(&stmt).execute(&mut *conn).await {
                let msg = e.to_string().to_lowercase();
                if msg.contains("duplicate column")
                    || msg.contains("already exists")
                    || msg.contains("already another table")
                    || msg.contains("already another index")
                    || msg.contains("with this name")
                    || msg.contains("non-constant default")
                    || msg.contains("cannot add a not null column")
                    || msg.contains("no such column")
                    || msg.contains("no such table")
                    || msg.contains("no such index")
                {
                    println!("⚠️ Migration {} statement skipped (idempotent): {}", version, e);
                } else {
                    return Err(format!("❌ Migration {} failed on statement:\n{}\nError: {}", version, stmt, e));
                }
            }
        }

        // Record as applied
        sqlx::query("INSERT OR IGNORE INTO _schema_version (version) VALUES (?)")
            .bind(version)
            .execute(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;

        println!("✅ Migration {} applied.", version);
    }

    // Databases created before 019 still carry the old stock_opname_lines columns.
    repair_stock_opname_lines(&mut conn).await?;

    // Never fatal: the app still works with the duplicates, only the export shows them.
    if let Err(e) = merge_duplicate_units(&mut conn).await {
        eprintln!("⚠️ Could not merge duplicate units: {}", e);
    }

    // Always guarantee essential system accounts exist
    let _ = sqlx::query(
        "INSERT OR IGNORE INTO accounts (id, code, name, type, parent_id, normal_balance, is_system, is_active) VALUES
         ('acc_kas',   '1-1000', 'Kas',              'asset',     NULL, 'debit',  1, 1),
         ('acc_bank',  '1-1100', 'Bank',             'asset',     NULL, 'debit',  1, 1),
         ('acc_inv',   '1-1200', 'Persediaan',       'asset',     NULL, 'debit',  1, 1),
         ('acc_ar',    '1-1300', 'Piutang Usaha',    'asset',     NULL, 'debit',  1, 1),
         ('acc_ap',    '2-2000', 'Hutang Usaha',     'liability', NULL, 'credit', 1, 1),
         ('acc_equity','3-3000', 'Modal',            'equity',    NULL, 'credit', 1, 1),
         ('acc_re',    '3-3100', 'Laba Ditahan',     'equity',    NULL, 'credit', 1, 1),
         ('acc_sales', '4-4000', 'Penjualan',        'income',    NULL, 'credit', 1, 1),
         ('acc_cogs',  '5-5000', 'HPP',              'expense',   NULL, 'debit',  1, 1),
         ('acc_disc',  '5-5100', 'Diskon Penjualan', 'expense',   NULL, 'debit',  1, 1),
         ('acc_tax',   '2-2100', 'Hutang Pajak',     'liability', NULL, 'credit', 1, 1)"
    )
    .execute(&mut *conn)
    .await;

    // Never fatal: a failure here only means new rows keep the old UTC default.
    if let Err(e) = use_local_time_for_created_at(&mut conn).await {
        eprintln!("⚠️ Could not switch created_at defaults to local time: {}", e);
    }

    // Performance indexes on foreign keys used by POS history, sale detail, reports and journals.
    for sql in [
        "CREATE INDEX IF NOT EXISTS idx_sale_lines_sale_id ON sale_lines(sale_id)",
        "CREATE INDEX IF NOT EXISTS idx_sale_lines_item_id ON sale_lines(item_id)",
        "CREATE INDEX IF NOT EXISTS idx_sale_payments_sale_id ON sale_payments(sale_id)",
        "CREATE INDEX IF NOT EXISTS idx_sale_returns_sale_id ON sale_returns(sale_id)",
        "CREATE INDEX IF NOT EXISTS idx_journal_lines_entry_id ON journal_lines(journal_entry_id)",
        "CREATE INDEX IF NOT EXISTS idx_purchase_lines_purchase_id ON purchase_lines(purchase_id)",
        "CREATE INDEX IF NOT EXISTS idx_stock_ledger_source ON stock_ledger(source_type, source_id)",
    ] {
        let _ = sqlx::query(sql).execute(&mut *conn).await;
    }

    // Re-enable foreign keys after all migrations have completed
    sqlx::query("PRAGMA foreign_keys=ON;")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    println!("✅ All migrations up to date.");
    Ok(())
}

/// Merges units of one item that differ only in letter case ("Pcs" and "PCS", same conversion), which
/// Excel import used to create. The oldest unit stays, since history points at it; the newer unit's
/// prices win, since they came from the later import. Runs on every start, because another device can
/// sync a duplicate back in.
pub(crate) async fn merge_duplicate_units(conn: &mut sqlx::SqliteConnection) -> Result<(), String> {
    use sqlx::Connection;
    let err = |e: sqlx::Error| e.to_string();

    // (keeper, duplicate), oldest duplicate first so the newest price is applied last.
    let pairs: Vec<(String, String)> = sqlx::query_as(
        "SELECT keep_id, id FROM (
             SELECT id, created_at, FIRST_VALUE(id) OVER (
                 PARTITION BY item_id, lower(trim(unit_name)), conversion
                 ORDER BY is_base DESC, created_at, id) AS keep_id
             FROM item_units WHERE deleted_at IS NULL)
         WHERE id <> keep_id ORDER BY created_at, id",
    )
    .fetch_all(&mut *conn).await.map_err(err)?;
    if pairs.is_empty() {
        return Ok(());
    }

    // Every column that points at a unit, and whether its table records who changed a row.
    let references: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT m.name, p.name, EXISTS (SELECT 1 FROM pragma_table_info(m.name) WHERE name = 'updated_by')
         FROM sqlite_master m, pragma_table_info(m.name) p
         WHERE m.type = 'table' AND p.name IN ('unit_id', 'free_item_unit_id')",
    )
    .fetch_all(&mut *conn).await.map_err(err)?;

    let mut tx = conn.begin().await.map_err(err)?;
    for (keep, dupe) in &pairs {
        // One price per unit and tier: move the price onto the keeper's row where it has one.
        for sql in [
            "UPDATE item_prices SET updated_by = 'user', price = (SELECT d.price FROM item_prices d WHERE d.unit_id = ?2 AND d.customer_tier = item_prices.customer_tier)
             WHERE unit_id = ?1 AND customer_tier IN (SELECT customer_tier FROM item_prices WHERE unit_id = ?2)",
            "DELETE FROM item_prices WHERE unit_id = ?2 AND customer_tier IN (SELECT customer_tier FROM item_prices WHERE unit_id = ?1)",
        ] {
            sqlx::query(sql).bind(keep).bind(dupe).execute(&mut *tx).await.map_err(err)?;
        }
        for (table, column, has_updated_by) in &references {
            // 'user' so the sync triggers send the change, also for rows that came from the cloud.
            let mark = if *has_updated_by { ", updated_by = 'user'" } else { "" };
            sqlx::query(&format!("UPDATE \"{table}\" SET \"{column}\" = ?1{mark} WHERE \"{column}\" = ?2"))
                .bind(keep).bind(dupe).execute(&mut *tx).await.map_err(err)?;
        }
        sqlx::query("DELETE FROM item_units WHERE id = ?").bind(dupe).execute(&mut *tx).await.map_err(err)?;
    }
    tx.commit().await.map_err(err)?;
    println!("✅ Merged {} duplicate unit(s).", pairs.len());
    Ok(())
}

/// Rebuilds `stock_opname_lines` when it still has the schema from migration 003 (system_qty / counted_qty /
/// difference, foreign key to the unused `stock_opname` table). Migration 019 could not replace it because it
/// uses CREATE TABLE IF NOT EXISTS, so saving a stock opname failed with "no column named expected_qty".
/// Safe to run on every start: it does nothing once the table has `expected_qty`.
pub(crate) async fn repair_stock_opname_lines(conn: &mut sqlx::SqliteConnection) -> Result<(), String> {
    let has_expected: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM pragma_table_info('stock_opname_lines') WHERE name = 'expected_qty'")
            .fetch_optional(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;
    if has_expected.is_some() {
        return Ok(());
    }
    let has_old: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM pragma_table_info('stock_opname_lines') WHERE name = 'system_qty'")
            .fetch_optional(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;

    let mut statements: Vec<&str> = vec![
        "DROP TABLE IF EXISTS stock_opname_lines_new",
        "CREATE TABLE stock_opname_lines_new (
            id TEXT PRIMARY KEY,
            opname_id TEXT NOT NULL REFERENCES stock_opnames(id) ON DELETE CASCADE,
            item_id TEXT NOT NULL REFERENCES items(id),
            unit_id TEXT NOT NULL REFERENCES item_units(id),
            expected_qty REAL NOT NULL,
            actual_qty REAL NOT NULL,
            diff_qty REAL NOT NULL,
            hpp_value REAL NOT NULL DEFAULT 0,
            notes TEXT,
            deleted_at TEXT,
            updated_at TEXT,
            updated_by TEXT DEFAULT 'user'
        )",
    ];
    if has_old.is_some() {
        // Keep rows that belong to a session in the table the app actually uses.
        statements.push(
            "INSERT OR IGNORE INTO stock_opname_lines_new (id, opname_id, item_id, unit_id, expected_qty, actual_qty, diff_qty, notes)
             SELECT id, opname_id, item_id, unit_id, system_qty, counted_qty, difference, notes
             FROM stock_opname_lines WHERE opname_id IN (SELECT id FROM stock_opnames)",
        );
    }
    statements.extend([
        "DROP TABLE stock_opname_lines",
        "ALTER TABLE stock_opname_lines_new RENAME TO stock_opname_lines",
        "CREATE INDEX IF NOT EXISTS idx_stock_opname_lines_opname ON stock_opname_lines(opname_id)",
        "CREATE TRIGGER IF NOT EXISTS trg_stock_opname_lines_insert
         AFTER INSERT ON stock_opname_lines
         WHEN (NEW.updated_by != 'system_sync' OR NEW.updated_by IS NULL)
         BEGIN
             INSERT INTO sync_queue (id, table_name, record_id, operation, payload, branch_id)
             VALUES (lower(hex(randomblob(16))), 'stock_opname_lines', NEW.id, 'insert', json_object('id', NEW.id, 'opname_id', NEW.opname_id, 'item_id', NEW.item_id, 'unit_id', NEW.unit_id, 'expected_qty', NEW.expected_qty, 'actual_qty', NEW.actual_qty, 'diff_qty', NEW.diff_qty, 'hpp_value', NEW.hpp_value, 'notes', NEW.notes, 'deleted_at', NEW.deleted_at, 'updated_at', NEW.updated_at, 'updated_by', NEW.updated_by), 'global');
         END",
        "CREATE TRIGGER IF NOT EXISTS trg_stock_opname_lines_update
         AFTER UPDATE ON stock_opname_lines
         WHEN (NEW.updated_by != 'system_sync' OR NEW.updated_by IS NULL)
         BEGIN
             INSERT INTO sync_queue (id, table_name, record_id, operation, payload, branch_id)
             VALUES (lower(hex(randomblob(16))), 'stock_opname_lines', NEW.id, 'update', json_object('id', NEW.id, 'opname_id', NEW.opname_id, 'item_id', NEW.item_id, 'unit_id', NEW.unit_id, 'expected_qty', NEW.expected_qty, 'actual_qty', NEW.actual_qty, 'diff_qty', NEW.diff_qty, 'hpp_value', NEW.hpp_value, 'notes', NEW.notes, 'deleted_at', NEW.deleted_at, 'updated_at', NEW.updated_at, 'updated_by', NEW.updated_by), 'global');
         END",
        "CREATE TRIGGER IF NOT EXISTS trg_stock_opname_lines_delete
         AFTER DELETE ON stock_opname_lines
         BEGIN
             INSERT INTO sync_queue (id, table_name, record_id, operation, payload, branch_id)
             VALUES (lower(hex(randomblob(16))), 'stock_opname_lines', OLD.id, 'delete', json_object('id', OLD.id, 'deleted_at', datetime('now')), 'global');
         END",
    ]);

    sqlx::query("BEGIN").execute(&mut *conn).await.map_err(|e| e.to_string())?;
    for stmt in statements {
        if let Err(e) = sqlx::query(stmt).execute(&mut *conn).await {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            return Err(format!("Could not repair stock_opname_lines: {} (statement: {})", e, stmt));
        }
    }
    sqlx::query("COMMIT").execute(&mut *conn).await.map_err(|e| e.to_string())?;
    println!("✅ stock_opname_lines rebuilt with the stock opname columns.");
    Ok(())
}

/// Tables whose `created_at` must stay UTC: sync and session code compares them against UTC.
const UTC_CREATED_AT_TABLES: &[&str] = &["sync_queue", "local_sessions", "_schema_version"];

/// `_schema_version` row recording that rows written in UTC by older versions were moved to local
/// time (it is not a migration number).
const LOCAL_TIME_SHIFT_MARKER: i64 = 1001;

/// Version 1.8.2 was the first to write local time. A database that already ran it has local-time
/// rows after this moment (UTC), so only older rows get shifted.
const FIRST_LOCAL_TIME_RELEASE_UTC: &str = "2026-12-09 10:06:54";

/// Makes `created_at` the PC's local time (WIB on an Indonesian PC) instead of UTC, for new rows
/// and for rows older versions already wrote.
///
/// The UI reads stored timestamps as local time, reports group by local day, and data imported
/// from other apps is in local time, so UTC showed 7 hours off in WIB and sorted new sales below
/// imported ones.
///
/// New rows: SQLite cannot change a column default in place, so this edits the stored table
/// definition (the documented `writable_schema` route; the on-disk row format is untouched).
///
/// Old rows, once: only rows Kivo wrote itself are shifted, recognised by their UUID `id` and the
/// plain `YYYY-MM-DD HH:MM:SS` format. Imported rows keep their own ids and are already local.
/// The sync triggers fire on the update, so the queue entries it creates are removed again.
///
/// Everything runs in one transaction that is rolled back unless the database still passes a
/// check. `updated_at` stays UTC for sync, and the whole thing is a no-op once applied, so tables
/// added by future migrations are covered on the next start.
pub(crate) async fn use_local_time_for_created_at(conn: &mut sqlx::SqliteConnection) -> Result<(), String> {
    localize_timestamps(conn, FIRST_LOCAL_TIME_RELEASE_UTC).await
}

async fn localize_timestamps(conn: &mut sqlx::SqliteConnection, first_local_release_utc: &str) -> Result<(), String> {
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND sql LIKE '%created_at%'",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| e.to_string())?;

    // Group 1 is the column definition up to the default; the default itself is group 2.
    let kivo_default = regex::Regex::new(
        r"(?i)(\bcreated_at\s+\w+\s+(?:NOT\s+NULL\s+)?DEFAULT\s*)(\(\s*datetime\(\s*'now'\s*(?:,\s*'localtime'\s*)?\)\s*\)|CURRENT_TIMESTAMP)",
    )
    .map_err(|e| e.to_string())?;

    let mut changes: Vec<(String, String)> = Vec::new();
    let mut kivo_tables: Vec<String> = Vec::new();
    for (name, sql) in &tables {
        if UTC_CREATED_AT_TABLES.contains(&name.as_str()) {
            continue;
        }
        let Some(caps) = kivo_default.captures(sql) else { continue };
        kivo_tables.push(name.clone());
        if !caps[2].to_lowercase().contains("localtime") {
            let rewritten = kivo_default.replace_all(sql, "${1}(datetime('now','localtime'))");
            changes.push((name.clone(), rewritten.into_owned()));
        }
    }

    let shift_done: Option<i64> = sqlx::query_scalar("SELECT 1 FROM _schema_version WHERE version = ?")
        .bind(LOCAL_TIME_SHIFT_MARKER)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    if changes.is_empty() && shift_done.is_some() {
        return Ok(());
    }

    // Defaults still UTC: this database never ran a local-time version, so every Kivo row is UTC.
    // Defaults already local: it ran 1.8.2+, so rows after that release are already local.
    let cutoff: Option<&str> = if changes.is_empty() { Some(first_local_release_utc) } else { None };

    let schema_version: i64 = sqlx::query_scalar("PRAGMA schema_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await.map_err(|e| e.to_string())?;
    let outcome: Result<(usize, u64), String> = async {
        if !changes.is_empty() {
            sqlx::query("PRAGMA writable_schema = ON").execute(&mut *conn).await.map_err(|e| e.to_string())?;
            for (name, sql) in &changes {
                sqlx::query("UPDATE sqlite_master SET sql = ? WHERE type = 'table' AND name = ?")
                    .bind(sql)
                    .bind(name)
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            // Tells every connection to re-read the schema.
            sqlx::query(&format!("PRAGMA schema_version = {}", schema_version + 1))
                .execute(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query("PRAGMA writable_schema = OFF").execute(&mut *conn).await.map_err(|e| e.to_string())?;
        }

        let mut shifted: u64 = 0;
        if shift_done.is_none() {
            let has_queue: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sync_queue'")
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?;
            let queue_mark: i64 = if has_queue.is_some() {
                sqlx::query_scalar("SELECT COALESCE(MAX(rowid), 0) FROM sync_queue")
                    .fetch_one(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?
            } else {
                0
            };

            for table in &kivo_tables {
                let has_id: Option<i64> = sqlx::query_scalar("SELECT 1 FROM pragma_table_info(?) WHERE name = 'id'")
                    .bind(table)
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?;
                if has_id.is_none() {
                    continue;
                }
                let mut sql = format!(
                    "UPDATE \"{table}\" SET created_at = datetime(created_at, 'localtime') \
                     WHERE id GLOB '????????-????-????-????-????????????' \
                     AND created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9]'"
                );
                if cutoff.is_some() {
                    sql.push_str(" AND created_at < ?");
                }
                let mut query = sqlx::query(&sql);
                if let Some(c) = cutoff {
                    query = query.bind(c);
                }
                shifted += query.execute(&mut *conn).await.map_err(|e| e.to_string())?.rows_affected();
            }

            if has_queue.is_some() {
                // The update triggers queued every shifted row for upload; none of that is a real edit.
                sqlx::query("DELETE FROM sync_queue WHERE rowid > ?")
                    .bind(queue_mark)
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            sqlx::query("INSERT OR IGNORE INTO _schema_version (version) VALUES (?)")
                .bind(LOCAL_TIME_SHIFT_MARKER)
                .execute(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
        }

        let check: String = sqlx::query_scalar("PRAGMA quick_check")
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;
        if check != "ok" {
            return Err(format!("database check failed after the change: {}", check));
        }
        Ok((changes.len(), shifted))
    }
    .await;

    match outcome {
        Ok((tables_changed, rows_shifted)) => {
            sqlx::query("COMMIT").execute(&mut *conn).await.map_err(|e| e.to_string())?;
            println!(
                "🕒 created_at is local time: {} table defaults switched, {} existing rows shifted.",
                tables_changed, rows_shifted
            );
            Ok(())
        }
        Err(e) => {
            let _ = sqlx::query("PRAGMA writable_schema = OFF").execute(&mut *conn).await;
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(e)
        }
    }
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut in_begin_end = 0;

    for line in sql.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") || trimmed.is_empty() {
            continue;
        }

        let upper = trimmed.to_uppercase();
        if upper.starts_with("BEGIN") || upper.contains(" BEGIN ") {
            in_begin_end += 1;
        }

        current.push_str(line);
        current.push('\n');

        if upper.contains("END;") || upper.ends_with("END") {
            if in_begin_end > 0 {
                in_begin_end -= 1;
            }
        }

        if trimmed.ends_with(';') && in_begin_end == 0 {
            let stmt = current.trim().to_string();
            if !stmt.is_empty() {
                statements.push(stmt);
            }
            current.clear();
        }
    }
    let stmt = current.trim().to_string();
    if !stmt.is_empty() {
        statements.push(stmt);
    }
    statements
}
#[cfg(test)]
mod tests {
    use super::{localize_timestamps, retry_with_backoff, use_local_time_for_created_at};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn succeeds_immediately_without_retrying() {
        let calls = AtomicUsize::new(0);
        let result = retry_with_backoff(&[0, 0], || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok::<_, String>("ok")
        })
        .await;
        assert_eq!(result, Ok("ok"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_transient_failure_is_retried_until_it_works() {
        let calls = AtomicUsize::new(0);
        let result = retry_with_backoff(&[0, 0, 0], || async {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n < 3 { Err(format!("database is locked ({n})")) } else { Ok(n) }
        })
        .await;
        assert_eq!(result, Ok(3));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_permanent_failure_gives_up_and_reports_the_last_error() {
        let calls = AtomicUsize::new(0);
        let result: Result<(), String> = retry_with_backoff(&[0, 0], || async {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Err(format!("disk full ({n})"))
        })
        .await;
        assert_eq!(result, Err("disk full (3)".to_string()));
        assert_eq!(calls.load(Ordering::SeqCst), 3, "first try plus one per delay");
    }

    async fn table_sql(pool: &sqlx::SqlitePool, name: &str) -> String {
        sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE name = ?")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn created_at_defaults_to_local_time_but_sync_columns_stay_utc() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for ddl in [
            "CREATE TABLE sales (id TEXT PRIMARY KEY, created_at TEXT NOT NULL DEFAULT (datetime('now')), updated_at TEXT DEFAULT (datetime('now')))",
            "CREATE TABLE logs (id TEXT PRIMARY KEY, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)",
            "CREATE TABLE sync_queue (id TEXT PRIMARY KEY, created_at TEXT NOT NULL DEFAULT (datetime('now')))",
            "CREATE TABLE _schema_version (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT (datetime('now')))",
        ] {
            sqlx::query(ddl).execute(&pool).await.unwrap();
        }

        let mut conn = pool.acquire().await.unwrap();
        use_local_time_for_created_at(&mut conn).await.unwrap();
        drop(conn);

        let sales = table_sql(&pool, "sales").await;
        assert!(sales.contains("created_at TEXT NOT NULL DEFAULT (datetime('now','localtime'))"), "{sales}");
        assert!(sales.contains("updated_at TEXT DEFAULT (datetime('now'))"), "updated_at must stay UTC: {sales}");
        assert!(table_sql(&pool, "logs").await.contains("DEFAULT (datetime('now','localtime'))"));
        assert!(!table_sql(&pool, "sync_queue").await.contains("localtime"), "sync_queue must stay UTC");

        // The rewritten definition still works, and the new default really is local time.
        sqlx::query("INSERT INTO sales (id) VALUES ('a')").execute(&pool).await.unwrap();
        let (created, local_now): (String, String) =
            sqlx::query_as("SELECT created_at, datetime('now','localtime') FROM sales")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(&created[..13], &local_now[..13], "created_at should match the local hour");
    }

    #[tokio::test]
    async fn switching_to_local_time_is_applied_once() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("CREATE TABLE sales (id TEXT PRIMARY KEY, created_at TEXT NOT NULL DEFAULT (datetime('now')))")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE _schema_version (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT (datetime('now')))")
            .execute(&pool)
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        use_local_time_for_created_at(&mut conn).await.unwrap();
        let version_after_first: i64 = sqlx::query_scalar("PRAGMA schema_version").fetch_one(&mut *conn).await.unwrap();
        use_local_time_for_created_at(&mut conn).await.unwrap();
        let version_after_second: i64 = sqlx::query_scalar("PRAGMA schema_version").fetch_one(&mut *conn).await.unwrap();
        assert_eq!(version_after_first, version_after_second, "second run must change nothing");
    }

    const KIVO_ID: &str = "3f2b8c1e-5a47-4d0e-9b61-0c7d2e8a9f10";
    const KIVO_ID_2: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    /// A sales-like table with the sync trigger shape the real schema has.
    async fn old_database(default_expr: &str) -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for ddl in [
            format!("CREATE TABLE sales (id TEXT PRIMARY KEY, created_at TEXT NOT NULL DEFAULT {default_expr}, updated_at TEXT, updated_by TEXT)"),
            "CREATE TABLE sync_queue (id TEXT PRIMARY KEY, record_id TEXT)".to_string(),
            "CREATE TRIGGER trg_sales_update AFTER UPDATE ON sales BEGIN INSERT INTO sync_queue (id, record_id) VALUES (lower(hex(randomblob(8))), NEW.id); END".to_string(),
            "CREATE TABLE _schema_version (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT (datetime('now')))".to_string(),
            "INSERT INTO sync_queue (id, record_id) VALUES ('keep-me', 'x')".to_string(),
        ] {
            sqlx::query(&ddl).execute(&pool).await.unwrap();
        }
        for (id, created) in [
            (KIVO_ID, "2026-12-09 09:21:43"),    // written by Kivo (UUID id), UTC
            ("22476", "2026-12-09 15:36:00"),    // imported from another app, already local
            (KIVO_ID_2, "2026-12-09T09:21:43Z"), // unexpected format: left alone
        ] {
            sqlx::query("INSERT INTO sales (id, created_at, updated_at, updated_by) VALUES (?, ?, '2026-01-01 00:00:00', 'cashier')")
                .bind(id)
                .bind(created)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool
    }

    async fn created_at(pool: &sqlx::SqlitePool, id: &str) -> String {
        sqlx::query_scalar("SELECT created_at FROM sales WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn existing_kivo_rows_move_to_local_time_and_imported_rows_do_not() {
        let pool = old_database("(datetime('now'))").await;
        let expected: String = sqlx::query_scalar("SELECT datetime('2026-12-09 09:21:43', 'localtime')")
            .fetch_one(&pool)
            .await
            .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        localize_timestamps(&mut conn, "2026-12-09 10:06:54").await.unwrap();
        drop(conn);

        assert_eq!(created_at(&pool, KIVO_ID).await, expected, "Kivo's own row becomes local time");
        assert_eq!(created_at(&pool, "22476").await, "2026-12-09 15:36:00", "imported row is untouched");
        assert_eq!(created_at(&pool, KIVO_ID_2).await, "2026-12-09T09:21:43Z", "odd formats are untouched");

        let (updated_at, updated_by): (String, String) =
            sqlx::query_as("SELECT updated_at, updated_by FROM sales WHERE id = ?").bind(KIVO_ID).fetch_one(&pool).await.unwrap();
        assert_eq!((updated_at.as_str(), updated_by.as_str()), ("2026-01-01 00:00:00", "cashier"));

        let queued: Vec<String> = sqlx::query_scalar("SELECT id FROM sync_queue").fetch_all(&pool).await.unwrap();
        assert_eq!(queued, vec!["keep-me".to_string()], "the shift must not queue rows for upload");

        // Running again (next app start) must not shift anything a second time.
        let mut conn = pool.acquire().await.unwrap();
        localize_timestamps(&mut conn, "2026-12-09 10:06:54").await.unwrap();
        drop(conn);
        assert_eq!(created_at(&pool, KIVO_ID).await, expected, "shifted exactly once");
    }

    #[tokio::test]
    async fn a_database_that_already_ran_the_first_local_release_only_shifts_older_rows() {
        let pool = old_database("(datetime('now','localtime'))").await;
        // Written after the first local-time release: already local, must stay as it is.
        sqlx::query("INSERT INTO sales (id, created_at) VALUES ('bbbbbbbb-cccc-dddd-eeee-ffffffffffff', '2026-12-09 18:00:00')")
            .execute(&pool)
            .await
            .unwrap();
        let expected_old: String = sqlx::query_scalar("SELECT datetime('2026-12-09 09:21:43', 'localtime')")
            .fetch_one(&pool)
            .await
            .unwrap();

        let mut conn = pool.acquire().await.unwrap();
        localize_timestamps(&mut conn, "2026-12-09 10:06:54").await.unwrap();
        drop(conn);

        assert_eq!(created_at(&pool, KIVO_ID).await, expected_old);
        assert_eq!(created_at(&pool, "bbbbbbbb-cccc-dddd-eeee-ffffffffffff").await, "2026-12-09 18:00:00");
    }

    #[tokio::test]
    async fn an_existing_database_is_backed_up_once_before_its_timestamps_move() {
        let dir = std::env::temp_dir().join(format!("kivo-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kivo.db");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&db).create_if_missing(true))
            .await
            .unwrap();
        for ddl in [
            "CREATE TABLE _schema_version (version INTEGER PRIMARY KEY)",
            "CREATE TABLE sales (id TEXT PRIMARY KEY, created_at TEXT)",
            "INSERT INTO sales VALUES ('3f2b8c1e-5a47-4d0e-9b61-0c7d2e8a9f10', '2026-12-09 09:21:43')",
        ] {
            sqlx::query(ddl).execute(&pool).await.unwrap();
        }

        super::backup_before_local_time_shift(&pool, &db).await.unwrap();
        let backups = |dir: &std::path::Path| {
            std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with("kivo.backup-before-localtime-"))
                .count()
        };
        assert_eq!(backups(&dir), 1, "one backup is written");

        sqlx::query("INSERT INTO _schema_version (version) VALUES (1001)").execute(&pool).await.unwrap();
        super::backup_before_local_time_shift(&pool, &db).await.unwrap();
        assert_eq!(backups(&dir), 1, "no second backup once the data has been moved");

        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn each_new_version_backs_up_once_and_only_three_are_kept() {
        let dir = std::env::temp_dir().join(format!("kivo-update-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kivo.db");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&db).create_if_missing(true))
            .await
            .unwrap();
        sqlx::query("CREATE TABLE items (id TEXT)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO items VALUES ('a')").execute(&pool).await.unwrap();

        for version in ["1.0.0", "1.0.0", "1.0.1", "1.0.2", "1.0.3"] {
            super::backup_before_new_version(&pool, &db, version).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let mut kept: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(super::UPDATE_BACKUP_PREFIX))
            .collect();
        kept.sort();
        assert_eq!(kept, ["kivo.backup-before-v1.0.1.db", "kivo.backup-before-v1.0.2.db", "kivo.backup-before-v1.0.3.db"]);

        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_fresh_database_is_marked_done_without_shifting_anything() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        super::run_migrations(&pool).await.unwrap();
        let marker: Option<i64> = sqlx::query_scalar("SELECT 1 FROM _schema_version WHERE version = 1001")
            .fetch_optional(&pool)
            .await
            .unwrap();
        assert!(marker.is_some(), "fresh installs are marked so later starts never shift data");
    }
    #[tokio::test]
    async fn units_differing_only_in_case_are_merged_with_their_history_and_newest_price() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        super::run_migrations(&pool).await.unwrap();
        for sql in [
            "INSERT INTO items (id, sku, name) VALUES ('i', 'S', 'Item')",
            "INSERT INTO item_units (id, item_id, unit_name, conversion, is_base, created_at) VALUES ('old', 'i', 'Pcs', 1, 1, '2026-01-01'), ('new', 'i', 'PCS', 1, 1, '2026-01-02'), ('box', 'i', 'Box', 10, 0, '2026-01-01')",
            "INSERT INTO item_prices (id, item_id, unit_id, customer_tier, price) VALUES ('p1', 'i', 'old', 'regular', 100), ('p2', 'i', 'new', 'regular', 150), ('p3', 'i', 'new', 'member', 140)",
            "INSERT INTO item_price_tiers (id, item_id, unit_id, tier_level, max_qty, price) VALUES ('t', 'i', 'new', 1, 5, 150)",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let mut conn = pool.acquire().await.unwrap();
        super::merge_duplicate_units(&mut conn).await.unwrap();
        super::merge_duplicate_units(&mut conn).await.unwrap(); // idempotent
        drop(conn);

        let units: Vec<String> = sqlx::query_scalar("SELECT id FROM item_units ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!(units, ["box", "old"]);
        let prices: Vec<(String, String, f64)> = sqlx::query_as("SELECT unit_id, customer_tier, price FROM item_prices ORDER BY customer_tier").fetch_all(&pool).await.unwrap();
        assert_eq!(prices, [("old".into(), "member".into(), 140.0), ("old".into(), "regular".into(), 150.0)]);
        let tier_unit: String = sqlx::query_scalar("SELECT unit_id FROM item_price_tiers").fetch_one(&pool).await.unwrap();
        assert_eq!(tier_unit, "old");
    }

    #[tokio::test]
    async fn stock_opname_lines_accept_expected_qty_after_migrations() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        super::run_migrations(&pool).await.unwrap();
        // run_migrations leaves foreign keys ON, like the app: the lines must reference stock_opnames.
        sqlx::query("INSERT OR IGNORE INTO branches (id, name) VALUES ('b1', 'Main')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO items (id, sku, name) VALUES ('i1', 'S1', 'Item')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO item_units (id, item_id, unit_name, conversion, is_base) VALUES ('u1', 'i1', 'PCS', 1, 1)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO stock_opnames (id, branch_id, status) VALUES ('o1', 'b1', 'draft')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO stock_opname_lines (id, opname_id, item_id, unit_id, expected_qty, actual_qty, diff_qty, hpp_value, notes) VALUES ('l1', 'o1', 'i1', 'u1', 1, 0, -1, 0, 'hilang')")
            .execute(&pool).await.unwrap();
        sqlx::query("UPDATE stock_opnames SET status = 'completed', completed_at = datetime('now') WHERE id = 'o1'").execute(&pool).await.unwrap();
        let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_queue WHERE table_name IN ('stock_opnames','stock_opname_lines')")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(queued, 3);
    }

    #[tokio::test]
    async fn an_old_stock_opname_lines_table_is_rebuilt_and_keeps_its_rows() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        for ddl in [
            "CREATE TABLE stock_opnames (id TEXT PRIMARY KEY)",
            "CREATE TABLE stock_opname_lines (id TEXT PRIMARY KEY, opname_id TEXT NOT NULL, item_id TEXT NOT NULL, unit_id TEXT NOT NULL, system_qty REAL NOT NULL, counted_qty REAL NOT NULL, difference REAL NOT NULL, notes TEXT)",
            "CREATE TABLE sync_queue (id TEXT PRIMARY KEY, table_name TEXT, record_id TEXT, operation TEXT, payload TEXT, branch_id TEXT)",
            "INSERT INTO stock_opnames (id) VALUES ('o1')",
            "INSERT INTO stock_opname_lines VALUES ('keep', 'o1', 'i1', 'u1', 5, 3, -2, 'n')",
            "INSERT INTO stock_opname_lines VALUES ('orphan', 'gone', 'i1', 'u1', 5, 3, -2, 'n')",
        ] {
            sqlx::query(ddl).execute(&pool).await.unwrap();
        }
        let mut conn = pool.acquire().await.unwrap();
        // Migrations run with foreign keys off; the scaffold above has no items/units tables.
        sqlx::query("PRAGMA foreign_keys=OFF").execute(&mut *conn).await.unwrap();
        super::repair_stock_opname_lines(&mut conn).await.unwrap();
        super::repair_stock_opname_lines(&mut conn).await.unwrap(); // idempotent
        drop(conn);
        let rows: Vec<(String, f64, f64, f64)> = sqlx::query_as("SELECT id, expected_qty, actual_qty, diff_qty FROM stock_opname_lines")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(rows, vec![("keep".to_string(), 5.0, 3.0, -2.0)]);
    }
}
