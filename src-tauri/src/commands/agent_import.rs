//! Bring chats from the assistants' own history (Claude Code, Codex, Antigravity) into Kivo.
//!
//! The imported chat keeps the assistant's own conversation id, so the next message continues the real
//! conversation with all its context. What Kivo shows is read from the assistant's saved transcript.
//! Antigravity keeps transcripts in a private format: only its title and first message can be shown.

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use super::agent::{Message, Part, Session};
use crate::AppState;

const MAX_LISTED: usize = 200;
const MAX_MESSAGES: usize = 400;
const MAX_TEXT: usize = 12_000;

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub messages: usize,
    /// The folder the chat was held in, when the assistant says.
    pub folder: String,
    pub imported: bool,
}

struct Parsed {
    id: String,
    title: String,
    updated_at: String,
    folder: String,
    messages: Vec<Message>,
}

fn home(app: &AppHandle) -> Option<PathBuf> {
    app.path().home_dir().ok()
}

fn clip(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Text injected by the assistant's own tooling, not written by the person.
fn is_injected(text: &str) -> bool {
    let t = text.trim_start();
    ["<system-reminder>", "<command-", "<local-command", "<ide_", "<environment_context>", "<user-prompt", "Caveat: The messages below", "# AGENTS.md"]
        .iter()
        .any(|p| t.starts_with(p))
}

fn tool_detail(input: &Value) -> String {
    input
        .as_object()
        .and_then(|o| o.values().find_map(|v| v.as_str()))
        .map(|s| clip(&s.replace('\n', " "), 90))
        .unwrap_or_default()
}

fn push_message(out: &mut Vec<Message>, role: &str, parts: Vec<Part>, at: &str) {
    if parts.is_empty() {
        return;
    }
    // Several assistant steps in a row are one answer.
    if role == "assistant" {
        if let Some(last) = out.last_mut().filter(|m| m.role == "assistant") {
            last.parts.extend(parts);
            return;
        }
    }
    out.push(Message { role: role.into(), parts, compact: false, at: at.into() });
}

// ─── Claude Code ──────────────────────────────────────────────────────────────

fn parse_claude(text: &str, fallback_id: &str) -> Parsed {
    let mut parsed = Parsed { id: fallback_id.into(), title: String::new(), updated_at: String::new(), folder: String::new(), messages: Vec::new() };
    let mut first_user = String::new();
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        let kind = event["type"].as_str().unwrap_or("");
        if let Some(stamp) = event["timestamp"].as_str() {
            parsed.updated_at = stamp.to_string();
        }
        if parsed.folder.is_empty() {
            if let Some(cwd) = event["cwd"].as_str() {
                parsed.folder = cwd.to_string();
            }
        }
        if let Some(id) = event["sessionId"].as_str().filter(|_| parsed.id.is_empty()) {
            parsed.id = id.to_string();
        }
        match kind {
            "ai-title" => {
                if let Some(t) = event["aiTitle"].as_str().or_else(|| event["title"].as_str()) {
                    parsed.title = clip(t, 80);
                }
            }
            "user" | "assistant" => {
                if event["isSidechain"].as_bool() == Some(true) || event["isMeta"].as_bool() == Some(true) {
                    continue;
                }
                let at = event["timestamp"].as_str().unwrap_or("");
                let content = &event["message"]["content"];
                let mut parts = Vec::new();
                match content {
                    Value::String(s) if !is_injected(s) => parts.push(Part::Text { text: clip(s, MAX_TEXT) }),
                    Value::Array(items) => {
                        for item in items {
                            match item["type"].as_str() {
                                Some("text") => {
                                    let t = item["text"].as_str().unwrap_or("");
                                    if !t.trim().is_empty() && !(kind == "user" && is_injected(t)) {
                                        parts.push(Part::Text { text: clip(t, MAX_TEXT) });
                                    }
                                }
                                Some("tool_use") if kind == "assistant" => parts.push(Part::Tool {
                                    id: item["id"].as_str().unwrap_or("").into(),
                                    name: item["name"].as_str().unwrap_or("alat").into(),
                                    detail: tool_detail(&item["input"]),
                                    status: "done".into(),
                                }),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                if kind == "user" && first_user.is_empty() {
                    if let Some(Part::Text { text }) = parts.first() {
                        first_user = text.clone();
                    }
                }
                push_message(&mut parsed.messages, kind, parts, at);
            }
            _ => {}
        }
    }
    if parsed.title.is_empty() {
        parsed.title = clip(first_user.lines().next().unwrap_or("Chat Claude Code"), 60);
    }
    parsed
}

fn claude_files(app: &AppHandle) -> Vec<PathBuf> {
    let Some(root) = home(app).map(|h| h.join(".claude").join("projects")) else { return Vec::new() };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().is_dir())
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| is_id(s) && !s.starts_with("agent-")))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().take(MAX_LISTED).map(|f| f.1).collect()
}

// ─── Codex ────────────────────────────────────────────────────────────────────

fn parse_codex(text: &str, fallback_id: &str) -> Parsed {
    let mut parsed = Parsed { id: fallback_id.into(), title: String::new(), updated_at: String::new(), folder: String::new(), messages: Vec::new() };
    let mut first_user = String::new();
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        if let Some(stamp) = event["timestamp"].as_str() {
            parsed.updated_at = stamp.to_string();
        }
        let payload = &event["payload"];
        match event["type"].as_str() {
            Some("session_meta") => {
                if let Some(id) = payload["id"].as_str() {
                    parsed.id = id.to_string();
                }
                if let Some(cwd) = payload["cwd"].as_str() {
                    parsed.folder = cwd.to_string();
                }
            }
            Some("response_item") if payload["type"].as_str() == Some("message") => {
                let role = payload["role"].as_str().unwrap_or("");
                if role != "user" && role != "assistant" {
                    continue;
                }
                let joined: String = payload["content"]
                    .as_array()
                    .map(|items| items.iter().filter_map(|i| i["text"].as_str()).collect::<Vec<_>>().join(""))
                    .unwrap_or_default();
                if joined.trim().is_empty() || (role == "user" && is_injected(&joined)) {
                    continue;
                }
                if role == "user" && first_user.is_empty() {
                    first_user = joined.clone();
                }
                let at = event["timestamp"].as_str().unwrap_or("");
                push_message(&mut parsed.messages, role, vec![Part::Text { text: clip(&joined, MAX_TEXT) }], at);
            }
            _ => {}
        }
    }
    parsed.title = clip(first_user.lines().next().unwrap_or("Chat Codex"), 60);
    parsed
}

