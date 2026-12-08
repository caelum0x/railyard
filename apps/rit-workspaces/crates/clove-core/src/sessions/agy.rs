//! Antigravity CLI (`agy`): conversations are SQLite databases of protobuf
//! steps, which clove doesn't decode. Its `conversation_summaries.db` lists
//! each conversation's id, title, workspace folders and last change (read
//! with the `sqlite3` command, read only), and agy writes a readable copy of
//! each conversation to `brain/<id>/.system_generated/logs/transcript_full.jsonl`:
//! one step per line, `USER_INPUT`, `PLANNER_RESPONSE` (text, thinking,
//! tool calls without ids) and `GENERIC` (a tool's output, in call order).
//! agy records no git branch.

use super::conv::{self, Ev, Item, Reader};
use super::{Ctx, Facts, LogFile, Resume, Scan, SessionSource, parse_time};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const SOURCE: SessionSource = SessionSource {
    id: "agy",
    bin: "agy",
    root,
    logs,
    scan: Scan::Whole(read),
    titles: None,
    conversation: Some(Reader { relevant, parse }),
    transcript: Some(transcript),
    resume: Some(resume),
    live: None,
    procs: &["agy"],
};

const DB: &str = "conversation_summaries.db";

fn root(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli")
}

/// The summaries database; its WAL (while agy runs) counts toward its size and age.
fn logs(root: &Path, since: u64) -> Vec<LogFile> {
    let db = root.join(DB);
    let Ok(m) = std::fs::metadata(&db) else {
        return vec![];
    };
    let wal = std::fs::metadata(root.join(format!("{DB}-wal"))).ok();
    let mtime = super::mtime_of(&m).max(wal.as_ref().map_or(0, super::mtime_of));
    if mtime < since {
        return vec![];
    }
    vec![LogFile {
        path: db,
        size: m.len() + wal.map_or(0, |w| w.len()),
        mtime,
    }]
}

#[derive(Deserialize)]
struct Row {
    conversation_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    workspace_uris: String,
    #[serde(default)]
    last_modified_time: String,
    #[serde(default)]
    last_user_input_time: String,
    #[serde(default)]
    parent_conversation_id: String,
    #[serde(default)]
    step_count: u32,
}

fn read(path: &Path, _ctx: &Ctx) -> Vec<Facts> {
    let Some(sqlite) = crate::util::which("sqlite3") else {
        return vec![];
    };
    let uri = format!("file:{}?mode=ro", path.display());
    let out = std::process::Command::new(sqlite)
        .args(["-readonly", "-json", &uri])
        .arg(
            "select conversation_id, title, preview, workspace_uris, last_modified_time, \
             last_user_input_time, parent_conversation_id, step_count from conversation_summaries",
        )
        .output();
    let Ok(out) = out else { return vec![] };
    rows(&String::from_utf8_lossy(&out.stdout))
}

/// Facts from `sqlite3 -json` rows.
fn rows(json: &str) -> Vec<Facts> {
    let rows: Vec<Row> = serde_json::from_str(json.trim()).unwrap_or_default();
    rows.into_iter()
        .map(|r| {
            let mut f = Facts {
                id: r.conversation_id,
                parent: Some(r.parent_conversation_id).filter(|p| !p.is_empty()),
                ..Default::default()
            };
            f.set_title(&r.title, false);
            f.prompt(&r.preview);
            f.prompts = r.step_count.min(f.prompts.max(1));
            f.seen(parse_time(&r.last_user_input_time));
            f.seen(parse_time(&r.last_modified_time));
            let dirs: Vec<String> = serde_json::from_str(&r.workspace_uris).unwrap_or_default();
            for d in dirs {
                let d = d.strip_prefix("file://").unwrap_or(&d);
                f.in_dir(d, None);
            }
            f
        })
        .collect()
}

/// `agy --conversation <id>` in its workspace folder.
fn resume(f: &Facts, _log: &Path) -> Option<Resume> {
    Some(Resume {
        session: f.id.clone(),
        program: "agy".into(),
        args: vec!["--conversation".into(), f.id.clone()],
        cwd: PathBuf::from(f.cwd.as_ref()?),
    })
}

fn transcript(log: &Path, id: &str) -> PathBuf {
    log.parent()
        .unwrap_or(log)
        .join("brain")
        .join(id)
        .join(".system_generated/logs/transcript_full.jsonl")
}

