//! Bug reports, feature requests and fix requests.
//!
//! The AI assistants file them through the `report_issue` MCP tool (and the app files one by itself when a
//! run ends in an error), so the people who maintain Kivo can read what went wrong or what is wanted.
//! Each report is one small JSON file in the app's data folder, and `report_delivery` sends it to the
//! developers.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::AppState;

pub const KINDS: [&str; 3] = ["bug", "feature", "fix"];
const MAX_TITLE: usize = 120;
const MAX_DETAILS: usize = 4000;
const MAX_REPORTS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub id: String,
    /// `bug`, `feature` (something new) or `fix` (something that should change).
    pub kind: String,
    pub title: String,
    pub details: String,
    /// `open` or `done`.
    pub status: String,
    /// Who wrote it: `agent` (an assistant), `auto` (the app, after a failed run) or `user`.
    pub source: String,
    pub reporter: String,
    pub provider: String,
    pub app_version: String,
    pub created_at: String,
    pub updated_at: String,
    /// How many times the same report came in.
    pub count: u32,
    /// When it reached the developers; empty while it is still waiting.
    pub sent_at: String,
}

impl Default for Report {
    fn default() -> Self {
        Report {
            id: String::new(),
            kind: "bug".into(),
            title: String::new(),
            details: String::new(),
            status: "open".into(),
            source: "user".into(),
            reporter: String::new(),
            provider: String::new(),
            app_version: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            count: 1,
            sent_at: String::new(),
        }
    }
}

fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    super::agent::ai_dir(app, "reports")
}

fn clip(text: &str, max: usize) -> String {
    let flat: String = text.trim().chars().filter(|c| !c.is_control() || *c == '\n').collect();
    flat.chars().take(max).collect()
}

fn same_title(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn read_all(folder: &Path) -> Vec<Report> {
    let mut all: Vec<Report> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Report>(&t).ok())
        .collect();
    all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    all
}

fn write(folder: &Path, report: &Report) -> Result<(), String> {
    let text = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(format!("{}.json", report.id)), text).map_err(|e| e.to_string())
}

/// Keeps the newest reports; the folder cannot grow without end.
fn trim(folder: &Path) {
    let all = read_all(folder);
    if all.len() > MAX_REPORTS {
        for old in all.iter().skip(MAX_REPORTS) {
            let _ = std::fs::remove_file(folder.join(format!("{}.json", old.id)));
        }
    }
}

/// File a report. The same open report coming in again only raises its counter.
pub fn add(
    folder: &Path,
    kind: &str,
    title: &str,
    details: &str,
    source: &str,
    reporter: &str,
    provider: &str,
) -> Result<Report, String> {
    if !KINDS.contains(&kind) {
        return Err("Jenis laporan harus bug, feature, atau fix".into());
    }
    let title = clip(title, MAX_TITLE).replace('\n', " ");
    if title.is_empty() {
        return Err("Judul laporan masih kosong".into());
    }
    let now = chrono::Utc::now().to_rfc3339();
    if let Some(mut found) = read_all(folder).into_iter().find(|r| r.status == "open" && r.kind == kind && same_title(&r.title, &title)) {
        found.count += 1;
        found.updated_at = now;
        if found.details.is_empty() {
            found.details = clip(details, MAX_DETAILS);
        }
        write(folder, &found)?;
        return Ok(found);
    }
    let report = Report {
        id: Uuid::new_v4().simple().to_string(),
        kind: kind.into(),
        title,
        details: clip(details, MAX_DETAILS),
        status: "open".into(),
        source: source.into(),
        reporter: clip(reporter, 60),
        provider: provider.into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        created_at: now.clone(),
        updated_at: now,
        count: 1,
        sent_at: String::new(),
    };
    write(folder, &report)?;
    trim(folder);
    super::report_delivery::FILED.notify_one();
    Ok(report)
}

/// Reports the developers have not received yet, oldest first.
pub fn unsent(folder: &Path) -> Vec<Report> {
    let mut waiting: Vec<Report> = read_all(folder).into_iter().filter(|r| r.sent_at.is_empty()).collect();
    waiting.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    waiting
}

