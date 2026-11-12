# Legacy Forgejo overlay (salvaged from apps/rithub-forge, 2026-11-12)

apps/rithub-forge was a full Forgejo source checkout (466 MB) branded as Rithub via Forgejo's custom/ overlay. It was never deployed, its base image pin (FORGEJO_VERSION=11) no longer exists upstream, and its vendored source was ~2 months behind. Owner decision 2026-11-12: drop it; Rithub = our Rust `rit` + `rithub` + Ritgram (ex-GitGram) composed as one product, with the live Gitea "Rithub" (apps/gitea) as the interim host.

This folder keeps only OUR files from that checkout (27 files, ~0.5 MB): the Rithub branding overlay (custom/), the SaaS-posture app.ini scaffold, Docker packaging, and the Rago/Mint integration scripts (quota-guard, seed scripts, webhook-bridge). Upstream Forgejo itself is at codeberg.org/forgejo/forgejo. Our commits on top of upstream fe9f7fb2f2 are listed in ORIGIN-COMMITS.txt; the full history also lives at github.com/caelum0x/rithub-forge (hidden while the account is flagged).

Licence note: these overlay files were written for a GPL-3.0-or-later Forgejo (custom/RITHUB.md wrongly says AGPL). They are our own work and can be reused on Gitea (MIT) or Rithub.
