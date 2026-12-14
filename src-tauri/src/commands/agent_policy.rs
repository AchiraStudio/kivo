//! Who may use which AI model, effort and permission mode on this PC.
//!
//! The owner sets one rule for the PC and optionally one per user; a choice must pass both.
//! `agent_send` checks it, so greying options out in the UI is not the only barrier.

use crate::AppState;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::collections::HashMap;
use tauri::State;

const SETTING_KEY: &str = "ai_policy";

/// `read` can only look; `store` can change store data, and every change waits for the user's
/// approval (see `agent_approval`). There is no mode with a shell or files on this PC.
pub const MODES: [&str; 2] = ["read", "store"];

/// `None` in any field means "no restriction".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// Entries are `provider:model`; an empty model means the CLI's own default.
    pub models: Option<Vec<String>>,
    pub efforts: Option<Vec<String>>,
    pub modes: Option<Vec<String>>,
}

/// What a new chat starts with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub mode: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub defaults: Option<Choice>,
    pub device: Rule,
    /// Keyed by user id.
    pub users: HashMap<String, Rule>,
}

/// Everyone may change data (with approval) unless the owner locked them to reading.
fn default_modes() -> Vec<String> {
    MODES.iter().map(|m| m.to_string()).collect()
}

/// The mode a chat really runs in: changing data whenever the rules allow it.
pub fn effective_mode(limits: &Rule) -> &'static str {
    if limits.modes.as_ref().map_or(true, |l| l.iter().any(|m| m == "store")) {
        "store"
    } else {
        "read"
    }
}

fn is_owner(role: &str) -> bool {
    matches!(role.to_lowercase().as_str(), "owner" | "sysadmin")
}

fn both(a: &Option<Vec<String>>, b: &Option<Vec<String>>) -> Option<Vec<String>> {
    match (a, b) {
        (None, None) => None,
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (Some(x), Some(y)) => Some(x.iter().filter(|v| y.contains(v)).cloned().collect()),
    }
}

/// Map legacy mode names from older Kivo versions (`plan`, `full`, `edit`, `write`, `auto`,
/// `accept-edits`, `default`) onto the current two-mode model (`read`, `store`) while preserving
/// order and deduplicating.
fn normalize_modes(list: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for m in list {
        let mapped = match m.as_str() {
            "read" | "plan" => "read",
            "store" | "full" | "edit" | "write" | "auto" | "accept-edits" | "default" => "store",
            _ => continue,
        };
        if !out.iter().any(|x| x == mapped) {
            out.push(mapped.to_string());
        }
    }
    out
}

fn normalize_policy(policy: &mut Policy) {
    if let Some(modes) = &mut policy.device.modes {
        *modes = normalize_modes(modes);
    }
    for rule in policy.users.values_mut() {
        if let Some(modes) = &mut rule.modes {
            *modes = normalize_modes(modes);
        }
    }
    if let Some(defaults) = &mut policy.defaults {
        defaults.mode = match defaults.mode.as_str() {
            "plan" => "read".into(),
            "full" | "edit" | "write" | "auto" | "accept-edits" | "default" => "store".into(),
            _ => defaults.mode.clone(),
        };
    }
}

/// The limits that apply to one user on this PC. `modes` is always filled in.
pub fn resolve(policy: &Policy, user_id: &str, role: &str) -> Rule {
    let user = policy.users.get(user_id).cloned().unwrap_or_default();
    let _ = role;
    let mut modes = user.modes.as_deref().map(normalize_modes).unwrap_or_else(default_modes);
    if let Some(device) = &policy.device.modes {
        let device = normalize_modes(device);
        modes.retain(|m| device.contains(m));
    }
    if modes.is_empty() {
        modes.push("read".into());
    }
    Rule {
        models: both(&user.models, &policy.device.models),
        efforts: both(&user.efforts, &policy.device.efforts),
        modes: Some(modes),
    }
}

pub fn permit(rule: &Rule, provider: &str, model: &str, effort: &str, mode: &str) -> Result<(), String> {
    let allows = |list: &Option<Vec<String>>, value: &str| list.as_ref().map_or(true, |l| l.iter().any(|v| v == value));
    if !allows(&rule.modes, mode) {
        return Err("Mode izin ini dikunci untuk Anda.".into());
    }
    if !allows(&rule.models, &format!("{}:{}", provider, model)) {
        return Err("Model ini dikunci. Pilih model lain.".into());
    }
    // Antigravity models without effort levels send none; the others must name an allowed one.
    let effort_optional = provider == "agy" && effort.is_empty();
    if !effort_optional && !allows(&rule.efforts, effort) {
        return Err("Tingkat usaha (effort) ini dikunci. Pilih yang lain.".into());
    }
    Ok(())
}

pub async fn load(state: &State<'_, AppState>) -> Result<Policy, String> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM global_settings WHERE key = ?")
        .bind(SETTING_KEY)
        .fetch_optional(&state.db_pool)
        .await
        .map_err(|e| e.to_string())?;
    match raw {
        // A damaged policy must not silently unlock everything.
        Some(text) if !text.is_empty() => {
            let mut policy: Policy =
                serde_json::from_str(&text).map_err(|e| format!("Pengaturan kunci AI rusak: {}", e))?;
            normalize_policy(&mut policy);
            Ok(policy)
        }
        _ => Ok(Policy::default()),
    }
}

