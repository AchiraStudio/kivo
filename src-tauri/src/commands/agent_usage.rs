//! How much of each assistant's 5 hour and weekly limit is left.
//!
//! The three CLIs report it in three different ways, so this only reads what each one really says:
//! - Antigravity: `agy usage --json`, per group of models.
//! - Claude Code: a `rate_limit_event` inside every answer it streams (remembered here), or a tiny
//!   test message when the user asks for a fresh number.
//! - Codex: the newest `token_count` line in its own session files.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    /// "5h" or "weekly".
    pub window: String,
    /// What is left, 0.0 to 1.0.
    pub remaining: f64,
    /// RFC 3339; empty when the CLI did not say.
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    /// Which models share these limits.
    pub models: String,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub provider: String,
    /// When the figures were read, RFC 3339. Empty when there are none yet.
    pub updated_at: String,
    pub groups: Vec<Group>,
    /// Why there is nothing to show, or where the numbers come from.
    pub note: String,
}

fn rfc3339_from_epoch(secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.to_rfc3339())
}

fn window_name(minutes: f64) -> &'static str {
    if minutes <= 360.0 { "5h" } else { "weekly" }
}

// ─── Antigravity ──────────────────────────────────────────────────────────────

pub fn parse_agy(text: &str) -> Vec<Group> {
    let Ok(value) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    value["command"]["data"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| Group {
            name: g["name"].as_str().unwrap_or("Model").to_string(),
            models: g["description"].as_str().unwrap_or("").trim_start_matches("Models within this group: ").to_string(),
            buckets: g["buckets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| {
                    let window = match b["window"].as_str()? {
                        "5h" => "5h",
                        "weekly" => "weekly",
                        _ => return None,
                    };
                    Some(Bucket {
                        window: window.into(),
                        remaining: b["remaining_fraction"].as_f64()?.clamp(0.0, 1.0),
                        resets_at: b["reset_time"].as_str().filter(|s| !s.is_empty()).map(String::from),
                    })
                })
                .collect(),
        })
        .filter(|g| !g.buckets.is_empty())
        .collect()
}

// ─── Claude Code ──────────────────────────────────────────────────────────────

static CLAUDE: Mutex<Option<(String, Group)>> = Mutex::new(None);

pub fn parse_claude(event: &Value) -> Option<Group> {
    if event["type"] != "rate_limit_event" {
        return None;
    }
    let windows = &event["rate_limit_info"]["unifiedWindows"];
    let buckets: Vec<Bucket> = [("five_hour", "5h"), ("seven_day", "weekly")]
        .iter()
        .filter_map(|(key, window)| {
            let w = &windows[*key];
            let mut used = w["utilization"].as_f64()?;
            if used > 1.0 {
                used /= 100.0; // some versions report a percentage
            }
            Some(Bucket {
                window: (*window).into(),
                remaining: (1.0 - used).clamp(0.0, 1.0),
                resets_at: w["resetsAt"].as_i64().and_then(rfc3339_from_epoch),
            })
        })
        .collect();
    (!buckets.is_empty()).then(|| Group {
        name: "Akun Claude".into(),
        models: "Semua model Claude memakai batas yang sama".into(),
        buckets,
    })
}

/// Called for every line Claude streams; remembers the newest limits.
pub fn note_claude(event: &Value) {
    if let Some(group) = parse_claude(event) {
        if let Ok(mut slot) = CLAUDE.lock() {
            *slot = Some((chrono::Utc::now().to_rfc3339(), group));
        }
    }
}

fn claude_file(dir: &Path) -> PathBuf {
    dir.join("usage-claude.json")
}

/// Keep the last Claude figures across restarts.
pub fn save_claude(dir: &Path) {
    let snapshot = CLAUDE.lock().ok().and_then(|s| s.clone());
    if let Some(snapshot) = snapshot {
        let _ = std::fs::write(claude_file(dir), serde_json::to_vec(&snapshot).unwrap_or_default());
    }
}

fn load_claude(dir: &Path) -> Option<(String, Group)> {
    if let Some(found) = CLAUDE.lock().ok().and_then(|s| s.clone()) {
        return Some(found);
    }
    let saved: (String, Group) = serde_json::from_slice(&std::fs::read(claude_file(dir)).ok()?).ok()?;
    if let Ok(mut slot) = CLAUDE.lock() {
        *slot = Some(saved.clone());
    }
    Some(saved)
}

