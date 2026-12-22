//! Sends filed reports to the Kivo developers, with nothing for the user to do.
//!
//! The app holds no password or token: it posts each report to a small relay the developers run
//! (docs/report-relay), which emails it. The relay address is set when the app is built
//! (`KIVO_REPORT_URL`). Without one, reports wait on this PC and go out from a later build.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use sqlx::SqlitePool;
use tauri::AppHandle;
use tokio::sync::Notify;

use super::agent_reports::{self, Report};

const BUILT_IN_URL: Option<&str> = option_env!("KIVO_REPORT_URL");
/// How often reports that could not be sent (offline, relay down) are tried again.
const RETRY_EVERY: Duration = Duration::from_secs(10 * 60);
const PER_ROUND: usize = 10;

/// Rung whenever a report is filed, so it leaves right away.
pub static FILED: Notify = Notify::const_new();

fn relay_url() -> Option<String> {
    // Development builds can point somewhere else without rebuilding.
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("KIVO_REPORT_URL") {
        if !url.trim().is_empty() {
            return Some(url.trim().to_string());
        }
    }
    BUILT_IN_URL.map(str::trim).filter(|u| u.starts_with("https://")).map(str::to_string)
}

/// Whether reports filed on this PC have somewhere to go.
pub fn configured() -> bool {
    relay_url().is_some()
}

/// Crash logs and error texts quote file paths. The Windows account name in them stays on this PC.
fn hide_account(text: &str) -> String {
    let separator = |c: char| c == '\\' || c == '/';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = ["\\Users\\", "/Users/", "/home/"].iter().filter_map(|m| rest.find(m).map(|i| i + m.len())).min() {
        // A path inside JSON has doubled separators.
        let at = at + rest[at..].len() - rest[at..].trim_start_matches(separator).len();
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(|c: char| separator(c) || matches!(c, '\n' | '"' | '\'' | ':')).unwrap_or(rest.len());
        out.push('*');
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn payload(report: &Report, store: &str) -> Value {
    json!({
        "id": report.id,
        "kind": report.kind,
        "title": hide_account(&report.title),
        "details": hide_account(&report.details),
        "source": report.source,
        "provider": report.provider,
        "app_version": report.app_version,
        "platform": std::env::consts::OS,
        "store": store,
        "count": report.count,
        "created_at": report.created_at,
    })
}

/// Sends what has not been sent yet, oldest first, and returns how many went out.
pub async fn flush(folder: &Path, url: &str, store: &str) -> usize {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(30)).build() else {
        return 0;
    };
    let mut sent = 0;
    for report in agent_reports::unsent(folder).into_iter().take(PER_ROUND) {
        let response = match client.post(url).json(&payload(&report, store)).send().await {
            Ok(response) => response,
            // No connection: everything after this would fail the same way.
            Err(_) => break,
        };
        // Only an explicit yes counts. A sign-in page or an error page is also "200 OK".
        let accepted = response.json::<Value>().await.is_ok_and(|body| body["ok"] == true);
        if accepted {
            agent_reports::mark_sent(folder, &report.id);
            sent += 1;
        }
    }
    sent
}

/// Runs for as long as the app does.
pub fn spawn_sender(app: AppHandle, pool: SqlitePool) {
    let Some(url) = relay_url() else { return };
    tauri::async_runtime::spawn(async move {
        loop {
            if let Ok(folder) = super::agent::ai_dir(&app, "reports") {
                let store: String = sqlx::query_scalar("SELECT value FROM global_settings WHERE key = 'company_name'")
                    .fetch_optional(&pool)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                flush(&folder, &url, &store).await;
            }
            tokio::select! {
                _ = FILED.notified() => {}
                _ = tokio::time::sleep(RETRY_EVERY) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    /// A stand-in relay that records what it receives and gives the same answer every time.
    async fn relay(answer: &'static str) -> (String, Arc<Mutex<Vec<Value>>>) {
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let store = seen.clone();
        let router = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
                store.lock().unwrap().push(body);
                answer
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.ok() });
        (url, seen)
    }

    fn folder_with_two_reports() -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("kivo-delivery-test-{}", Uuid::new_v4().simple()));
        agent_reports::add(&folder, "bug", "Harga tertimpa", "detail", "user", "Ani", "").unwrap();
        agent_reports::add(&folder, "feature", "Cetak label", "", "agent", "", "claude").unwrap();
        folder
    }

    #[tokio::test]
    async fn each_report_is_sent_once_and_without_the_staff_name() {
        let folder = folder_with_two_reports();
        let (url, seen) = relay(r#"{"ok":true}"#).await;

        assert_eq!(flush(&folder, &url, "Toko Uji").await, 2);
        assert_eq!(flush(&folder, &url, "Toko Uji").await, 0, "nothing goes out twice");

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen.iter().all(|r| r["store"] == "Toko Uji" && r.get("reporter").is_none()));
        assert!(agent_reports::unsent(&folder).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_account_name_is_cut_out_of_paths() {
        assert_eq!(hide_account(r"open C:\Users\Budi Santoso\AppData\kivo.db failed"), r"open C:\Users\*\AppData\kivo.db failed");
        assert_eq!(hide_account(r#"{"path":"C:\\Users\\budi\\x.xlsx"}"#), r#"{"path":"C:\\Users\\*\\x.xlsx"}"#);
        assert_eq!(hide_account("/home/budi/a and /Users/ani/b"), "/home/*/a and /Users/*/b");
        assert_eq!(hide_account("Stok pengguna salah"), "Stok pengguna salah");
    }

    #[tokio::test]
    async fn a_report_stays_queued_until_the_relay_says_yes() {
        let folder = folder_with_two_reports();
        for answer in [r#"{"ok":false,"error":"daily limit"}"#, "<html>Sign in</html>"] {
            let (url, _) = relay(answer).await;
            assert_eq!(flush(&folder, &url, "").await, 0, "{answer}");
        }
        assert_eq!(flush(&folder, "http://127.0.0.1:9/", "").await, 0, "offline");
        assert_eq!(agent_reports::unsent(&folder).len(), 2);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
