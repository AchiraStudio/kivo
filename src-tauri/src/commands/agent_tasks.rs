//! Daily tasks: a message sent to an assistant at a set time, with the answer e-mailed, e.g. the day's sales
//! report. Kivo has to be open at that time; a task that was missed runs when Kivo opens later the same day.
//! Tasks only read store data: nobody is there to approve a change.

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::AppState;

const SMTP_KEY: &str = "smtp_settings";
const MAX_TASKS: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// `HH:MM`, the PC's local time.
    pub time: String,
    /// 0 = Monday ... 6 = Sunday. Empty means every day.
    pub days: Vec<u8>,
    /// Comma separated addresses. Empty: the answer is only kept in Kivo.
    pub email_to: String,
    pub enabled: bool,
    pub owner: String,
    pub branch_id: String,
    pub last_run_on: String,
    pub last_run_at: String,
    /// `ok`, `warn` (answered but the e-mail failed), `error` or empty.
    pub last_status: String,
    pub last_message: String,
    pub last_result: String,
}

static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn mark_running(id: &str) -> bool {
    let Ok(mut guard) = RUNNING.lock() else { return false };
    guard.get_or_insert_with(HashSet::new).insert(id.to_string())
}

fn unmark_running(id: &str) {
    if let Ok(mut guard) = RUNNING.lock() {
        if let Some(set) = guard.as_mut() {
            set.remove(id);
        }
    }
}

fn is_running(id: &str) -> bool {
    RUNNING.lock().ok().and_then(|g| g.as_ref().map(|s| s.contains(id))).unwrap_or(false)
}

fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    super::agent::ai_dir(app, "tasks")
}

fn read_all(folder: &std::path::Path) -> Vec<Task> {
    let mut all: Vec<Task> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Task>(&t).ok())
        .collect();
    all.sort_by(|a, b| a.time.cmp(&b.time).then(a.name.cmp(&b.name)));
    all
}

fn write(folder: &std::path::Path, task: &Task) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(task).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(format!("{}.json", task.id)), text).map_err(|e| e.to_string())
}

fn parse_time(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M").ok()
}

/// Whether `task` should start now. `now` is the PC's local time.
pub fn is_due(task: &Task, now: NaiveDateTime) -> bool {
    if !task.enabled || task.prompt.trim().is_empty() || task.provider.is_empty() {
        return false;
    }
    let Some(at) = parse_time(&task.time) else { return false };
    let today = now.date();
    let weekday = today.weekday().num_days_from_monday() as u8;
    if !task.days.is_empty() && !task.days.contains(&weekday) {
        return false;
    }
    if task.last_run_on == today.to_string() {
        return false;
    }
    now.time() >= at
}

/// What the assistant is told: the date, how to write for e-mail, and the task itself.
fn full_prompt(task: &Task, today: NaiveDate) -> String {
    format!(
        "Tanggal hari ini: {}, {} (waktu setempat). Ini tugas terjadwal: tidak ada orang yang menjawab pertanyaan, jadi kerjakan sampai selesai \
         dengan data toko lewat alat kivo (hanya membaca). Tulis hasilnya sebagai teks biasa yang rapi untuk dibaca di email, \
         tanpa tabel markdown dan tanpa menanyakan apa pun.\n\n{}",
        weekday_name(today), today, task.prompt.trim()
    )
}

fn weekday_name(date: NaiveDate) -> &'static str {
    use chrono::Datelike;
    ["Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu"][date.weekday().num_days_from_monday() as usize]
}

// ─── e-mail ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from: String,
    /// `starttls` (usually port 587) or `tls` (usually port 465). `none` is only honoured for a mail server on this PC.
    pub security: String,
}

/// What the window sees of the e-mail settings: never the password.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtpView {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub from: String,
    pub security: String,
    pub has_password: bool,
}

async fn load_smtp(pool: &SqlitePool) -> Smtp {
    let text: Option<String> = sqlx::query_scalar("SELECT value FROM global_settings WHERE key = ?")
        .bind(SMTP_KEY)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn parse_recipients(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|a| a.contains('@') && !a.starts_with('@') && !a.ends_with('@') && a.len() <= 200)
        .map(str::to_string)
        .take(10)
        .collect()
}