// ─── Codex ────────────────────────────────────────────────────────────────────

pub fn parse_codex_line(line: &str) -> Option<Group> {
    let value: Value = serde_json::from_str(line).ok()?;
    let payload = if value["payload"].is_object() { &value["payload"] } else { &value };
    if payload["type"] != "token_count" {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let buckets: Vec<Bucket> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let w = &payload["rate_limits"][*key];
            let used = w["used_percent"].as_f64()?;
            let minutes = w["window_minutes"].as_f64().unwrap_or(if *key == "primary" { 300.0 } else { 10080.0 });
            let resets = w["resets_at"]
                .as_i64()
                .or_else(|| w["resets_in_seconds"].as_i64().map(|s| now + s))
                .and_then(rfc3339_from_epoch);
            Some(Bucket {
                window: window_name(minutes).into(),
                remaining: (1.0 - used / 100.0).clamp(0.0, 1.0),
                resets_at: resets,
            })
        })
        .collect();
    (!buckets.is_empty()).then(|| Group {
        name: "Akun ChatGPT".into(),
        models: "Semua model Codex memakai batas yang sama".into(),
        buckets,
    })
}

fn newest_file(dir: &Path, depth: u8) -> Option<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    for e in entries {
        let path = e.path();
        if depth > 0 && path.is_dir() {
            if let Some(found) = newest_file(&path, depth - 1) {
                return Some(found);
            }
        } else if depth == 0 && path.extension().is_some_and(|x| x == "jsonl") {
            return Some(path);
        }
    }
    None
}

/// The newest limits Codex wrote down in its session files (read from the tail of the newest file).
pub fn codex_latest(codex_home: &Path) -> Option<(String, Group)> {
    let file = newest_file(&codex_home.join("sessions"), 3)?;
    let bytes = std::fs::read(&file).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(400_000)..];
    let text = String::from_utf8_lossy(tail);
    let group = text.lines().rev().find_map(parse_codex_line)?;
    let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
    Some((chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339(), group))
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(".codex"))
    })
}

// ─── commands ─────────────────────────────────────────────────────────────────

fn empty(provider: &str, note: &str) -> Usage {
    Usage { provider: provider.into(), updated_at: String::new(), groups: Vec::new(), note: note.into() }
}

fn from(provider: &str, found: Option<(String, Group)>, note: &str) -> Usage {
    match found {
        Some((at, group)) => Usage { provider: provider.into(), updated_at: at, groups: vec![group], note: String::new() },
        None => empty(provider, note),
    }
}

/// Run the CLI once with a one word message just to read the limits it reports.
async fn probe_claude(app: &AppHandle, path: &Path) {
    let Ok(dir) = super::agent::ai_dir(app, "workspace") else { return };
    let mut cmd = super::agent::command(path);
    cmd.args(["-p", "ok", "--model", "haiku", "--output-format", "stream-json", "--verbose"])
        .args(["--tools", "", "--setting-sources", "", "--strict-mcp-config"])
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return };
    let Some(mut out) = child.stdout.take() else { return };
    let mut text = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(60), out.read_to_string(&mut text)).await;
    let _ = child.kill().await;
    for line in text.lines() {
        if let Ok(event) = serde_json::from_str::<Value>(line) {
            note_claude(&event);
        }
    }
}

async fn read(app: &AppHandle, provider: &str, fresh: bool) -> Result<Usage, String> {
    match provider {
        "agy" => {
            let Some(path) = super::agent::find_binary(app, "agy") else {
                return Ok(empty("agy", "Antigravity belum terpasang."));
            };
            for attempt in 0..2 {
                if let Some(text) = super::agent::query(&path, &["usage", "--json"]).await {
                    let groups = parse_agy(&text);
                    if !groups.is_empty() {
                        return Ok(Usage { provider: "agy".into(), updated_at: chrono::Utc::now().to_rfc3339(), groups, note: String::new() });
                    }
                }
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                }
            }
            Ok(empty("agy", "Belum bisa membaca pemakaian. Pastikan sudah masuk, lalu coba lagi."))
        }
        "claude" => {
            let Some(path) = super::agent::find_binary(app, "claude") else {
                return Ok(empty("claude", "Claude Code belum terpasang."));
            };
            let dir = super::agent::ai_dir(app, "state")?;
            if fresh {
                probe_claude(app, &path).await;
                save_claude(&dir);
            }
            Ok(from(
                "claude",
                load_claude(&dir),
                "Claude Code melaporkan sisa limit setiap kali menjawab. Kirim satu pesan, atau tekan Perbarui.",
            ))
        }
        "codex" => {
            if super::agent::find_binary(app, "codex").is_none() {
                return Ok(empty("codex", "Codex belum terpasang."));
            }
            let found = codex_home().and_then(|h| codex_latest(&h));
            Ok(from("codex", found, "Codex mencatat sisa limit setelah menjawab. Kirim satu pesan lewat Codex dulu."))
        }
        _ => Err("Asisten tidak dikenal".into()),
    }
}

