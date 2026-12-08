//! Codex: `<root>/sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl`. The first
//! line, `session_meta`, has the id, cwd and git branch; `turn_context`
//! lines the cwd of later turns; `response_item` lines the messages and
//! tool calls. Titles live in `<root>/session_index.jsonl`.

use super::conv::{self, Ev, Item, Reader};
use super::{Ctx, Facts, LogFile, Resume, Scan, SessionSource, parse_time};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const SOURCE: SessionSource = SessionSource {
    id: "codex",
    bin: "codex",
    root,
    logs,
    scan: Scan::Lines { start, line },
    titles: Some(titles),
    conversation: Some(Reader { relevant, parse }),
    transcript: None,
    resume: Some(resume),
    live: None,
    procs: &["codex"],
};

fn root(home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
}

fn logs(root: &Path, since: u64) -> Vec<LogFile> {
    let mut out = vec![];
    for y in super::dirs_in(&root.join("sessions")) {
        for m in super::dirs_in(&y) {
            for d in super::dirs_in(&m) {
                super::files_in(&d, ".jsonl", since, &mut out);
            }
        }
    }
    out
}

fn start(path: &Path) -> Facts {
    // rollout-2026-09-24T14-53-21-<uuid>.jsonl: the id is the last 36 chars.
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let id = stem
        .get(stem.len().saturating_sub(36)..)
        .unwrap_or(&stem)
        .to_string();
    Facts {
        id,
        ..Default::default()
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow, default)]
    ty: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct Payload<'a> {
    #[serde(rename = "type", borrow, default)]
    ty: Option<Cow<'a, str>>,
    #[serde(default)]
    id: Option<String>,
    #[serde(borrow, default)]
    cwd: Option<Cow<'a, str>>,
    #[serde(default)]
    git: Option<Git>,
    #[serde(borrow, default)]
    role: Option<Cow<'a, str>>,
    #[serde(default)]
    content: Option<Vec<Part>>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(borrow, default)]
    arguments: Option<&'a RawValue>,
    #[serde(borrow, default)]
    input: Option<&'a RawValue>,
    #[serde(borrow, default)]
    output: Option<&'a RawValue>,
    #[serde(default)]
    summary: Option<Vec<Part>>,
}

#[derive(Deserialize)]
struct Git {
    branch: Option<String>,
}

#[derive(Deserialize)]
struct Part {
    #[serde(default)]
    text: Option<String>,
}

