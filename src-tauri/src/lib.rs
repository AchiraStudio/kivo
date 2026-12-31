mod db {
    pub mod connection;
    pub mod models;
}
mod commands;

use sqlx::SqlitePool;
use tauri::Manager;
pub struct AppState {
    pub db_pool: SqlitePool,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = dotenvy::dotenv();
    let _ = dotenvy::from_filename(".env");
    let _ = dotenvy::from_filename("../.env");

    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            // The AI window replaced the old PowerShell setup script; clear what it left on this PC.
            let cleanup_handle = handle.clone();
            std::thread::spawn(move || {
                let removed = commands::legacy::remove_old_setup(&cleanup_handle);
                if !removed.is_empty() {
                    println!("🧹 Sisa script lama dihapus: {}", removed.join(", "));
                }
            });
            // From here on every Rust panic is written to crash.log, which the app shows on the
            // next launch. Without this a crash on a phone left no trace anyone could read.
            if let Some(path) = commands::crashlog::log_path(&handle) {
                commands::crashlog::install_panic_hook(path);
            }
            // Retries a few times: a briefly locked database right after launch or an update used
            // to close the app instantly.
            let pool = match tauri::async_runtime::block_on(db::connection::establish_connection_with_retry(&handle)) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("❌ DATABASE FATAL ERROR: {}", e);
                    if let Some(crash_log) = commands::crashlog::log_path(&handle) {
                        let timestamp = chrono::Local::now().to_rfc3339();
                        let msg = format!("[{}] DATABASE FATAL ERROR (after retries):\n{}\n", timestamp, e);
                        commands::crashlog::append_entry(&crash_log, &msg);
                    }
                    if let Some(appdata) = std::env::var_os("APPDATA") {
                        let _ = std::fs::write(
                            std::path::Path::new(&appdata).join("kivo_crash.log"),
                            format!("DATABASE ERROR: {}", e),
                        );
                    }
                    panic!("❌ DATABASE FATAL ERROR: {}", e);
                }
            };

            app.manage(AppState { db_pool: pool.clone() });

            println!("✅ Database connected & AppState managed.");

            // A crash from the last run becomes a report, and waiting reports are sent.
            if let (Some(crash_log), Ok(reports)) =
                (commands::crashlog::log_path(&handle), commands::agent::ai_dir(&handle, "reports"))
            {
                if let Ok(log) = std::fs::read_to_string(crash_log) {
                    if !log.trim().is_empty() {
                        commands::agent_reports::add_crash(&reports, &log);
                    }
                }
            }
            commands::report_delivery::spawn_sender(handle.clone(), pool.clone());
            commands::sync::spawn_sync_worker(pool.clone());
            commands::sync::spawn_pull_worker(pool.clone(), handle.clone());

            // Auto-start Embedded MCP Server on Desktop app load (127.0.0.1:3700/mcp)
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                let pool_for_mcp = pool.clone();
                let handle_for_mcp = handle.clone();
                tauri::async_runtime::spawn(async move {
                    commands::mcp::start_mcp_server(
                        pool_for_mcp,
                        handle_for_mcp,
                        commands::mcp::DEFAULT_MCP_PORT,
                    )
                    .await;
                });
                commands::agent_tasks::spawn_scheduler(handle.clone(), pool.clone());
            }

            // Token files left by a crash or power cut must not linger.
            if let Ok(dir) = commands::agent::ai_dir(&handle, "tmp") {
                commands::agent_terminal::remove_stale_token_files(&dir);
            }
            if let Ok(runs) = commands::agent::ai_dir(&handle, "runs") {
                commands::agent::remove_stale_run_mcp_configs(&runs);
            }

            // Spawn LAN Auto-Discovery and Embedded Local Server only if setup completed and enabled
            let pool_for_lan = pool.clone();
            let handle_for_lan = handle.clone();
            tauri::async_runtime::spawn(async move {
                let has_completed: String = sqlx::query_scalar(
                    "SELECT value FROM global_settings WHERE key = 'has_completed_setup'"
                )
                .fetch_optional(&pool_for_lan)
                .await
                .unwrap_or(None)
                .unwrap_or_default();

                let lan_enabled: String = sqlx::query_scalar(
                    "SELECT value FROM global_settings WHERE key = 'lan_auto_connect'"
                )
                .fetch_optional(&pool_for_lan)
                .await
                .unwrap_or(None)
                .unwrap_or_default();

                if has_completed == "true" {
                    commands::lan::start_lan_http_server(pool_for_lan.clone(), handle_for_lan.clone(), 3699).await;
                    if commands::online::setting(&pool_for_lan, "online_autostart").await == "true" {
                        commands::online::start(handle_for_lan.clone());
                    }
                    if lan_enabled == "true" || lan_enabled == "1" {
                        commands::lan::spawn_lan_discovery_service(pool_for_lan, handle_for_lan).await;
                    }
                }
            });

            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        // Closing the main window closes its pop-out page windows too, so they never outlive it.
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { .. } = event {
                    commands::agent::stop_all();
                    commands::online::stop();
                    for (label, w) in window.app_handle().webview_windows() {
                        if label.starts_with("page-") {
                            let _ = w.close();
                        }
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::masters::get_brands,
            commands::masters::add_brand,
            commands::masters::update_brand,
            commands::masters::delete_brand,
            commands::masters::auto_assign_brands,
            commands::masters::discover_potential_brands,
            commands::masters::get_categories,
            commands::masters::add_category,
            commands::masters::update_category,
            commands::masters::delete_category,
            commands::masters::get_banks,
            commands::masters::get_settings,
            commands::masters::set_setting,
            commands::whatsapp::open_whatsapp,
            commands::whatsapp::get_whatsapp_capabilities,
            commands::crashlog::get_crash_log,
            commands::crashlog::clear_crash_log,
            commands::items::get_items_filtered,
            commands::items::get_item,
            commands::items::add_item,
            commands::items::update_item,
            commands::items::delete_item,
            commands::items::toggle_item_active,
            commands::items::bulk_update_category,
            commands::items::add_item_unit,
            commands::items::update_item_unit,
            commands::items::delete_item_unit,
            commands::items::set_item_price,
            commands::items::set_item_cost_price,
            commands::items::update_item_wholesale_price,
            commands::items::save_item_price_tiers,
            commands::items::get_item_price_tiers,
            commands::inventory::get_stock_overview,
            commands::inventory::get_low_stock_alerts,
            commands::inventory::get_stock_movements,
            commands::inventory::adjust_stock,
            commands::inventory::set_initial_stock,
            commands::inventory::apply_hpp_retroactive,
            commands::inventory::bulk_add_stock,
            commands::inventory::create_opname_session,
            commands::inventory::submit_opname_lines,
            commands::inventory::finalize_opname,
            commands::suppliers::get_suppliers,
            commands::suppliers::add_supplier,
            commands::suppliers::update_supplier,
            commands::suppliers::toggle_supplier_active,
            commands::customers::get_customers,
            commands::customers::add_customer,
            commands::customers::update_customer,
            commands::customers::toggle_customer_active,
            commands::health::get_health_records,
            commands::health::save_health_record,
            commands::health::delete_health_record,
            commands::health::get_medicine_presets,
            commands::health::save_medicine_preset,
            commands::health::delete_medicine_preset,
            // Phase 4
            commands::purchasing::get_purchase_orders,
            commands::purchasing::get_po_lines,
            commands::purchasing::create_purchase_order,
            commands::purchasing::receive_goods,
            commands::purchasing::receive_goods_direct,
            commands::purchasing::cancel_purchase_order,
            commands::purchasing::add_purchase_payment, // ADDED
            commands::purchasing::create_purchase_return, // ADDED
            commands::purchasing::get_purchases,
            commands::purchasing::get_purchase_detail,
            // Phase 5
            commands::sales::create_sale,
            commands::sales::get_sales,
            commands::sales::get_sales_history,
            commands::sales::get_sale_detail,
            commands::sales::create_sale_return,
            commands::sales::get_next_transaction_no,
            commands::sales::open_cash_drawer,
            commands::sales::delete_sale,
            commands::sales::correct_sale_hpp,
            // Phase 6
            commands::promos::get_promos,
            commands::promos::get_promo_detail,
            commands::promos::create_promo,
            commands::promos::update_promo,
            commands::promos::delete_promo,
            commands::promos::toggle_promo_active,
            commands::promos::calculate_discounts,
            // Phase 7
            commands::accounting::get_accounts,
            commands::accounting::create_account,
            commands::accounting::update_account,
            commands::accounting::delete_account,
            commands::accounting::get_journal_entries,
            commands::accounting::get_journal_detail,
            commands::accounting::create_manual_journal,
            commands::accounting::get_trial_balance,
            commands::accounting::get_profit_loss,
            commands::accounting::get_balance_sheet,
            commands::accounting::cash_in,
            commands::accounting::cash_out,
            // Phase 8 — Reports
            commands::reports::get_sales_summary,
            commands::reports::get_top_selling_items,
            commands::reports::get_sales_by_payment_method,
            commands::reports::get_stock_valuation,
            commands::reports::get_expiring_items,
            commands::reports::get_outstanding_payables,
            commands::reports::get_purchase_summary,
            commands::reports::get_supplier_price_comparison,
            commands::reports::get_customer_report,
            commands::reports::get_sales_recap_report,
            commands::reports::get_detailed_sales_lines,
            commands::reports::get_sales_by_cashier_summary,
            commands::reports::get_daily_sales_recap,
            // Phase 9 - Excel Import/Export
            commands::excel::import_items_excel,
            commands::excel::export_items_excel,
            commands::excel::export_stock_excel,
            commands::excel::export_sales_excel,
            commands::excel::export_receive_template,
            commands::excel::parse_receive_excel,

            // Phase 9 - Auth
            commands::auth::login,
            commands::auth::logout,
            commands::auth::get_current_user,
            commands::auth::get_users,
            commands::auth::create_user,
            commands::auth::toggle_user_active,
            commands::auth::reset_user_password,
            commands::auth::update_user,
            commands::auth::delete_user,
            commands::auth::assign_user_workspace,
            commands::auth::get_permission_definitions,
            commands::auth::get_role_default_permissions,
            commands::auth::update_role_default_permissions,
            commands::auth::get_user_permissions,
            commands::auth::update_user_permissions,
            
            // Phase 9 - Sync
            commands::sync::receive_cloud_sync,
            commands::sync::join_workspace,
            commands::sync::create_workspace,
            commands::sync::create_workspace_invite,
            commands::sync::nuke_cloud_workspace_data,
            commands::sync::get_sync_status,
            commands::sync::trigger_sync_push,
            commands::sync::trigger_sync_pull,
            commands::sync::leave_workspace,
            commands::sync::sysadmin_login,
            commands::sync::sysadmin_get_workspaces,
            commands::sync::get_available_workspaces,
            commands::sync::sysadmin_create_workspace,
            commands::sync::sysadmin_create_workspace_invite,
            commands::sync::sysadmin_update_workspace_password,
            commands::sync::sysadmin_delete_workspace,
            commands::sync::get_cloud_config,
            commands::sync::set_cloud_config,
            commands::sync::test_cloud_connection,
            commands::sync::get_bootstrap_sql,
            commands::sync::get_truncate_sql,
            commands::sync::open_browser_url,

            // Phase 10 - Maintenance
            commands::maintenance::optimize_database,
            commands::maintenance::export_database,
            commands::maintenance::open_devtools,
            commands::maintenance::list_printers,
            commands::maintenance::kick_cash_drawer,
            commands::maintenance::print_raw_receipt,
            commands::receipt::reprint_receipt,
            commands::admin::reset_db_specific,
            // Phase 11 - Local Network (LAN) Offline Discovery & Sync
            commands::lan::get_lan_status,
            commands::lan::get_lan_peers,
            commands::lan::scan_lan_subnet,
            commands::lan::discover_kivo_hosts,
            commands::lan::set_lan_role,
            commands::lan::set_lan_device_name,
            commands::lan::set_lan_auto_connect,
            commands::lan::disconnect_lan_parent,
            commands::lan_auth::lan_pairing,
            commands::lan_auth::lan_revoke_devices,
            commands::lan::test_lan_connection,
            commands::lan::trigger_lan_sync_now,
            commands::lan::clone_from_parent,
            commands::lan::lan_remote_kick_drawer,
            commands::lan::lan_remote_print_receipt,

            // Kivo AI workspace (Claude Code / Codex / Antigravity CLI)
            commands::agent::agent_providers,
            commands::agent::agent_login,
            commands::agent::agent_list_sessions,
            commands::agent::agent_get_session,
            commands::agent::agent_rename_session,
            commands::agent::agent_delete_session,
            commands::agent::agent_send,
            commands::agent::agent_stop,
            commands::agent_images::agent_image,
            commands::agent_images::agent_fetch_image,
            commands::agent_terminal::term_open,
            commands::agent_terminal::term_write,
            commands::agent_terminal::term_resize,
            commands::agent_terminal::term_attach,
            commands::agent_terminal::term_list,
            commands::agent_terminal::term_close,
            commands::agent_import::import_list,
            commands::agent_import::import_chats,
            commands::agent_tasks::task_list,
            commands::agent_tasks::task_save,
            commands::agent_tasks::task_delete,
            commands::agent_tasks::task_run_now,
            commands::agent_tasks::task_email_get,
            commands::agent_tasks::task_email_save,
            commands::agent_tasks::task_email_test,
            commands::agent_reports::report_add,
            commands::agent_reports::report_submit,
            commands::agent_reports::report_open_github,
            commands::agent_reports::report_list,
            commands::agent_reports::report_set_status,
            commands::agent_reports::report_delete,
            commands::agent_usage::agent_usage,
            commands::agent_usage::agent_usage_refresh,
            commands::online::online_status,
            commands::online::online_start,
            commands::online::online_stop,
            commands::online::online_new_key,
            commands::online::online_save_settings,
            commands::online::online_connect,
            commands::online::online_copy_database,
            commands::online::setup_join_lan,
            commands::online::restart_app,
            commands::agent_approval::agent_approvals,
            commands::agent_approval::agent_approval_resolve,
            commands::agent_policy::agent_access,
            commands::agent_policy::agent_set_policy,

            // AI Native Request

            // App Updater
            commands::updater::check_for_updates,
            commands::updater::download_and_install_update,
            commands::updater::run_installer_manually,

            // Embedded MCP Server
            commands::mcp::get_mcp_status,
            commands::mcp::set_mcp_enabled,
            commands::mcp::regenerate_mcp_token,
            commands::mcp::list_mcp_tools,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                commands::agent::stop_all_runs();
                commands::agent_terminal::close_all();
            }
        });
}
