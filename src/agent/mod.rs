//! Agents: which one is running in a pane, what it is doing, and what it
//! asked for.

pub mod answers;
pub mod awareness;
pub mod board;
#[cfg(unix)]
pub mod budget;
pub mod claude_addon;
pub mod claude_launch;
#[cfg(unix)]
pub mod codex;
pub mod command;
pub mod connections;
pub mod detect;
pub mod grants;
pub mod hooks;
pub mod inbox;
pub(crate) mod lessons;
pub mod memory;
#[cfg(unix)]
pub mod memory_peer;
#[cfg(unix)]
mod encrypted;
pub mod profile;
pub mod relevance;
pub mod persistence;
pub mod sessions;
pub mod osc;
pub mod program_status;
pub mod status;
mod suggestions;
#[cfg(unix)]
pub(crate) mod storage;
#[cfg(unix)]
pub mod tap;
pub mod teams;
pub mod usage;

/// Integrations that report structured sessions, permissions and usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn named(program: &str) -> Option<Self> {
        match program {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

/// Session IDs become one unquoted argument when a tab reopens.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Agents Ridge recognises by default (the executable, or the script an
/// interpreter runs).
pub const DEFAULT_AGENTS: &[&str] =
    &["claude", "codex", "opencode", "gemini", "aider", "amp", "cursor-agent", "goose", "crush"];
