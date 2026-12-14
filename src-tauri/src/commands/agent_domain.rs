//! The words the agent workspace uses for itself (overhaul plan, section 5.3).
//! The serialized names are what saved chats and the UI already hold, so they must not change.

// Workspace kind, mode, state and events are wired in by the provider adapters and the session
// registry (Phases 2 and 5).
#![allow(dead_code)]

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Claude,
    Codex,
    Agy,
}

/// What a provider can do through the transport Kivo uses today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Two chats may be answering at once. Antigravity has one global MCP entry, so it may not.
    pub concurrent_runs: bool,
    /// Attached text copies of documents are read by the assistant through a shell-free file tool.
    /// Codex has none here, so it is handed the text in the message instead.
    pub reads_attached_files: bool,
}

impl ProviderId {
    pub const ALL: [ProviderId; 3] = [Self::Claude, Self::Codex, Self::Agy];

    pub fn parse(id: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|p| p.id() == id).ok_or_else(|| format!("Asisten tidak dikenal: {}", id))
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }

    pub fn login_args(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["auth", "login"],
            Self::Codex | Self::Agy => &["login"],
        }
    }

    pub fn capabilities(self) -> Capabilities {
        // Every provider gets its own per-session MCP config, so all of them can run concurrently.
        Capabilities { concurrent_runs: true, reads_attached_files: self != Self::Codex }
    }
}

/// The store assistant is locked to Kivo's own tools; a developer project is not. They never share a policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceKind {
    BusinessAssistant,
    DeveloperProject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InteractionMode {
    Chat,
    Terminal,
}

/// Lifecycle of one session (plan section 4.3). Today only "running or not" is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Created,
    Starting,
    Ready,
    RunningTurn,
    WaitingForApproval,
    WaitingForInput,
    HandoffToTerminal,
    TerminalAttached,
    Interrupting,
    Stopping,
    Stopped,
    Completed,
    Failed,
    Disconnected,
    Recoverable,
    Archived,
}

/// One thing a provider said, in the same words whichever provider it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    /// The provider's own conversation id, used to resume it.
    Conversation { id: String },
    Text { delta: String },
    Tool { id: String, name: String, detail: String, status: ToolStatus },
    /// Size of the provider's conversation in tokens.
    Usage { context_tokens: u64 },
    Commands { names: Vec<String> },
    Failed { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolStatus {
    Running,
    Done,
    Error,
    /// The owner refused the change.
    Denied,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_names_are_the_ones_already_saved() {
        for p in ProviderId::ALL {
            assert_eq!(ProviderId::parse(p.id()), Ok(p));
            assert_eq!(serde_json::to_value(p).unwrap(), json!(p.id()));
        }
        assert!(ProviderId::parse("Claude").is_err());
    }

    #[test]
    fn all_providers_support_concurrent_runs() {
        assert!(ProviderId::ALL.into_iter().all(|p| p.capabilities().concurrent_runs));
    }

    #[test]
    fn states_and_events_have_stable_names() {
        assert_eq!(serde_json::to_value(SessionState::WaitingForApproval).unwrap(), json!("waiting_for_approval"));
        assert_eq!(serde_json::to_value(WorkspaceKind::BusinessAssistant).unwrap(), json!("businessAssistant"));
        let tool = AgentEvent::Tool { id: "1".into(), name: "x".into(), detail: String::new(), status: ToolStatus::Done };
        assert_eq!(serde_json::to_value(tool).unwrap(), json!({ "type": "tool", "id": "1", "name": "x", "detail": "", "status": "done" }));
    }
}