fn text_of(parts: &Option<Vec<Part>>) -> String {
    parts
        .iter()
        .flatten()
        .filter_map(|p| p.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Context Codex adds as user messages: not prompts.
fn is_context(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with('<') || t.starts_with("# AGENTS.md")
}

fn line(f: &mut Facts, ctx: &Ctx, raw: &[u8]) {
    let Ok(l) = serde_json::from_slice::<Line>(raw) else {
        return;
    };
    let at = l.timestamp.as_deref().map_or(0, parse_time);
    f.seen(at);
    let Some(p) = l
        .payload
        .and_then(|p| serde_json::from_str::<Payload>(p.get()).ok())
    else {
        return;
    };
    match (l.ty.as_deref(), p.ty.as_deref()) {
        (Some("session_meta"), _) => {
            if let Some(id) = p.id.clone() {
                f.id = id;
            }
            if let Some(cw) = &p.cwd {
                let branch = p.git.as_ref().and_then(|g| g.branch.clone());
                f.in_dir(cw, branch.as_deref());
            }
        }
        (Some("turn_context"), _) => {
            if let Some(cw) = &p.cwd {
                // The branch of the session's first cwd holds for later turns there.
                let branch = f
                    .branches
                    .keys()
                    .find_map(|k| k.strip_prefix(&format!("{cw}\t")).map(str::to_string));
                f.in_dir(cw, branch.as_deref());
            }
        }
        (Some("response_item"), Some("message")) if p.role.as_deref() == Some("user") => {
            let t = text_of(&p.content);
            if !is_context(&t) {
                f.prompt(&t);
            }
        }
        (Some("response_item"), Some("function_call" | "custom_tool_call")) => {
            let input = p.arguments.or(p.input).map(|r| r.get()).unwrap_or_default();
            f.tool_input(ctx, p.call_id.as_deref().unwrap_or_default(), input, at);
        }
        (Some("response_item"), Some("function_call_output" | "custom_tool_call_output")) => {
            if let (Some(id), Some(o)) = (&p.call_id, p.output) {
                f.tool_result(ctx, id, o.get());
            }
        }
        _ => {}
    }
}

/// The command in Codex's JS exec code: `tools.exec_command({cmd:"..."})`.
fn js_cmd(code: &str) -> Option<String> {
    let at = code.find("cmd:")? + 4;
    let rest = code[at..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    // The literal ends at the first unescaped quote.
    let mut esc = false;
    let end = rest[1..].char_indices().find_map(|(i, c)| {
        let done = c == '"' && !esc;
        esc = c == '\\' && !esc;
        done.then_some(i + 2)
    })?;
    serde_json::from_str(&rest[..end]).ok()
}

fn titles(root: &Path) -> HashMap<String, String> {
    #[derive(Deserialize)]
    struct T {
        id: String,
        thread_name: Option<String>,
    }
    std::fs::read_to_string(root.join("session_index.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<T>(l).ok())
        .filter_map(|t| Some((t.id, t.thread_name.filter(|n| !n.trim().is_empty())?)))
        .collect()
}

/// `codex resume <id>` in the folder it started in.
fn resume(f: &Facts, _log: &Path) -> Option<Resume> {
    Some(Resume {
        session: f.id.clone(),
        program: "codex".into(),
        args: vec!["resume".into(), f.id.clone()],
        cwd: PathBuf::from(f.cwd.as_ref()?),
    })
}

fn relevant(l: &[u8]) -> bool {
    conv::has(l, b"\"type\":\"response_item\"")
}

fn parse(raw: &[u8]) -> Vec<Ev> {
    let Ok(l) = serde_json::from_slice::<Line>(raw) else {
        return vec![];
    };
    let at = l.timestamp.as_deref().map_or(0, parse_time);
    let Some(p) = l
        .payload
        .and_then(|p| serde_json::from_str::<Payload>(p.get()).ok())
    else {
        return vec![];
    };
    let item = |i| vec![Ev::Item(i)];
    match p.ty.as_deref() {
        Some("message") => {
            let text = text_of(&p.content);
            match p.role.as_deref() {
                Some("user") if !is_context(&text) && !text.trim().is_empty() => {
                    item(Item::User { text, at })
                }
                Some("assistant") if !text.trim().is_empty() => item(Item::Assistant { text, at }),
                _ => vec![],
            }
        }
        Some("reasoning") => {
            let text = text_of(&p.summary);
            if text.trim().is_empty() {
                vec![]
            } else {
                item(Item::Thinking {
                    text: conv::clip(&text, 4000),
                    at,
                })
            }
        }
        Some("function_call" | "custom_tool_call") => {
            // function_call arguments are JSON inside a JSON string; custom
            // calls carry code as a string.
            let input = match (p.arguments, p.input) {
                (Some(a), _) => {
                    serde_json::from_str::<String>(a.get()).unwrap_or_else(|_| a.get().to_string())
                }
                (None, Some(i)) => {
                    let code = serde_json::from_str::<String>(i.get()).unwrap_or_default();
                    match js_cmd(&code) {
                        Some(cmd) => serde_json::json!({ "cmd": cmd }).to_string(),
                        None => i.get().to_string(),
                    }
                }
                _ => "{}".into(),
            };
            item(conv::tool_item(
                p.call_id.as_deref().unwrap_or_default(),
                p.name.as_deref().unwrap_or("tool"),
                &input,
                at,
            ))
        }
        Some("function_call_output" | "custom_tool_call_output") => vec![Ev::Result {
            id: p.call_id.unwrap_or_default(),
            text: p.output.map(|o| conv::result_text(o.get())).unwrap_or_default(),
            error: false,
            agent: None,
        }],
        _ => vec![],
    }
}
