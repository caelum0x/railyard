//! Refusals a caller acts on (offer `--force`, name who holds a clone) rather
//! than only shows. Each one travels inside `anyhow::Error`, under any context
//! added on the way up; [`Refusal::of`] finds it.

use crate::backend::VolumeUser;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A volume can't be unmounted while these processes use it. Empty when
    /// lsof named nobody.
    Busy { users: Vec<VolumeUser> },
    /// Renaming `clone` would move its folder from under these processes.
    InUse { clone: String, users: Vec<String> },
    /// A golden image build stopped on request; the current image is untouched.
    Cancelled { why: String },
}

impl Refusal {
    pub fn of(e: &anyhow::Error) -> Option<&Refusal> {
        e.downcast_ref::<Refusal>()
            .or_else(|| e.chain().find_map(|c| c.downcast_ref::<Refusal>()))
    }

    /// A stable name for frontends to match on: `busy`, `in_use`.
    pub fn kind(&self) -> &'static str {
        match self {
            Refusal::Busy { .. } => "busy",
            Refusal::InUse { .. } => "in_use",
            Refusal::Cancelled { .. } => "cancelled",
        }
    }

    /// Who holds it, as people read it: `zsh (pid 12)` for a busy volume.
    pub fn users(&self) -> Vec<String> {
        match self {
            Refusal::Busy { users } => users
                .iter()
                .map(|u| format!("{} (pid {})", u.command, u.pid))
                .collect(),
            Refusal::InUse { users, .. } => users.clone(),
            Refusal::Cancelled { .. } => vec![],
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Busy { users } if users.is_empty() => write!(
                f,
                "the volume is busy: a shell, editor or dev server is using it; close it or pass --force"
            ),
            Refusal::Busy { .. } => write!(
                f,
                "the volume is busy: {}; close it or pass --force",
                self.users().join(", ")
            ),
            Refusal::InUse { clone, users } => write!(
                f,
                "`{clone}` is in use by {}: renaming moves its folder, so they would lose their \
                 working directory; close them, or pass --force",
                users.join(", ")
            ),
            Refusal::Cancelled { why } => f.write_str(why),
        }
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    fn user(command: &str, pid: i32) -> VolumeUser {
        VolumeUser {
            pid,
            command: command.into(),
            ports: vec![],
        }
    }

    #[test]
    fn busy_reads_as_before() {
        let busy = Refusal::Busy {
            users: vec![user("zsh", 12), user("node", 40)],
        };
        assert_eq!(
            busy.to_string(),
            "the volume is busy: zsh (pid 12), node (pid 40); close it or pass --force"
        );
        assert_eq!(busy.users(), ["zsh (pid 12)", "node (pid 40)"]);
        assert_eq!(
            Refusal::Busy { users: vec![] }.to_string(),
            "the volume is busy: a shell, editor or dev server is using it; close it or pass --force"
        );
    }

    #[test]
    fn in_use_reads_as_before() {
        let r = Refusal::InUse {
            clone: "feat".into(),
            users: vec!["node (vite)".into(), "zsh".into()],
        };
        assert_eq!(
            r.to_string(),
            "`feat` is in use by node (vite), zsh: renaming moves its folder, so they would lose \
             their working directory; close them, or pass --force"
        );
        assert_eq!(r.kind(), "in_use");
    }

    #[test]
    fn found_under_any_context() {
        let busy = Refusal::Busy {
            users: vec![user("zsh", 12)],
        };
        // As an error, and as context over a tool's own error (diskutil).
        let as_error: anyhow::Result<()> = Err(anyhow::Error::new(busy.clone()));
        let e = as_error.context("unmount").context("rewind").unwrap_err();
        assert_eq!(Refusal::of(&e), Some(&busy));
        assert!(format!("{e:#}").starts_with("rewind: unmount: the volume is busy: zsh (pid 12)"));
        let tool: anyhow::Result<()> = Err(anyhow::anyhow!("Resource busy"));
        let e = tool.context(busy.clone()).context("rewind").unwrap_err();
        assert_eq!(Refusal::of(&e), Some(&busy));
        assert_eq!(Refusal::of(&anyhow::anyhow!("no such checkpoint")), None);
    }
}