#[derive(Debug, Serialize)]
pub struct PolicyUser {
    pub id: String,
    pub name: String,
    pub role: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub limits: Rule,
    pub defaults: Option<Choice>,
    pub device_name: String,
    /// Only filled in for the owner, who may edit it.
    pub policy: Option<Policy>,
    pub users: Vec<PolicyUser>,
}

#[tauri::command]
pub async fn agent_access(token: String, state: State<'_, AppState>) -> Result<Access, String> {
    let user = super::auth::get_current_user(token, state.clone()).await?;
    let policy = load(&state).await?;
    let owner = is_owner(&user.role);
    let users = if owner {
        sqlx::query("SELECT id, name, role FROM users ORDER BY name")
            .fetch_all(&state.db_pool)
            .await
            .map_err(|e| e.to_string())?
            .iter()
            .map(|r| PolicyUser { id: r.get("id"), name: r.get("name"), role: r.get("role") })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Access {
        limits: resolve(&policy, &user.id, &user.role),
        defaults: policy.defaults.clone(),
        device_name: std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "PC ini".into()),
        policy: owner.then_some(policy),
        users,
    })
}

#[tauri::command]
pub async fn agent_set_policy(token: String, policy: Policy, state: State<'_, AppState>) -> Result<(), String> {
    let user = super::auth::get_current_user(token, state.clone()).await?;
    if !is_owner(&user.role) {
        return Err("Hanya pemilik yang bisa mengubah kunci AI.".into());
    }
    let text = serde_json::to_string(&policy).map_err(|e| e.to_string())?;
    sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SETTING_KEY)
    .bind(text)
    .execute(&state.db_pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(values: &[&str]) -> Option<Vec<String>> {
        Some(values.iter().map(|v| v.to_string()).collect())
    }

    #[test]
    fn everyone_changes_data_unless_the_owner_locks_them_to_reading() {
        let mut policy = Policy::default();
        let staff = resolve(&policy, "s", "staff");
        assert!(permit(&staff, "claude", "", "low", "store").is_ok());
        assert_eq!(effective_mode(&staff), "store");
        // There is no mode with shell or file access any more.
        assert!(permit(&staff, "claude", "", "low", "full").is_err());

        policy.users.insert("s".into(), Rule { modes: list(&["read"]), ..Default::default() });
        let locked = resolve(&policy, "s", "staff");
        assert_eq!(effective_mode(&locked), "read");
        assert!(permit(&locked, "claude", "", "low", "store").is_err());
    }

    #[test]
    fn locks_saved_by_older_versions_still_make_sense() {
        let mut policy = Policy::default();
        // "plan" meant look-only: it must not turn into permission to change data.
        policy.users.insert("a".into(), Rule { modes: list(&["read", "plan"]), ..Default::default() });
        assert_eq!(effective_mode(&resolve(&policy, "a", "admin")), "read");
        assert_eq!(resolve(&policy, "a", "admin").modes, list(&["read"]));
        // "full" allowed changing data: it maps to "store" rather than locking the device to read-only.
        policy.users.insert("b".into(), Rule { modes: list(&["plan", "full"]), ..Default::default() });
        assert_eq!(effective_mode(&resolve(&policy, "b", "admin")), "store");
        assert_eq!(resolve(&policy, "b", "admin").modes, list(&["read", "store"]));
        // Device-level legacy "full" lock also maps to "store".
        let pc_full = Policy { device: Rule { modes: list(&["full"]), ..Default::default() }, ..Default::default() };
        assert_eq!(effective_mode(&resolve(&pc_full, "o", "owner")), "store");
        // Unknown modes still fall back to read-only.
        policy.users.insert("c".into(), Rule { modes: list(&["unknown"]), ..Default::default() });
        assert_eq!(resolve(&policy, "c", "admin").modes, list(&["read"]));
    }

    #[test]
    fn a_pc_lock_applies_to_everyone_including_the_owner() {
        let policy = Policy {
            device: Rule { models: list(&["claude:haiku"]), efforts: list(&["low"]), modes: list(&["read"]) },
            ..Default::default()
        };
        let owner = resolve(&policy, "o", "owner");
        assert!(permit(&owner, "claude", "haiku", "low", "read").is_ok());
        assert!(permit(&owner, "claude", "opus", "low", "read").is_err());
        assert!(permit(&owner, "claude", "haiku", "max", "read").is_err());
        assert!(permit(&owner, "claude", "haiku", "low", "store").is_err());
    }

    #[test]
    fn user_and_pc_locks_must_both_allow_it() {
        let mut policy = Policy {
            device: Rule { models: list(&["claude:haiku", "claude:sonnet"]), ..Default::default() },
            ..Default::default()
        };
        policy.users.insert("u".into(), Rule { models: list(&["claude:sonnet", "claude:opus"]), ..Default::default() });
        assert_eq!(resolve(&policy, "u", "admin").models, list(&["claude:sonnet"]));
    }
}