#[tauri::command]
pub async fn agent_usage(app: AppHandle, provider: String) -> Result<Usage, String> {
    read(&app, &provider, false).await
}

/// Same as `agent_usage`, but Claude Code sends one tiny test message to get a current number.
#[tauri::command]
pub async fn agent_usage_refresh(app: AppHandle, provider: String) -> Result<Usage, String> {
    read(&app, &provider, true).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agy_groups_and_windows_are_read_from_the_json() {
        let text = r#"{"command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon","buckets":[
              {"window":"weekly","remaining_fraction":0.387,"reset_time":"2026-12-13T15:41:31Z"},
              {"window":"5h","remaining_fraction":0.4056,"reset_time":"2026-12-11T18:51:27Z"}]},
            {"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5","buckets":[
              {"window":"weekly","remaining_fraction":1},{"window":"5h","remaining_fraction":1}]}]}}}"#;
        let groups = parse_agy(text);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].models, "Gemini 4 Neon, Gemini 4 Carbon");
        assert_eq!(groups[0].buckets[1].window, "5h");
        assert!((groups[0].buckets[1].remaining - 0.4056).abs() < 1e-9);
        assert_eq!(groups[1].buckets[0].resets_at, None);
        assert!(parse_agy("not json").is_empty());
    }

    #[test]
    fn claude_reports_used_share_which_becomes_what_is_left() {
        let event = json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
            "five_hour":{"utilization":0.31,"resetsAt":1797027600},
            "seven_day":{"utilization":0.45,"resetsAt":1797199200}}}});
        let group = parse_claude(&event).unwrap();
        assert!((group.buckets[0].remaining - 0.69).abs() < 1e-9);
        assert!((group.buckets[1].remaining - 0.55).abs() < 1e-9);
        assert!(group.buckets[0].resets_at.as_deref().unwrap().starts_with("2026-12-1"));
        assert!(parse_claude(&json!({"type":"assistant"})).is_none());
    }

    #[test]
    fn codex_limits_are_read_from_a_token_count_line() {
        let line = r#"{"timestamp":"x","type":"event_msg","payload":{"type":"token_count","rate_limits":{
            "primary":{"used_percent":12.0,"window_minutes":299,"resets_at":1797027600},
            "secondary":{"used_percent":4.5,"window_minutes":10079,"resets_in_seconds":3600}}}}"#
            .replace('\n', "");
        let group = parse_codex_line(&line).unwrap();
        assert_eq!(group.buckets[0].window, "5h");
        assert!((group.buckets[0].remaining - 0.88).abs() < 1e-9);
        assert_eq!(group.buckets[1].window, "weekly");
        assert!(group.buckets[1].resets_at.is_some());
        assert!(parse_codex_line(r#"{"type":"event_msg","payload":{"type":"agent_message"}}"#).is_none());
    }

    #[test]
    fn the_newest_codex_session_decides() {
        let home = std::env::temp_dir().join(format!("kivo-codex-{}", uuid::Uuid::new_v4().simple()));
        let day = |d: &str| home.join("sessions").join("2026").join("12").join(d);
        std::fs::create_dir_all(day("10")).unwrap();
        std::fs::create_dir_all(day("11")).unwrap();
        let line = |used: f64| {
            format!(r#"{{"payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{},"window_minutes":300,"resets_at":1797027600}}}}}}}}"#, used)
        };
        std::fs::write(day("10").join("rollout-a.jsonl"), format!("{}\n", line(90.0))).unwrap();
        std::fs::write(day("11").join("rollout-b.jsonl"), format!("{}\n{{\"type\":\"x\"}}\n{}\n", line(10.0), line(20.0))).unwrap();
        let (_, group) = codex_latest(&home).unwrap();
        assert!((group.buckets[0].remaining - 0.8).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(home);
    }
}
