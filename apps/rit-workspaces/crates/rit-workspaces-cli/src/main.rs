//! `rit-workspace`: the binary a Rithub CI workflow step or `rit clone`/
//! `rit push` (`packages/rithub-cli`) runs to get an instant workspace
//! instead of a `git clone` + dependency install. Every subcommand prints
//! one JSON object to stdout and exits non-zero with `{"ok":false,...}` on
//! error -- never partial output, never a human-only message on its own.
//!
//! This is Rithub's own tool, built from clove-core calls made directly in
//! this process (see `rit-workspaces-core`), not a wrapper that shells out
//! to clove's own CLI -- that CLI was never copied into this product.

use anyhow::{Context, Result, bail};
use rit_workspaces_core::{Repo, Timeline};
use serde_json::json;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(value) => {
            println!("{value}");
        }
        Err(e) => {
            let out = json!({"ok": false, "error": e.to_string()});
            eprintln!("{out}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<String> {
    let (cmd, rest) = args.split_first().context(usage())?;
    let checkout: PathBuf = rest.first().context(usage())?.into();
    let repo = Repo::open(&checkout)?;
    let timeline = Timeline::new();

    let data = match cmd.as_str() {
        "ensure-golden" => {
            let meta = repo.ensure_golden(&timeline)?;
            json!({"golden": meta})
        }
        "refresh" => {
            let meta = repo.refresh_on_push(&timeline)?;
            json!({"golden": meta})
        }
        "ready" => {
            let branch = rest.get(1).context("ready <checkout> <branch> [--base <ref>]")?;
            let base = flag_value(rest, "--base");
            let ws = if let Some(base) = base {
                repo.ready_detached(base, &timeline)?
            } else {
                repo.ready(branch, &timeline)?
            };
            json!({"workspace": ws})
        }
        "checkpoint" => {
            let name = rest.get(1).context("checkpoint <checkout> <name> [--label <label>]")?;
            let label = flag_value(rest, "--label");
            let info = repo.checkpoint(name, label, &timeline)?;
            json!({"checkpoint": info})
        }
        "rewind" => {
            let name = rest.get(1).context("rewind <checkout> <name> [--checkpoint <id>]")?;
            let id = flag_value(rest, "--checkpoint");
            let rewound = repo.rewind(name, id, &timeline)?;
            json!({"rewound": rewound})
        }
        "trash" => {
            let name = rest.get(1).context("trash <checkout> <name>")?;
            repo.trash(name, &timeline)?;
            json!({"trashed": name})
        }
        "restore" => {
            let query = rest.get(1).context("restore <checkout> <query> [--as <name>]")?;
            let as_name = flag_value(rest, "--as");
            let restored = repo.restore(query, as_name, &timeline)?;
            json!({"restored": restored})
        }
        "du" => {
            let usage = repo.disk_usage();
            json!({"usage": usage})
        }
        "list" => {
            let clones = repo.list()?;
            json!({"clones": clones})
        }
        other => bail!("unknown command `{other}`\n{}", usage()),
    };

    let out = json!({
        "ok": true,
        "data": data,
        "wall_ms": timeline.elapsed_ms(),
        "events": timeline.events(),
    });
    Ok(out.to_string())
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn usage() -> &'static str {
    "usage: rit-workspace <ensure-golden|refresh|ready|checkpoint|rewind|trash|restore|du|list> <checkout> [args...]"
}
