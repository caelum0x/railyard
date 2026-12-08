# Third-party notices (rit-workspaces)

| Directory | Upstream | License |
| --- | --- | --- |
| crates/clove-core | `github.com/pierre-borckmans/clove`, `crates/clove-core` @ `1a22255c0b36c32afacd03404dd774818ef342c3` (2026-12-04), pruned -- see `crates/clove-core/UPSTREAM.md` | MIT (Pierre Borckmans), `crates/clove-core/LICENSE` |

`crates/rit-workspaces-core`, `crates/rit-workspaces-cli` and
`crates/rit-workspaces-node` are Rithub's own code (new this change, not
ported from anywhere). `rit-workspaces-node` depends on `napi`/
`napi-derive`/`napi-build` (MIT, napi-rs project) -- the same dependency
`apps/relay/crates/tensorzero-node` already carries in this monorepo,
reused here rather than re-derived.
