#!/usr/bin/env bash
# seed-rago-plan.sh — create the rithub_starter plan with its charges in Rago.
#
# Idempotent: if a plan with code "rithub_starter" already exists, the script
# exits cleanly without creating a duplicate.  Re-running after partial success
# is safe.
#
# The billable metrics MUST already exist before this script runs.
# Run seed-rago-metrics.sh first.
#
# Required env:
#   RAGO_BASE_URL   e.g. http://127.0.0.1:3000
#   RAGO_API_KEY    Bearer key for Rago's /api/v1 routes
#
# Optional overrides (amounts in major currency units, as Lago-compatible strings):
#   RITHUB_PRIVATE_REPO_PRICE   per-repo monthly charge   (default: "5.00")
#   RITHUB_SEAT_PRICE           per-seat monthly charge   (default: "10.00")
#   RITHUB_CI_PUSH_PRICE        per-push metered charge   (default: "0.01")

set -euo pipefail

: "${RAGO_BASE_URL:?RAGO_BASE_URL is required (e.g. http://127.0.0.1:3000)}"
: "${RAGO_API_KEY:?RAGO_API_KEY is required}"

BASE="${RAGO_BASE_URL}/api/v1"
AUTH="Authorization: Bearer ${RAGO_API_KEY}"

PLAN_CODE="rithub_starter"

PRIVATE_REPO_PRICE="${RITHUB_PRIVATE_REPO_PRICE:-5.00}"
SEAT_PRICE="${RITHUB_SEAT_PRICE:-10.00}"
CI_PUSH_PRICE="${RITHUB_CI_PUSH_PRICE:-0.01}"

# ---------------------------------------------------------------------------
# idempotency guard: skip if plan already exists
# ---------------------------------------------------------------------------

http_status=$(curl -s -o /dev/null -w "%{http_code}" \
    -H "${AUTH}" \
    "${BASE}/plans/${PLAN_CODE}")

if [ "${http_status}" = "200" ]; then
    echo "[rago-plan] ${PLAN_CODE}: already exists, skipping"
    exit 0
fi

if [ "${http_status}" != "404" ]; then
    echo "[rago-plan] ERROR checking plan existence: HTTP ${http_status}" >&2
    exit 1
fi

# ---------------------------------------------------------------------------
# verify that the three billable metrics are present before we reference them
# ---------------------------------------------------------------------------

for metric_code in rithub_private_repo rithub_seat rithub_ci_push; do
    chk=$(curl -s -o /dev/null -w "%{http_code}" \
        -H "${AUTH}" \
        "${BASE}/billable_metrics/${metric_code}")
    if [ "${chk}" != "200" ]; then
        echo "[rago-plan] ERROR: billable metric '${metric_code}' not found (HTTP ${chk})." >&2
        echo "  Run seed-rago-metrics.sh first." >&2
        exit 1
    fi
done

# ---------------------------------------------------------------------------
# build the plan payload
# The plan has no base fee (amount_cents=0); all revenue comes from the
# metered charges below.
# Charges:
#   1. rithub_private_repo  standard  $PRIVATE_REPO_PRICE per repo event
#   2. rithub_seat          standard  $SEAT_PRICE per seat-change event
#   3. rithub_ci_push       standard  $CI_PUSH_PRICE per push (metered)
# ---------------------------------------------------------------------------

PLAN_BODY=$(cat <<JSON
{
  "plan": {
    "name": "rithub Starter",
    "code": "${PLAN_CODE}",
    "interval": "monthly",
    "description": "rithub self-hosted forge — starter tier (private repos + seats + CI pushes)",
    "amount_cents": 0,
    "amount_currency": "USD",
    "pay_in_advance": false,
    "charges": [
      {
        "billable_metric_code": "rithub_private_repo",
        "charge_model": "standard",
        "pay_in_advance": false,
        "invoiceable": true,
        "properties": { "amount": "${PRIVATE_REPO_PRICE}" }
      },
      {
        "billable_metric_code": "rithub_seat",
        "charge_model": "standard",
        "pay_in_advance": false,
        "invoiceable": true,
        "properties": { "amount": "${SEAT_PRICE}" }
      },
      {
        "billable_metric_code": "rithub_ci_push",
        "charge_model": "standard",
        "pay_in_advance": false,
        "invoiceable": true,
        "properties": { "amount": "${CI_PUSH_PRICE}" }
      }
    ]
  }
}
JSON
)

response=$(curl -s -w "\n%{http_code}" \
    -X POST \
    -H "${AUTH}" \
    -H "Content-Type: application/json" \
    -d "${PLAN_BODY}" \
    "${BASE}/plans")
http_status=$(printf '%s' "${response}" | tail -n1)
body_out=$(printf '%s' "${response}" | head -n-1)

if [ "${http_status}" = "200" ] || [ "${http_status}" = "201" ]; then
    echo "[rago-plan] ${PLAN_CODE}: created (HTTP ${http_status})"
    echo "[rago-plan] charges: private_repo=\$${PRIVATE_REPO_PRICE}  seat=\$${SEAT_PRICE}  ci_push=\$${CI_PUSH_PRICE}"
else
    echo "[rago-plan] ERROR creating plan: HTTP ${http_status}" >&2
    echo "${body_out}" >&2
    exit 1
fi

echo "[rago-plan] done — ${PLAN_CODE} is ready in Rago"