fn codex_files(app: &AppHandle) -> Vec<PathBuf> {
    let root = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| home(app).map(|h| h.join(".codex"))).map(|r| r.join("sessions"));
    let Some(root) = root else { return Vec::new() };
    let mut files = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "jsonl")
                && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rollout-"))
            {
                if let Some(modified) = path.metadata().ok().and_then(|m| m.modified().ok()) {
                    files.push((modified, path));
                }
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().take(MAX_LISTED).map(|f| f.1).collect()
}

/// The conversation id inside `rollout-2026-01-01T10-00-00-<uuid>.jsonl`.
fn codex_id_of(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    stem.get(stem.len().saturating_sub(36)..).filter(|s| is_id(s)).unwrap_or("").to_string()
}

// ─── Antigravity ──────────────────────────────────────────────────────────────

/// Antigravity's index of its conversations: title, first message, time.
fn parse_agy_index(text: &str) -> Vec<Parsed> {
    let Ok(root) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(all) = root["conversations"].as_object() else { return Vec::new() };
    let mut out: Vec<Parsed> = all
        .iter()
        .filter_map(|(id, entry)| {
            let s = &entry["summary"];
            let preview = s["Preview"].as_str().unwrap_or("").trim();
            if !is_id(id) || preview.is_empty() {
                return None;
            }
            let title = s["Title"].as_str().filter(|t| !t.trim().is_empty()).map(|t| clip(t, 80)).unwrap_or_else(|| clip(preview.lines().next().unwrap_or(preview), 60));
            let at = s["UpdatedAt"].as_str().unwrap_or("").to_string();
            let folder = s["WorkspaceURIs"][0].as_str().unwrap_or("").trim_start_matches("file:///").to_string();
            let messages = vec![
                Message { role: "user".into(), parts: vec![Part::Text { text: clip(preview, MAX_TEXT) }], compact: false, at: at.clone() },
                Message {
                    role: "assistant".into(),
                    parts: vec![Part::Notice { text: "Isi lengkap percakapan ini tersimpan di Antigravity. Kivo hanya bisa menampilkan pesan pertamanya, tetapi pesan berikutnya melanjutkan percakapan aslinya.".into() }],
                    // `compact` is what makes the chat show a notice part instead of an empty bubble.
                    compact: true,
                    at: at.clone(),
                },
            ];
            Some(Parsed { id: id.clone(), title, updated_at: at, folder, messages })
        })
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out.truncate(MAX_LISTED);
    out
}