/// Read again before writing, so a status changed while sending is kept.
pub fn mark_sent(folder: &Path, id: &str) {
    if let Some(mut report) = read_all(folder).into_iter().find(|r| r.id == id) {
        report.sent_at = chrono::Utc::now().to_rfc3339();
        if let Err(e) = write(folder, &report) {
            eprintln!("⚠️ [Reports] Could not mark a report as sent: {}", e);
        }
    }
}

/// The app's own report after it stopped unexpectedly, from the newest line of the crash log.
pub fn add_crash(folder: &Path, log: &str) {
    let line = log.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("tanpa pesan");
    let title = format!("Kivo berhenti mendadak: {}", clip(line, 80));
    let tail = super::crashlog::trim_tail(log, MAX_DETAILS);
    if read_all(folder).iter().any(|r| r.status == "open" && same_title(&r.title, &clip(&title, MAX_TITLE))) {
        // The log stays until the user dismisses it; do not count the same crash on every start.
        return;
    }
    if let Err(e) = add(folder, "bug", &title, tail, "auto", "", "") {
        eprintln!("⚠️ [Reports] Could not file the crash report: {}", e);
    }
}

/// The app's own report after an assistant run ended in an error.
pub fn add_failed_run(folder: &Path, provider: &str, error: &str) {
    let first = error.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Asisten berhenti tanpa jawaban.");
    let title = format!("{} gagal menjawab: {}", provider, clip(first, 80));
    if let Err(e) = add(folder, "bug", &title, error, "auto", "", provider) {
        eprintln!("⚠️ [AI] Could not file the report: {}", e);
    }
}

// ─── MCP tools ────────────────────────────────────────────────────────────────

/// How long a failed tool call stays worth quoting in a report, and how many are quoted.
const FAILURE_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const FAILURES_QUOTED: usize = 3;
const FAILURES_KEPT: usize = 40;

/// Recent failed tool calls as (connection, when, "tool: error").
static FAILURES: std::sync::Mutex<Vec<(String, std::time::Instant, String)>> = std::sync::Mutex::new(Vec::new());

/// Remember a tool call that failed, so a report about it carries the real error and not only a retelling.
pub fn note_failure(connection: &str, tool: &str, error: &str) {
    let Ok(mut list) = FAILURES.lock() else { return };
    list.retain(|(_, when, _)| when.elapsed() < FAILURE_AGE);
    list.push((connection.into(), std::time::Instant::now(), format!("{}: {}", tool, clip(error, 200).replace('\n', " "))));
    let extra = list.len().saturating_sub(FAILURES_KEPT);
    list.drain(..extra);
}

/// The latest failures of one connection, oldest first.
pub fn recent_failures(connection: &str) -> Vec<String> {
    let Ok(list) = FAILURES.lock() else { return Vec::new() };
    let mut found: Vec<String> = list
        .iter()
        .rev()
        .filter(|(who, when, _)| who == connection && when.elapsed() < FAILURE_AGE)
        .take(FAILURES_QUOTED)
        .map(|(_, _, line)| line.clone())
        .collect();
    found.reverse();
    found
}

/// What Kivo knows about whoever is calling a report tool.
#[derive(Debug, Default)]
pub struct Caller {
    /// The assistant (claude, codex, agy); empty for an outside MCP client.
    pub provider: String,
    /// The signed-in user of the chat; empty when unknown.
    pub reporter: String,
    pub failures: Vec<String>,
    /// This build knows where to send reports.
    pub can_send: bool,
}