fn is_local_host(host: &str) -> bool {
    matches!(host.trim().to_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn send_mail(smtp: &Smtp, to: &[String], subject: &str, body: &str) -> Result<(), String> {
    use lettre::message::Mailbox;
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::{Message, SmtpTransport, Transport};

    if smtp.host.is_empty() || smtp.from.is_empty() {
        return Err("Pengaturan email belum diisi".into());
    }
    let from: Mailbox = smtp.from.parse().map_err(|_| "Alamat pengirim tidak valid".to_string())?;
    let mut builder = Message::builder().from(from).subject(subject);
    for address in to {
        builder = builder.to(address.parse().map_err(|_| format!("Alamat tidak valid: {}", address))?);
    }
    let message = builder.body(body.to_string()).map_err(|e| e.to_string())?;
    let port = if smtp.port == 0 { if smtp.security == "tls" { 465 } else { 587 } } else { smtp.port };
    let relay = match smtp.security.as_str() {
        "tls" => SmtpTransport::relay(&smtp.host).map_err(|e| e.to_string())?,
        "none" if is_local_host(&smtp.host) => SmtpTransport::builder_dangerous(&smtp.host),
        _ => SmtpTransport::starttls_relay(&smtp.host).map_err(|e| e.to_string())?,
    };
    let mut transport = relay.port(port).timeout(Some(std::time::Duration::from_secs(30)));
    if !smtp.username.is_empty() {
        transport = transport.credentials(Credentials::new(smtp.username.clone(), smtp.password.clone()));
    }
    transport.build().send(&message).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn send_mail(_: &Smtp, _: &[String], _: &str, _: &str) -> Result<(), String> {
    Err("Email hanya tersedia di aplikasi desktop".into())
}

// ─── running ──────────────────────────────────────────────────────────────────

/// Run a task now and e-mail the answer. Updates and saves the task's last result.
pub async fn execute(app: &AppHandle, pool: &SqlitePool, id: &str) {
    let Ok(folder) = dir(app) else { return };
    let Some(mut task) = read_all(&folder).into_iter().find(|t| t.id == id) else { return };
    if !mark_running(&task.id) {
        return;
    }
    let today = Local::now().date_naive();
    let prompt = full_prompt(&task, today);
    let title = format!("Tugas: {}", task.name);
    let outcome = super::agent::run_headless(app, &task.provider, &task.model, &task.effort, &prompt, &title, &task.owner, &task.branch_id).await;

    match outcome {
        Err(e) if e.starts_with(super::agent::BUSY) => {
            // Another run holds the assistant: leave the task due so the next check tries again.
            unmark_running(&task.id);
            return;
        }
        Err(e) => {
            task.last_status = "error".into();
            task.last_message = e;
            task.last_result.clear();
        }
        Ok(text) => {
            task.last_result = text.chars().take(30_000).collect();
            task.last_status = "ok".into();
            task.last_message.clear();
            let to = parse_recipients(&task.email_to);
            if !to.is_empty() {
                let smtp = load_smtp(pool).await;
                let subject = format!("Kivo: {} ({})", task.name, today);
                let body = task.last_result.clone();
                match tokio::task::spawn_blocking(move || send_mail(&smtp, &to, &subject, &body)).await {
                    Ok(Ok(())) => task.last_message = format!("Terkirim ke {}", task.email_to.trim()),
                    Ok(Err(e)) => {
                        task.last_status = "warn".into();
                        task.last_message = format!("Laporan jadi, tetapi email gagal: {}", e);
                    }
                    Err(e) => {
                        task.last_status = "warn".into();
                        task.last_message = format!("Laporan jadi, tetapi email gagal: {}", e);
                    }
                }
            }
        }
    }
    task.last_run_on = today.to_string();
    task.last_run_at = chrono::Utc::now().to_rfc3339();
    let _ = write(&folder, &task);
    unmark_running(&task.id);
}

/// Checks every 30 seconds for tasks that are due.
pub fn spawn_scheduler(app: AppHandle, pool: SqlitePool) {
    tauri::async_runtime::spawn(async move {
        // Let the MCP server and the window come up first.
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        loop {
            if let Ok(folder) = dir(&app) {
                let now = Local::now().naive_local();
                for task in read_all(&folder).into_iter().filter(|t| is_due(t, now) && !is_running(&t.id)) {
                    execute(&app, &pool, &task.id).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
}

// ─── window commands ──────────────────────────────────────────────────────────

async fn owner_only(token: String, state: &State<'_, AppState>) -> Result<super::auth::UserInfo, String> {
    let user = super::auth::get_current_user(token, state.clone()).await?;
    if !matches!(user.role.to_lowercase().as_str(), "owner" | "sysadmin") {
        return Err("Hanya pemilik yang bisa mengatur tugas harian.".into());
    }
    Ok(user)
}

#[tauri::command]
pub async fn task_list(app: AppHandle, token: String, state: State<'_, AppState>) -> Result<Vec<Task>, String> {
    owner_only(token, &state).await?;
    let mut tasks = read_all(&dir(&app)?);
    for t in tasks.iter_mut() {
        if is_running(&t.id) {
            t.last_status = "running".into();
        }
    }
    Ok(tasks)
}

#[tauri::command]
pub async fn task_save(app: AppHandle, token: String, mut task: Task, state: State<'_, AppState>) -> Result<Task, String> {
    let user = owner_only(token, &state).await?;
    let folder = dir(&app)?;
    task.name = task.name.trim().chars().take(80).collect();
    if task.name.is_empty() {
        return Err("Nama tugas masih kosong".into());
    }
    if task.prompt.trim().is_empty() {
        return Err("Isi tugas masih kosong".into());
    }
    if parse_time(&task.time).is_none() {
        return Err("Jam harus berformat JJ:MM".into());
    }
    if !["claude", "codex", "agy"].contains(&task.provider.as_str()) {
        return Err("Pilih asisten untuk tugas ini".into());
    }
    if task.days.iter().any(|d| *d > 6) {
        return Err("Hari tidak valid".into());
    }
    if !task.email_to.trim().is_empty() && parse_recipients(&task.email_to).is_empty() {
        return Err("Alamat email tidak valid".into());
    }
    let existing = read_all(&folder);
    let old = existing.iter().find(|t| t.id == task.id);
    if old.is_none() && existing.len() >= MAX_TASKS {
        return Err(format!("Maksimal {} tugas", MAX_TASKS));
    }
    // Results and who owns the task are not the window's to set.
    match old {
        Some(o) => {
            task.owner = o.owner.clone();
            task.branch_id = o.branch_id.clone();
            task.last_run_on = o.last_run_on.clone();
            task.last_run_at = o.last_run_at.clone();
            task.last_status = o.last_status.clone();
            task.last_message = o.last_message.clone();
            task.last_result = o.last_result.clone();
        }
        None => {
            task.id = Uuid::new_v4().simple().to_string();
            task.owner = user.id.clone();
            task.branch_id = user.branch_id.clone().unwrap_or_else(|| "branch_001".into());
            task.last_run_on.clear();
            task.last_run_at.clear();
            task.last_status.clear();
            task.last_message.clear();
            task.last_result.clear();
        }
    }
    task.days.sort_unstable();
    task.days.dedup();
    write(&folder, &task)?;
    Ok(task)
}

#[tauri::command]
pub async fn task_delete(app: AppHandle, token: String, id: String, state: State<'_, AppState>) -> Result<(), String> {
    owner_only(token, &state).await?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Permintaan tidak valid".into());
    }
    std::fs::remove_file(dir(&app)?.join(format!("{}.json", id))).map_err(|e| e.to_string())
}

/// Start a task now, without waiting for its time. Returns at once; the result appears in the task.
#[tauri::command]
pub async fn task_run_now(app: AppHandle, token: String, id: String, state: State<'_, AppState>) -> Result<(), String> {
    owner_only(token, &state).await?;
    if is_running(&id) {
        return Err("Tugas ini sedang berjalan".into());
    }
    let folder = dir(&app)?;
    let mut task = read_all(&folder).into_iter().find(|t| t.id == id).ok_or("Tugas tidak ditemukan")?;
    // Running by hand does not count as today's run, so the scheduled one still happens.
    task.last_run_on.clear();
    let _ = write(&folder, &task);
    let pool = state.db_pool.clone();
    tauri::async_runtime::spawn(async move {
        execute(&app, &pool, &id).await;
    });
    Ok(())
}

#[tauri::command]
pub async fn task_email_get(token: String, state: State<'_, AppState>) -> Result<SmtpView, String> {
    owner_only(token, &state).await?;
    let s = load_smtp(&state.db_pool).await;
    Ok(SmtpView { host: s.host, port: s.port, username: s.username, from: s.from, security: s.security, has_password: !s.password.is_empty() })
}

/// An empty password keeps the one already saved.
#[tauri::command]
pub async fn task_email_save(token: String, settings: Smtp, state: State<'_, AppState>) -> Result<(), String> {
    owner_only(token, &state).await?;
    let mut next = settings;
    if next.password.is_empty() {
        next.password = load_smtp(&state.db_pool).await.password;
    }
    next.host = next.host.trim().to_string();
    next.username = next.username.trim().to_string();
    next.from = next.from.trim().to_string();
    if next.security == "none" && !is_local_host(&next.host) {
        return Err("Tanpa enkripsi hanya boleh untuk server email di PC ini (localhost)".into());
    }
    if next.security != "tls" && next.security != "none" {
        next.security = "starttls".into();
    }
    let text = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    sqlx::query("INSERT INTO global_settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(SMTP_KEY)
        .bind(text)
        .execute(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn task_email_test(token: String, to: String, state: State<'_, AppState>) -> Result<(), String> {
    owner_only(token, &state).await?;
    let recipients = parse_recipients(&to);
    if recipients.is_empty() {
        return Err("Isi alamat email tujuan".into());
    }
    let smtp = load_smtp(&state.db_pool).await;
    tokio::task::spawn_blocking(move || send_mail(&smtp, &recipients, "Kivo: email percobaan", "Kalau email ini sampai, pengaturan email Kivo sudah benar."))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(h, m, 0).unwrap() // a Monday
    }

    fn task() -> Task {
        Task { id: "a".into(), prompt: "x".into(), provider: "claude".into(), time: "08:00".into(), enabled: true, ..Task::default() }
    }

    #[test]
    fn a_task_is_due_from_its_time_until_it_has_run_today() {
        let mut t = task();
        assert!(!is_due(&t, at(7, 59)));
        assert!(is_due(&t, at(8, 0)));
        assert!(is_due(&t, at(21, 30)), "opened late in the day: still runs");
        t.last_run_on = "2026-12-14".into();
        assert!(!is_due(&t, at(21, 30)));
        t.last_run_on = "2026-12-13".into();
        assert!(is_due(&t, at(9, 0)));
    }

    #[test]
    fn days_and_switches_are_respected() {
        let mut t = task();
        t.days = vec![1, 2]; // Tuesday, Wednesday; the test day is a Monday
        assert!(!is_due(&t, at(9, 0)));
        t.days = vec![0];
        assert!(is_due(&t, at(9, 0)));
        t.enabled = false;
        assert!(!is_due(&t, at(9, 0)));
        let mut broken = task();
        broken.time = "late".into();
        assert!(!is_due(&broken, at(9, 0)));
    }

    #[test]
    fn recipients_are_split_and_junk_is_dropped() {
        assert_eq!(parse_recipients("a@x.com, b@y.id; c@z.com  nonsense @bad bad@"), ["a@x.com", "b@y.id", "c@z.com"]);
        assert!(parse_recipients("tanpa alamat").is_empty());
    }

    #[test]
    fn the_scheduled_prompt_carries_the_date_and_the_task() {
        let text = full_prompt(&task(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        assert!(text.contains("Senin, 2026-12-14") && text.ends_with('x'));
    }
}
