#!/usr/bin/env bash
# Builds the Node addon `packages/rithub-cli/src/workspace.mjs` loads
# in-process, without needing `@napi-rs/cli` as an npm dependency
# anywhere in this repo (rithub-cli's own package.json calls itself
# "zero deps" -- see its description). `cargo build` alone produces a
# plain `cdylib` (`librit_workspaces_node.dylib`/`.so`); the only thing
# `napi build` would add on top is renaming that file to a `.node`
# extension (plus cross-compilation plumbing this repo doesn't need for
# a same-host build), so this script does just that one rename --
# `require()` dispatches on the `.node` extension, not on the bytes, so
# the renamed file loads exactly like one `napi build` would have made.
#
# Usage: ./build-node-addon.sh [debug|release]   (default: release)
set -euo pipefail

mode="${1:-release}"
if [[ "$mode" != "debug" && "$mode" != "release" ]]; then
  echo "usage: $0 [debug|release]" >&2
  exit 1
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace_root="$here/../.."
cd "$workspace_root"

if [[ "$mode" == "release" ]]; then
  cargo build --release -p rit-workspaces-node
else
  cargo build -p rit-workspaces-node
fi

case "$(uname -s)" in
  Darwin) ext="dylib" ;;
  Linux) ext="so" ;;
  *)
    echo "unsupported platform for a prebuilt .node rename: $(uname -s)" >&2
    exit 1
    ;;
esac

out_dir="target/$mode"
src="$out_dir/librit_workspaces_node.$ext"
dest="$out_dir/rit_workspaces_node.node"

if [[ ! -f "$src" ]]; then
  echo "expected cargo to produce $src -- check the [lib] name in crates/rit-workspaces-node/Cargo.toml" >&2
  exit 1
fi

cp "$src" "$dest"
echo "built $dest"