fn relevant(l: &[u8]) -> bool {
    conv::has(l, b"\"type\":\"USER_INPUT\"")
        || conv::has(l, b"\"type\":\"PLANNER_RESPONSE\"")
        || conv::has(l, b"\"type\":\"GENERIC\"")
}

#[derive(Deserialize)]
struct Step {
    #[serde(rename = "type", default)]
    ty: String,
    #[serde(default)]
    step_index: u64,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    tool_calls: Vec<Call>,
}

#[derive(Deserialize)]
struct Call {
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: serde_json::Value,
}

/// The text between `<tag>` and `</tag>`, else all of it.
fn inside(s: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    match (s.find(&open), s.find(&close)) {
        (Some(a), Some(b)) if b > a => s[a + open.len()..b].trim().to_string(),
        _ => s.trim().to_string(),
    }
}

fn parse(raw: &[u8]) -> Vec<Ev> {
    let Ok(st) = serde_json::from_slice::<Step>(raw) else {
        return vec![];
    };
    let at = parse_time(&st.created_at);
    let mut out = vec![];
    match st.ty.as_str() {
        "USER_INPUT" => {
            let t = inside(st.content.as_deref().unwrap_or_default(), "USER_REQUEST");
            if !t.is_empty() {
                out.push(Ev::Item(Item::User { text: t, at }));
            }
        }
        "PLANNER_RESPONSE" => {
            if let Some(t) = st.thinking.filter(|t| !t.trim().is_empty()) {
                out.push(Ev::Item(Item::Thinking {
                    text: conv::clip(&t, 4000),
                    at,
                }));
            }
            if let Some(t) = st.content.filter(|t| !t.trim().is_empty()) {
                out.push(Ev::Item(Item::Assistant { text: t, at }));
            }
            for (i, c) in st.tool_calls.iter().enumerate() {
                out.push(Ev::Item(conv::tool_item(
                    &format!("step-{}-{i}", st.step_index),
                    &c.name,
                    &c.args.to_string(),
                    at,
                )));
            }
        }
        "GENERIC" => {
            // Drop the "Created At:"/"Completed At:" header.
            let body: Vec<&str> = st
                .content
                .as_deref()
                .unwrap_or_default()
                .lines()
                .skip_while(|l| l.starts_with("Created At:") || l.starts_with("Completed At:"))
                .collect();
            out.push(Ev::Result {
                id: String::new(),
                text: body.join("\n"),
                error: false,
                agent: None,
            });
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn rows_become_facts() {
        let json = r#"[{"conversation_id":"c1","title":"Fix the parser","preview":"fix it",
            "workspace_uris":"[\"file:///w/repo.clove/feat-a/repo\"]",
            "last_modified_time":"2026-11-22 15:40:34.5+00:00","last_user_input_time":"0001-01-01 00:00:00+00:00",
            "parent_conversation_id":"","step_count":12}]"#;
        let f = super::rows(json);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "c1");
        assert_eq!(f[0].title.as_deref(), Some("Fix the parser"));
        assert_eq!(f[0].cwd.as_deref(), Some("/w/repo.clove/feat-a/repo"));
        assert!(f[0].last_at > 0);
        assert_eq!(f[0].parent, None);
    }

    #[test]
    fn transcripts_read_with_results_in_call_order() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join(super::DB);
        let path = super::transcript(&log, "c1");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines = [
            r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-11-27T11:00:00Z","content":"<USER_REQUEST>\nfix it\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-11-27T11:00:01Z","content":"Looking.","thinking":"hm","tool_calls":[{"name":"run_command","args":{"CommandLine":"ls"}},{"name":"view_file","args":{"path":"/w/a.rs"}}]}"#,
            r#"{"step_index":2,"type":"GENERIC","created_at":"2026-11-27T11:00:02Z","content":"Created At: x\nCompleted At: y\na.rs"}"#,
            r#"{"step_index":3,"type":"GENERIC","created_at":"2026-11-27T11:00:03Z","content":"fn main() {}"}"#,
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let tr = super::conv::Transcript::with(&path, super::SOURCE.conversation.unwrap()).unwrap();
        let p = tr.page(None, 10).unwrap();
        assert_eq!(p.items.len(), 5, "{:#?}", p.items);
        assert!(matches!(&p.items[0], super::Item::User { text, .. } if text == "fix it"));
        assert!(matches!(&p.items[3], super::Item::Tool { result: Some(r), .. } if r == "a.rs"));
        assert!(
            matches!(&p.items[4], super::Item::Tool { input, result: Some(r), .. } if input == "/w/a.rs" && r == "fn main() {}")
        );
    }
}