/// The assistant's text followed by the errors Kivo saw, with room kept for both.
fn with_failures(details: &str, failures: &[String]) -> String {
    if failures.is_empty() {
        return details.to_string();
    }
    let seen = format!("Error alat Kivo sebelumnya:\n- {}", failures.join("\n- "));
    let own = clip(details, MAX_DETAILS.saturating_sub(seen.chars().count() + 2));
    if own.is_empty() {
        seen
    } else {
        format!("{}\n\n{}", own, seen)
    }
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "report_issue",
            "description": "File a bug report, a feature request or a fix request for the Kivo developers. Use it when a Kivo tool fails or returns something wrong, when Kivo changes data it should not have, when the user reports a problem, or when the user asks for something Kivo cannot do yet. It needs no approval. Give a short specific title and the details (what was done, what happened, what was expected, error text). Kivo adds the version and recent tool errors itself. The same open report is not duplicated. Afterwards tell the user it was filed, and repeat what the delivery field says about sending.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": KINDS, "description": "bug = something is broken, feature = something new is wanted, fix = something works but should change." },
                    "title": { "type": "string", "description": "One short line." },
                    "details": { "type": "string", "description": "What happened, what was expected, error text, steps." }
                },
                "required": ["kind", "title"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }),
        json!({
            "name": "list_reports",
            "description": "List filed bug reports, feature requests and fix requests, newest first. Use it to check whether something was already reported, or to read what is still open.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["open", "done", "all"], "description": "Default open." },
                    "limit": { "type": "integer", "description": "Default 30, max 100." }
                }
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        }),
    ]
}

pub fn is_tool(name: &str) -> bool {
    matches!(name, "report_issue" | "list_reports")
}

pub fn run_tool(folder: &Path, name: &str, args: &Value, caller: &Caller) -> Result<Value, String> {
    let text = |key: &str| args.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match name {
        "report_issue" => {
            let details = with_failures(&text("details"), &caller.failures);
            let report = add(folder, &text("kind"), &text("title"), &details, "agent", &caller.reporter, &caller.provider)?;
            let delivery = if !report.sent_at.is_empty() {
                "The developers already received this report earlier."
            } else if caller.can_send {
                "Saved. Kivo emails it to the developers by itself, right away or as soon as this PC is online."
            } else {
                "Saved on this PC only. This copy of Kivo has no developer address yet, so it has NOT been sent."
            };
            Ok(json!({ "reported": true, "id": report.id, "times_reported": report.count, "delivery": delivery }))
        }
        "list_reports" => {
            let wanted = match text("status").as_str() {
                "done" => "done",
                "all" => "",
                _ => "open",
            };
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;
            let list: Vec<Value> = read_all(folder)
                .into_iter()
                .filter(|r| wanted.is_empty() || r.status == wanted)
                .take(limit)
                .map(|r| json!({
                    "id": r.id, "kind": r.kind, "title": r.title, "details": r.details, "status": r.status,
                    "source": r.source, "times_reported": r.count, "created_at": r.created_at,
                    "sent_to_developers": !r.sent_at.is_empty(),
                }))
                .collect();
            Ok(json!({ "reports": list }))
        }
        _ => Err("Alat tidak dikenal".into()),
    }
}

// ─── reporting without an account ─────────────────────────────────────────────

/// How many reports one app instance takes per hour from the sign-in screen, where nobody is identified.
const GUEST_PER_HOUR: usize = 20;

static GUEST_TIMES: std::sync::Mutex<Vec<std::time::Instant>> = std::sync::Mutex::new(Vec::new());

fn guest_allowed() -> bool {
    let Ok(mut times) = GUEST_TIMES.lock() else { return false };
    let hour = std::time::Duration::from_secs(3600);
    times.retain(|t| t.elapsed() < hour);
    if times.len() >= GUEST_PER_HOUR {
        return false;
    }
    times.push(std::time::Instant::now());
    true
}

/// A report from someone who has no account (or is not signed in), e.g. because they cannot sign in.
/// Only the Tauri window can call this; the shop's network API does not expose it.
#[tauri::command]
pub fn report_submit(app: AppHandle, kind: String, title: String, details: String) -> Result<(), String> {
    if !guest_allowed() {
        return Err("Terlalu banyak laporan dalam satu jam. Coba lagi nanti.".into());
    }
    add(&dir(&app)?, &kind, &title, &details, "user", "Tanpa akun", "").map(|_| ())
}

/// The page that opens a GitHub issue with a report already written in it, for the owner to look over and send.
pub fn github_issue_url(report: &Report) -> String {
    let label = match report.kind.as_str() {
        "feature" => "Permintaan fitur",
        "fix" => "Perbaikan",
        _ => "Bug",
    };
    let body = format!(
        "{}\n\n---\n{} | {} | v{} | dilaporkan {} kali",
        report.details.chars().take(1500).collect::<String>(),
        label,
        report.source,
        report.app_version,
        report.count
    );
    reqwest::Url::parse_with_params(
        "https://github.com/AchiraStudio/kivo/issues/new",
        [("title", format!("[{}] {}", label, report.title)), ("body", body)],
    )
    .map(|u| u.to_string())
    .unwrap_or_else(|_| "https://github.com/AchiraStudio/kivo/issues/new".into())
}

