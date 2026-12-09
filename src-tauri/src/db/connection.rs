use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    SqlitePool,
};
use std::fs;
use std::path::PathBuf;
use tauri::Manager;

pub async fn establish_connection(app_handle: &tauri::AppHandle) -> Result<SqlitePool, String> {
    let app_dir: PathBuf = match app_handle.path().app_data_dir() {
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

    run_migrations(&pool).await?;

    Ok(pool)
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

    // Re-enable foreign keys after all migrations have completed
    sqlx::query("PRAGMA foreign_keys=ON;")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    println!("✅ All migrations up to date.");
    Ok(())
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
    use super::retry_with_backoff;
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
}