fn agy_index(app: &AppHandle) -> Vec<Parsed> {
    let Some(path) = home(app).map(|h| h.join(".gemini").join("antigravity-cli").join("cache").join("conversation_metadata.json")) else { return Vec::new() };
    std::fs::read_to_string(path).map(|t| parse_agy_index(&t)).unwrap_or_default()
}

// ─── listing and importing ────────────────────────────────────────────────────

fn load(app: &AppHandle, provider: &str) -> Result<Vec<Parsed>, String> {
    match provider {
        "claude" => Ok(claude_files(app)
            .into_iter()
            .filter_map(|p| {
                let id = p.file_stem()?.to_str()?.to_string();
                Some(parse_claude(&std::fs::read_to_string(&p).ok()?, &id))
            })
            .filter(|p| !p.messages.is_empty())
            .collect()),
        "codex" => Ok(codex_files(app)
            .into_iter()
            .filter_map(|p| {
                let id = codex_id_of(&p);
                Some(parse_codex(&std::fs::read_to_string(&p).ok()?, &id))
            })
            .filter(|p| is_id(&p.id) && !p.messages.is_empty())
            .collect()),
        "agy" => Ok(agy_index(app)),
        other => Err(format!("Asisten tidak dikenal: {}", other)),
    }
}

fn source_of(provider: &str, id: &str) -> String {
    format!("{}:{}", provider, id)
}

