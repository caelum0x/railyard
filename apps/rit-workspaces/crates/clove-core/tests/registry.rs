//! The registries (agents, "open with" apps) against what lives outside
//! Rust: the app's icons and its copy of the lists, and the docs.
//! `CLOVE_BLESS=1 cargo test -p clove-core --test registry` regenerates the
//! app's copy.

use clove_core::agents::AGENTS;
use clove_core::open_with::APPS;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

const APP_REGISTRY: &str = "apps/desktop/src/lib/registry.json";

fn app_registry() -> String {
    let agents: Vec<_> = AGENTS
        .iter()
        .map(|a| serde_json::json!({ "id": a.id, "label": a.label, "icon": a.icon }))
        .collect();
    let v = serde_json::json!({ "agents": agents, "apps": APPS });
    serde_json::to_string_pretty(&v).unwrap() + "\n"
}

#[test]
fn the_apps_copy_of_the_registries_is_current() {
    let want = app_registry();
    if std::env::var_os("CLOVE_BLESS").is_some_and(|v| v != "0") {
        std::fs::write(repo().join(APP_REGISTRY), &want).unwrap();
    }
    assert_eq!(
        read(APP_REGISTRY),
        want,
        "run CLOVE_BLESS=1 cargo test -p clove-core --test registry"
    );
}

#[test]
fn every_agent_icon_is_in_the_app_with_its_source() {
    let sources = read("apps/desktop/src/assets/agents/SOURCES.md");
    for icon in AGENTS.iter().filter_map(|a| a.icon) {
        let file = format!("{icon}.svg");
        assert!(
            repo()
                .join("apps/desktop/src/assets/agents")
                .join(&file)
                .is_file(),
            "add apps/desktop/src/assets/agents/{file}"
        );
        assert!(
            sources.lines().any(|l| l.starts_with(&format!("| {file} "))),
            "add {file} to apps/desktop/src/assets/agents/SOURCES.md"
        );
    }
}

#[test]
fn every_agent_is_documented() {
    let commands = read("docs/commands.md").to_lowercase();
    let agents = read("docs/agents.md").to_lowercase();
    for a in AGENTS {
        let label = a.label.to_lowercase();
        if a.sessions.is_some() {
            assert!(
                commands.lines().any(|l| l.starts_with(&format!("| {label}"))),
                "add {} to the sessions table in docs/commands.md",
                a.label
            );
        }
        if a.integration.is_some() {
            assert!(
                agents.lines().any(|l| l == format!("## {label}")),
                "add a `## {}` section to docs/agents.md",
                a.label
            );
        }
    }
}