fn open_in_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://github.com/") {
        return Err("Alamat tidak diizinkan".into());
    }
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Open GitHub with this report filled in as a new issue. Nothing is sent until the owner submits it there.
#[tauri::command]
pub async fn report_open_github(app: AppHandle, token: String, id: String, state: State<'_, AppState>) -> Result<(), String> {
    let (_, owner) = who(token, &state).await?;
    if !owner {
        return Err("Hanya pemilik yang bisa mengirim laporan ke GitHub.".into());
    }
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Permintaan tidak valid".into());
    }
    let report = read_all(&dir(&app)?).into_iter().find(|r| r.id == id).ok_or("Laporan tidak ditemukan")?;
    open_in_browser(&github_issue_url(&report))
}

// ─── window commands ──────────────────────────────────────────────────────────

async fn who(token: String, state: &State<'_, AppState>) -> Result<(String, bool), String> {
    let user = super::auth::get_current_user(token, state.clone()).await?;
    let owner = matches!(user.role.to_lowercase().as_str(), "owner" | "sysadmin");
    Ok((user.name, owner))
}

/// Anyone signed in may report from the window.
#[tauri::command]
pub async fn report_add(
    app: AppHandle,
    token: String,
    kind: String,
    title: String,
    details: String,
    state: State<'_, AppState>,
) -> Result<Report, String> {
    let (name, _) = who(token, &state).await?;
    add(&dir(&app)?, &kind, &title, &details, "user", &name, "")
}

/// Reports are for the owner: they can hold store details.
#[tauri::command]
pub async fn report_list(app: AppHandle, token: String, state: State<'_, AppState>) -> Result<Vec<Report>, String> {
    let (_, owner) = who(token, &state).await?;
    if !owner {
        return Err("Hanya pemilik yang bisa membaca laporan.".into());
    }
    Ok(read_all(&dir(&app)?))
}

#[tauri::command]
pub async fn report_set_status(
    app: AppHandle,
    token: String,
    id: String,
    status: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (_, owner) = who(token, &state).await?;
    if !owner {
        return Err("Hanya pemilik yang bisa mengubah laporan.".into());
    }
    if !matches!(status.as_str(), "open" | "done") || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Permintaan tidak valid".into());
    }
    let folder = dir(&app)?;
    let mut report = read_all(&folder).into_iter().find(|r| r.id == id).ok_or("Laporan tidak ditemukan")?;
    report.status = status;
    report.updated_at = chrono::Utc::now().to_rfc3339();
    write(&folder, &report)
}

