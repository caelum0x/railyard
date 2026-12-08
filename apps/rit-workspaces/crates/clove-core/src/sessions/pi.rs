//! pi: `<root>/sessions/<cwd as --a-b-c-->/<time>_<id>.jsonl`. The first
//! line, `session`, has the id and cwd; `message` lines a `message` with a
//! `role` (user, assistant, toolResult) and content blocks; `session_info`
//! the name the user gave it. pi records no git branch.

use super::conv::{self, Ev, Item, Reader};
use super::{Ctx, Facts, LogFile, Resume, Scan, SessionSource, parse_time};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub const SOURCE: SessionSource = SessionSource {
    id: "pi",
    bin: "pi",
    root,
    logs,
    scan: Scan::Lines { start, line },
    titles: None,
    conversation: Some(Reader { relevant, parse }),
    transcript: None,
    resume: Some(resume),
    live: None,
    procs: &["pi"],
};

fn root(home: &Path) -> PathBuf {
    std::env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".pi/agent"))
}

fn logs(root: &Path, since: u64) -> Vec<LogFile> {
    let mut out = vec![];
    for d in super::dirs_in(&root.join("sessions")) {
        super::files_in(&d, ".jsonl", since, &mut out);
    }
    out
}

fn start(path: &Path) -> Facts {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    Facts {
        id: stem.rsplit('_').next().unwrap_or(&stem).to_string(),
        ..Default::default()
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow, default)]
    ty: Option<Cow<'a, str>>,
    #[serde(default)]
    id: Option<String>,
    #[serde(borrow, default)]
    cwd: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(default)]
    name: Option<String>,
    #[serde(borrow, default)]
    message: Option<Msg<'a>>,
}

#[derive(Deserialize)]
struct Msg<'a> {
    #[serde(borrow, default)]
    role: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    content: Option<&'a RawValue>,
    #[serde(rename = "toolCallId", default)]
    tool_call_id: Option<String>,
    #[serde(rename = "isError", default)]
    is_error: bool,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type", borrow, default)]
    ty: Cow<'a, str>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(borrow, default)]
    arguments: Option<&'a RawValue>,
}

fn blocks<'a>(c: Option<&'a RawValue>) -> Vec<Block<'a>> {
    let Some(c) = c else { return vec![] };
    if let Ok(s) = serde_json::from_str::<String>(c.get()) {
        return vec![Block {
            ty: "text".into(),
            text: Some(s),
            thinking: None,
            id: None,
            name: None,
            arguments: None,
        }];
    }
    serde_json::from_str(c.get()).unwrap_or_default()
}

fn text(bs: &[Block]) -> String {
    bs.iter()
        .filter(|b| b.ty == "text")
        .filter_map(|b| b.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
}

fn line(f: &mut Facts, ctx: &Ctx, raw: &[u8]) {
    let Ok(l) = serde_json::from_slice::<Line>(raw) else {
        return;
    };
    let at = l.timestamp.as_deref().map_or(0, parse_time);
    f.seen(at);
    match l.ty.as_deref() {
        Some("session") => {
            if let Some(id) = l.id {
                f.id = id;
            }
            if let Some(cw) = &l.cwd {
                f.in_dir(cw, None);
            }
        }
        Some("session_info") => {
            if let Some(n) = &l.name {
                f.set_title(n, true);
            }
        }
        Some("message") => {
            let Some(m) = l.message else { return };
            // Every line counts for the session's own cwd.
            if let Some(cw) = f.cwd.clone() {
                f.in_dir(&cw, None);
            }
            let bs = blocks(m.content);
            match m.role.as_deref() {
                Some("user") => f.prompt(&text(&bs)),
                Some("assistant") => {
                    for b in bs.iter().filter(|b| b.ty == "toolCall") {
                        if let (Some(id), Some(a)) = (&b.id, b.arguments) {
                            f.tool_input(ctx, id, a.get(), at);
                        }
                    }
                }
                Some("toolResult") => {
                    if let (Some(id), Some(c)) = (&m.tool_call_id, m.content) {
                        f.tool_result(ctx, id, c.get());
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// `pi --session <log>` in the folder it ran in.
fn resume(f: &Facts, log: &Path) -> Option<Resume> {
    Some(Resume {
        session: f.id.clone(),
        program: "pi".into(),
        args: vec!["--session".into(), log.to_string_lossy().to_string()],
        cwd: PathBuf::from(f.cwd.as_ref()?),
    })
}

fn relevant(l: &[u8]) -> bool {
    conv::has(l, b"\"type\":\"message\"") || conv::has(l, b"\"type\":\"compaction\"")
}

fn parse(raw: &[u8]) -> Vec<Ev> {
    let Ok(l) = serde_json::from_slice::<Line>(raw) else {
        return vec![];
    };
    let at = l.timestamp.as_deref().map_or(0, parse_time);
    if l.ty.as_deref() == Some("compaction") {
        return vec![Ev::Item(Item::Note {
            text: "conversation compacted".into(),
            at,
        })];
    }
    let Some(m) = l.message else { return vec![] };
    let bs = blocks(m.content);
    let mut out = vec![];
    match m.role.as_deref() {
        Some("user") => {
            let t = text(&bs);
            if !t.trim().is_empty() {
                out.push(Ev::Item(Item::User { text: t, at }));
            }
        }
        Some("assistant") => {
            for b in bs {
                match b.ty.as_ref() {
                    "text" if b.text.as_deref().is_some_and(|t| !t.trim().is_empty()) => {
                        out.push(Ev::Item(Item::Assistant {
                            text: b.text.unwrap_or_default(),
                            at,
                        }))
                    }
                    "thinking" if b.thinking.as_deref().is_some_and(|t| !t.trim().is_empty()) => {
                        out.push(Ev::Item(Item::Thinking {
                            text: conv::clip(&b.thinking.unwrap_or_default(), 4000),
                            at,
                        }))
                    }
                    "toolCall" => out.push(Ev::Item(conv::tool_item(
                        b.id.as_deref().unwrap_or_default(),
                        b.name.as_deref().unwrap_or("tool"),
                        b.arguments.map(|a| a.get()).unwrap_or("{}"),
                        at,
                    ))),
                    _ => {}
                }
            }
        }
        Some("toolResult") => out.push(Ev::Result {
            id: m.tool_call_id.unwrap_or_default(),
            text: text(&bs),
            error: m.is_error,
            agent: None,
        }),
        _ => {}
    }
    out
}
