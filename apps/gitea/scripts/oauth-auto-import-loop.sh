#!/usr/bin/env bash
# Persistent loop wrapper for oauth-auto-import.sh, replacing the old
# */5 cron tick (plans/railyard.md, 2026-11-19 "bring-your-code" task:
# goal is a real repo within 60 seconds of a GitHub sign-in/link -- a
# 5-minute cron tick could never get there). Run under systemd
# (rithub-oauth-auto-import.service, Restart=always) so this process
# itself restarts if it ever dies; the inner 20s sleep gives a worst-case
# pickup latency of ~20s instead of up to 5 minutes. Adds no new import
# logic -- oauth-auto-import.sh's own flock serialization, load1>=6 /
# docker-build skip gate, and DONE_FILE idempotency are all unchanged and
# still the only safety net needed; this file is just a tighter poll
# interval around the exact same script.
set -uo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while true; do
  "$SCRIPT_DIR/oauth-auto-import.sh" || true
  sleep 20
done
