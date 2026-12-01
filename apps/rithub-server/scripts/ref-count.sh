#!/usr/bin/env bash
# Cron wrapper for ref-count.py (plans/growth-loops-2026-11-19.md Rithub
# row #4 -- counting ?ref=<username> visits so we can measure who brings
# whom). Needs root: the Caddy access logs it reads are 0600 caddy:caddy.
# Installed as the deploy user's crontab, invoked through `sudo` (deploy
# has passwordless sudo on this box already, same as every other
# box-only maintenance script here) rather than a root crontab entry, so
# `crontab -l` as deploy still shows every scheduled job in one place.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 "$SCRIPT_DIR/ref-count.py"
