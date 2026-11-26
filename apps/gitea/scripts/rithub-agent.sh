#!/usr/bin/env bash
# Path 3 (owner, 2026-11-18): a Rithub agent the user can ask in plain
# words. v1 handles the one phrase this task asked for literally — "move
# my GitHub here" and close variants — by reusing the exact same shared
# core as path 1 (oauth-auto-import.sh) and the `rit import github` CLI.
# This is real keyword matching, not an LLM call: scoped on purpose to
# keep it deployable today without adding a model dependency to a cron-
# adjacent script. A fuller natural-language agent (and "fix this issue")
# is future work — see plans/railyard.md and
# ai-knowledges/agent-harness/deepseek-superagent-design.md for the
# intended shape of that next step.
#
# Usage: rithub-agent.sh <gitea-username> "<plain text request>"
# Finds the user's own GitHub token the same way oauth-auto-import.sh does
# (their stored "Sign in with GitHub" link) — if they haven't linked
# GitHub yet, says so instead of asking for a token to paste.
set -euo pipefail

GITEA_CONTAINER="railyard-gitea-gitea-1"
GITEA_DB_CONTAINER="railyard-gitea-gitea-postgres-1"
RITHUB_HOST="${RITHUB_HOST:-rithub.dev}"
RITHUB_API_BASE="${RITHUB_API_BASE:-http://127.0.0.1:3350}"
LOCK_FILE="/var/lock/rithub-bulk-migrate.lock"

gitea_user="${1:-}"
request="${2:-}"
if [ -z "$gitea_user" ] || [ -z "$request" ]; then
  echo "usage: rithub-agent.sh <gitea-username> \"<plain text request>\"" >&2
  exit 2
fi

lower=$(echo "$request" | tr '[:upper:]' '[:lower:]')
if ! echo "$lower" | grep -qE 'github'; then
  echo "I can move repos from GitHub onto Rithub, but I didn't see \"GitHub\" in that request — try \"move my GitHub here\"."
  exit 0
fi
if ! echo "$lower" | grep -qE 'move|import|bring|copy|migrate|sync'; then
  echo "Did you mean: move your GitHub repos onto Rithub? Try \"move my GitHub here\"."
  exit 0
fi

exec 9>"$LOCK_FILE"
if ! flock -n 9; then
  echo "Already moving repos for someone else right now — try again in a minute."
  exit 0
fi
load1=$(cut -d' ' -f1 /proc/loadavg)
if awk "BEGIN{exit !($load1>=6)}"; then
  echo "Rithub is busy right now — try again shortly."
  exit 0
fi

source "$(dirname "$0")/lib/bulk-migrate.sh"

github_token=$(docker exec -i "$GITEA_DB_CONTAINER" psql -U gitea -d gitea -t -A -c "
  SELECT elu.access_token
  FROM external_login_user elu
  JOIN \"user\" u ON u.id = elu.user_id
  JOIN login_source ls ON ls.id = elu.login_source_id
  WHERE ls.name = 'GitHub' AND u.name = '$gitea_user'
    AND elu.access_token IS NOT NULL AND elu.access_token != ''
  LIMIT 1
" 2>/dev/null | tr -d '[:space:]' || true)

if [ -z "$github_token" ]; then
  echo "You haven't connected GitHub on Rithub yet — click \"Continue with GitHub\" once on $RITHUB_HOST, then ask me again. (Or run \`rit import github\` from your own machine — it uses your \`gh\` login directly, no connecting needed.)"
  exit 0
fi

token_out=$(docker exec -u git "$GITEA_CONTAINER" gitea admin user generate-access-token \
  --username "$gitea_user" --token-name "agent-import-$(date +%s)" \
  --scopes write:repository,read:user 2>&1 || true)
gitea_token=$(echo "$token_out" | grep -o '[0-9a-f]\{40\}' | tail -1)
if [ -z "$gitea_token" ]; then
  echo "Something went wrong setting that up — try again in a minute."
  exit 1
fi

echo "On it — moving your GitHub repos onto Rithub now. This list updates as each one lands:"
bulk_migrate_user "$gitea_user" "$gitea_token" "$github_token"

token_id=$(curl -s --max-time 30 -u "${gitea_user}:${gitea_token}" "${RITHUB_API_BASE}/api/v1/user/tokens" \
  | python3 -c "import json,sys;[print(t['id']) for t in json.load(sys.stdin) if t['name'].startswith('agent-import')]" 2>/dev/null | tail -1)
[ -n "$token_id" ] && curl -s --max-time 30 -o /dev/null -u "${gitea_user}:${gitea_token}" -X DELETE "${RITHUB_API_BASE}/api/v1/user/tokens/$token_id" || true
