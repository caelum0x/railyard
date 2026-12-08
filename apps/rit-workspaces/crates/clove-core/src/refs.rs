//! The repo's branches, remote branches and tags, for pickers and completion.

use crate::git;
use crate::repo::Clove;
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitRef {
    /// Short name: `feat/x`, `origin/feat/x`, `v1.2`.
    pub name: String,
    pub kind: RefKind,
    /// Committer date, Unix seconds.
    pub date: u64,
    pub subject: String,
}

impl Clove {
    /// Refs newest first, at most `limit`. Skips `origin/HEAD` and a remote
    /// ref with no branch part.
    pub fn refs(&self, limit: Option<usize>) -> Result<Vec<GitRef>> {
        let count = limit.map(|n| format!("--count={n}"));
        let mut args = vec!["for-each-ref", "--sort=-committerdate"];
        args.extend(count.as_deref());
        args.extend([
            "--format=%(refname)\t%(committerdate:unix)\t%(subject)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ]);
        Ok(parse_refs(&git::out(&self.root, &args)?))
    }
}

/// `for-each-ref` lines: `<refname>\t<unix date>\t<subject>`.
pub fn parse_refs(out: &str) -> Vec<GitRef> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            let full = it.next()?;
            let date = it.next().and_then(|d| d.parse().ok()).unwrap_or(0);
            let subject = it.next().unwrap_or("").to_string();
            let (kind, name) = if let Some(n) = full.strip_prefix("refs/heads/") {
                (RefKind::Local, n)
            } else if let Some(n) = full.strip_prefix("refs/remotes/") {
                if n.ends_with("/HEAD") || !n.contains('/') {
                    return None;
                }
                (RefKind::Remote, n)
            } else {
                (RefKind::Tag, full.strip_prefix("refs/tags/")?)
            };
            Some(GitRef {
                name: name.to_string(),
                kind,
                date,
                subject,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_refs() {
        let r = parse_refs(
            "refs/heads/main\t100\tfirst\trest\n\
             refs/remotes/origin/HEAD\t1\t\n\
             refs/remotes/origin/feat/x\t90\tx\n\
             refs/tags/v1\t80\t\n\
             refs/remotes/origin\t70\t\n\
             refs/notes/commits\t60\t\n",
        );
        let short: Vec<(&str, RefKind)> = r.iter().map(|g| (g.name.as_str(), g.kind)).collect();
        assert_eq!(
            short,
            [
                ("main", RefKind::Local),
                ("origin/feat/x", RefKind::Remote),
                ("v1", RefKind::Tag),
            ]
        );
        assert_eq!((r[0].date, r[0].subject.as_str()), (100, "first\trest"));
        assert_eq!(serde_json::to_value(r[1].kind).unwrap(), "remote");
    }
}
