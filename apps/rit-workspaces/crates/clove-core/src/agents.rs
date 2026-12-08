//! The coding agents clove's session reader knows about, and their session
//! sources. Upstream clove also installs its own skill/hook files into each
//! agent's config directory ("clove agents install") so a human's `clove`
//! CLI gets picked up automatically; Rithub never installs or references a
//! `clove` command, so that whole install/apply/status/doctor machinery
//! (skills, `CLAUDE.md`/`AGENTS.md` blocks, hooks, the OpenCode/Pi plugin
//! files, and clove's own self-update nagging) was cut when this file was
//! copied in -- see `UPSTREAM.md`. Only the registry `sessions/mod.rs`
//! needs (which agent made a session, for PR/checkpoint attribution) stays.

use crate::sessions::SessionSource;

/// One coding agent whose sessions clove's session reader can attribute.
pub struct Agent {
    /// Stable id: in the session index and `--json`.
    pub id: &'static str,
    pub label: &'static str,
    /// One character a listing can show beside its sessions.
    pub glyph: Option<&'static str>,
    pub sessions: Option<&'static SessionSource>,
}

/// Every coding agent clove's session reader knows. Add one here when a new
/// agent needs session attribution; see `sessions/mod.rs`.
pub static AGENTS: &[Agent] = &[
    Agent {
        id: "claude",
        label: "Claude Code",
        glyph: Some("✻"),
        sessions: Some(&crate::sessions::claude::SOURCE),
    },
    Agent {
        id: "codex",
        label: "Codex",
        glyph: Some("◎"),
        sessions: Some(&crate::sessions::codex::SOURCE),
    },
    Agent {
        id: "opencode",
        label: "OpenCode",
        glyph: None,
        sessions: None,
    },
    Agent {
        id: "pi",
        label: "pi",
        glyph: Some("π"),
        sessions: Some(&crate::sessions::pi::SOURCE),
    },
    Agent {
        id: "agy",
        label: "Antigravity",
        glyph: Some("▲"),
        sessions: Some(&crate::sessions::agy::SOURCE),
    },
];

pub fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}