#[tauri::command]
pub async fn report_delete(app: AppHandle, token: String, id: String, state: State<'_, AppState>) -> Result<(), String> {
    let (_, owner) = who(token, &state).await?;
    if !owner {
        return Err("Hanya pemilik yang bisa menghapus laporan.".into());
    }
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Permintaan tidak valid".into());
    }
    std::fs::remove_file(dir(&app)?.join(format!("{}.json", id))).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_match_regardless_of_case_and_spaces() {
        assert!(same_title("  Stok salah ", "stok SALAH"));
        assert!(!same_title("stok salah", "stok benar"));
    }

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(clip("  a\u{0}b  ", 10), "ab");
        assert_eq!(clip(&"x".repeat(500), 120).chars().count(), 120);
    }

    #[test]
    fn filing_twice_raises_the_counter_and_tools_read_it_back() {
        let folder = std::env::temp_dir().join(format!("kivo-reports-test-{}", Uuid::new_v4().simple()));
        let handle = folder.as_path();

        let filed = run_tool(handle, "report_issue", &json!({ "kind": "bug", "title": "Stok salah", "details": "Angka beda" }), &Caller::default()).unwrap();
        assert_eq!(filed["times_reported"], 1);
        let again = run_tool(handle, "report_issue", &json!({ "kind": "bug", "title": " stok SALAH " }), &Caller::default()).unwrap();
        assert_eq!(again["times_reported"], 2);
        assert_eq!(again["id"], filed["id"]);
        run_tool(handle, "report_issue", &json!({ "kind": "feature", "title": "Cetak label" }), &Caller::default()).unwrap();

        let open = run_tool(handle, "list_reports", &json!({}), &Caller::default()).unwrap();
        assert_eq!(open["reports"].as_array().unwrap().len(), 2);
        assert!(run_tool(handle, "report_issue", &json!({ "kind": "nope", "title": "x" }), &Caller::default()).is_err());
        assert!(run_tool(handle, "report_issue", &json!({ "kind": "bug", "title": "  " }), &Caller::default()).is_err());

        add_failed_run(handle, "claude", "Not logged in\nplease run login");
        let all = run_tool(handle, "list_reports", &json!({ "status": "all" }), &Caller::default()).unwrap();
        let titles: Vec<&str> = all["reports"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
        assert!(titles.contains(&"claude gagal menjawab: Not logged in"), "{:?}", titles);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_assistant_report_carries_who_filed_it_the_real_errors_and_whether_it_can_be_sent() {
        let folder = std::env::temp_dir().join(format!("kivo-reports-test-{}", Uuid::new_v4().simple()));
        let connection = Uuid::new_v4().to_string();
        note_failure(&connection, "bulk_stock_opname", "FOREIGN KEY constraint failed");
        note_failure("someone-else", "add_item", "Barcode sudah dipakai");
        let caller = Caller { provider: "claude".into(), reporter: "Ani".into(), failures: recent_failures(&connection), can_send: true };
        let args = json!({ "kind": "bug", "title": "Opname gagal", "details": "x".repeat(MAX_DETAILS) });

        let filed = run_tool(&folder, "report_issue", &args, &caller).unwrap();
        assert!(filed["delivery"].as_str().unwrap().contains("emails it"), "{filed}");
        let report = read_all(&folder).remove(0);
        assert_eq!((report.provider.as_str(), report.reporter.as_str()), ("claude", "Ani"));
        assert!(report.details.ends_with("- bulk_stock_opname: FOREIGN KEY constraint failed"), "errors survive long details");
        assert!(!report.details.contains("Barcode"), "another chat's errors stay out");
        assert!(report.details.chars().count() <= MAX_DETAILS);

        let offline = run_tool(&folder, "report_issue", &json!({ "kind": "fix", "title": "Label" }), &Caller::default()).unwrap();
        assert!(offline["delivery"].as_str().unwrap().contains("NOT been sent"), "{offline}");
        mark_sent(&folder, filed["id"].as_str().unwrap());
        let again = run_tool(&folder, "report_issue", &args, &caller).unwrap();
        assert!(again["delivery"].as_str().unwrap().contains("already received"), "{again}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_github_link_carries_the_report_and_stays_on_github() {
        let report = Report { kind: "feature".into(), title: "Cetak label & harga".into(), details: "Baris 1\nBaris 2".into(), ..Report::default() };
        let url = github_issue_url(&report);
        assert!(url.starts_with("https://github.com/AchiraStudio/kivo/issues/new?title="));
        assert!(url.contains("Permintaan+fitur") || url.contains("Permintaan%20fitur"), "{url}");
        assert!(url.contains("label+%26+harga"), "{url}");
        assert!(open_in_browser("https://evil.example/x").is_err());
        assert!(open_in_browser("file:///C:/Windows/System32/calc.exe").is_err());
    }

    #[test]
    fn guests_are_limited_per_hour() {
        GUEST_TIMES.lock().unwrap().clear();
        assert!((0..GUEST_PER_HOUR).all(|_| guest_allowed()));
        assert!(!guest_allowed());
        GUEST_TIMES.lock().unwrap().clear();
    }

    #[test]
    fn the_two_tools_are_declared_and_recognised() {
        let names: Vec<String> = tool_definitions().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["report_issue", "list_reports"]);
        assert!(names.iter().all(|n| is_tool(n)));
        assert!(!is_tool("add_item"));
    }
}