fn already(app: &AppHandle) -> std::collections::HashSet<String> {
    let Ok(folder) = super::agent::ai_dir(app, "sessions") else { return Default::default() };
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter_map(|v| v["source"].as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .collect()
}

pub(crate) async fn owner_only(token: String, state: &State<'_, AppState>) -> Result<super::auth::UserInfo, String> {
    let user = super::auth::get_current_user(token, state.clone()).await?;
    if !matches!(user.role.to_lowercase().as_str(), "owner" | "sysadmin") {
        return Err("Hanya pemilik yang bisa mengimpor riwayat chat.".into());
    }
    Ok(user)
}

/// The chats an assistant has saved on this PC, newest first.
#[tauri::command]
pub async fn import_list(app: AppHandle, token: String, provider: String, state: State<'_, AppState>) -> Result<Vec<Candidate>, String> {
    owner_only(token, &state).await?;
    let handle = app.clone();
    let name = provider.clone();
    let chats = tauri::async_runtime::spawn_blocking(move || load(&handle, &name)).await.map_err(|e| e.to_string())??;
    let done = already(&app);
    Ok(chats
        .into_iter()
        .map(|c| Candidate {
            imported: done.contains(&source_of(&provider, &c.id)),
            messages: c.messages.iter().filter(|m| m.role == "user").count(),
            id: c.id,
            title: c.title,
            updated_at: c.updated_at,
            folder: c.folder,
        })
        .collect())
}

/// Add the chosen chats to Kivo's history. Returns how many were added.
#[tauri::command]
pub async fn import_chats(
    app: AppHandle,
    token: String,
    provider: String,
    ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let user = owner_only(token, &state).await?;
    if ids.iter().any(|i| !is_id(i)) {
        return Err("Permintaan tidak valid".into());
    }
    let handle = app.clone();
    let name = provider.clone();
    let chats = tauri::async_runtime::spawn_blocking(move || load(&handle, &name)).await.map_err(|e| e.to_string())??;
    let mut done = already(&app);
    let mut added = 0;
    for chat in chats.into_iter().filter(|c| ids.contains(&c.id)) {
        let source = source_of(&provider, &chat.id);
        if !done.insert(source.clone()) {
            continue;
        }
        let mut messages = chat.messages;
        if messages.len() > MAX_MESSAGES {
            messages.drain(..messages.len() - MAX_MESSAGES);
        }
        let created = messages.first().map(|m| m.at.clone()).filter(|a| !a.is_empty()).unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let session = Session {
            id: Uuid::new_v4().to_string(),
            owner: user.id.clone(),
            provider: provider.clone(),
            title: chat.title,
            cli_id: Some(chat.id),
            created_at: created,
            updated_at: if chat.updated_at.is_empty() { chrono::Utc::now().to_rfc3339() } else { chat.updated_at },
            messages,
            running: false,
            model: String::new(),
            effort: String::new(),
            mode: String::new(),
            commands: Vec::new(),
            context_tokens: 0,
            summary: String::new(),
            usage_seen: false,
            source,
            schema: super::agent::SESSION_SCHEMA,
            unread: Vec::new(),
        };
        super::agent::save_session(&app, &session)?;
        added += 1;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_transcript_becomes_messages_with_tools_and_no_injected_text() {
        let text = [
            r#"{"type":"mode","mode":"normal","sessionId":"abc"}"#,
            r#"{"type":"user","timestamp":"2026-12-01T01:00:00Z","cwd":"C:\\toko","message":{"content":"Berapa stok Aspirin?"}}"#,
            r#"{"type":"user","timestamp":"2026-12-01T01:00:01Z","message":{"content":[{"type":"text","text":"<system-reminder>jangan tampilkan</system-reminder>"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-01T01:00:02Z","message":{"content":[{"type":"tool_use","id":"t1","name":"search_items","input":{"query":"Aspirin","limit":5}}]}}"#,
            r#"{"type":"user","timestamp":"2026-12-01T01:00:03Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"..."}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-01T01:00:04Z","message":{"content":[{"type":"text","text":"Stok Aspirin 40."}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sub agent"}]}}"#,
            r#"{"type":"ai-title","aiTitle":"Cek stok Aspirin"}"#,
        ]
        .join("\n");
        let p = parse_claude(&text, "abc");
        assert_eq!(p.title, "Cek stok Aspirin");
        assert_eq!(p.folder, "C:\\toko");
        assert_eq!(p.messages.len(), 2, "one question, one merged answer");
        assert_eq!(p.messages[0].role, "user");
        let answer = &p.messages[1].parts;
        assert!(matches!(&answer[0], Part::Tool { name, detail, .. } if name == "search_items" && detail == "Aspirin"));
        assert!(matches!(&answer[1], Part::Text { text } if text == "Stok Aspirin 40."));
    }

    #[test]
    fn a_codex_rollout_keeps_real_messages_and_its_id() {
        let text = [
            r#"{"timestamp":"2026-12-01T01:00:00Z","type":"session_meta","payload":{"id":"0199-aaaa","cwd":"C:\\toko"}}"#,
            r#"{"timestamp":"2026-12-01T01:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}"#,
            r#"{"timestamp":"2026-12-01T01:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Halo Codex"}]}}"#,
            r#"{"timestamp":"2026-12-01T01:00:03Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Halo!"}]}}"#,
        ]
        .join("\n");
        let p = parse_codex(&text, "");
        assert_eq!((p.id.as_str(), p.title.as_str(), p.messages.len()), ("0199-aaaa", "Halo Codex", 2));
    }

    #[test]
    fn antigravity_conversations_come_from_its_index() {
        let text = r#"{"conversations":{"0362facd-e5cd-4113-b4ef-4a5f4b7ed6a6":{"summary":{"Title":"","Preview":"Hitung merek\nlalu laporkan","UpdatedAt":"2026-12-11T17:05:06Z","WorkspaceURIs":["file:///C:/toko"]}},"bad id!":{"summary":{"Preview":"x"}},"1111":{"summary":{"Preview":""}}}}"#;
        let list = parse_agy_index(text);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Hitung merek");
        assert_eq!(list[0].folder, "C:/toko");
        assert!(matches!(&list[0].messages[1].parts[0], Part::Notice { .. }));
    }

    /// Reads the history that really exists on this PC. Run by hand: `cargo test real_history -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_history_on_this_pc_parses() {
        let home = PathBuf::from(std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap());
        let mut checked = 0;
        for project in std::fs::read_dir(home.join(".claude").join("projects")).unwrap().flatten() {
            for file in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
                let path = file.path();
                let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                if path.extension().is_some_and(|x| x == "jsonl") && is_id(&id) && !id.starts_with("agent-") && checked < 25 {
                    let p = parse_claude(&std::fs::read_to_string(&path).unwrap(), &id);
                    let users = p.messages.iter().filter(|m| m.role == "user").count();
                    println!("claude {} | {} msgs ({} questions) | {}", &id[..8], p.messages.len(), users, p.title);
                    assert!(p.messages.iter().all(|m| !m.parts.is_empty()));
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "no Claude history found");
        let agy = std::fs::read_to_string(home.join(".gemini/antigravity-cli/cache/conversation_metadata.json")).unwrap();
        let list = parse_agy_index(&agy);
        println!("agy conversations: {}", list.len());
        assert!(!list.is_empty());
    }

    #[test]
    fn ids_are_checked_and_the_codex_id_is_read_from_the_file_name() {
        assert!(is_id("0362facd-e5cd-4113-b4ef-4a5f4b7ed6a6"));
        assert!(!is_id("../x") && !is_id("a b") && !is_id(""));
        let p = Path::new("rollout-2026-12-01T10-00-00-0199aaaa-bbbb-cccc-dddd-eeeeffff0000.jsonl");
        assert_eq!(codex_id_of(p), "0199aaaa-bbbb-cccc-dddd-eeeeffff0000");
    }
}
