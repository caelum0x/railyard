#!/usr/bin/env bash
# seed-rago-metrics.sh — create the three rithub billable metrics in Rago.
#
# Idempotent: each metric is only created when the GET by code returns 404.
# Re-running this script after partial success is safe.
#
# Required env:
#   RAGO_BASE_URL   e.g. http://127.0.0.1:3000
#   RAGO_API_KEY    Bearer key for Rago's /api/v1 routes
#
# Metric codes (must match METRIC constants in webhook-bridge/bridge.mjs):
#   rithub_private_repo  sum_agg on "op" field  (+1 on create, -1 on delete)
#   rithub_seat          count_agg               (one event per member add/remove)
#   rithub_ci_push       count_agg               (one event per push)

set -euo pipefail

: "${RAGO_BASE_URL:?RAGO_BASE_URL is required (e.g. http://127.0.0.1:3000)}"
: "${RAGO_API_KEY:?RAGO_API_KEY is required}"

BASE="${RAGO_BASE_URL}/api/v1"
AUTH="Authorization: Bearer ${RAGO_API_KEY}"

# ---------------------------------------------------------------------------
# helpers
# ---------------------------------------------------------------------------

# exists_metric CODE — returns 0 (true) if the metric already exists, 1 (false) on 404
exists_metric() {
    local code="$1"
    local http_status
    http_status=$(curl -s -o /dev/null -w "%{http_code}" \
        -H "${AUTH}" \
        "${BASE}/billable_metrics/${code}")
    [ "${http_status}" = "200" ]
}

# create_metric NAME CODE AGG_TYPE [FIELD_NAME]
create_metric() {
    local name="$1"
    local code="$2"
    local agg_type="$3"
    local field_name="${4:-}"

    if exists_metric "${code}"; then
        echo "[rago-metrics] ${code}: already exists, skipping"
        return 0
    fi

    local body
    if [ -n "${field_name}" ]; then
        body=$(printf '{"billable_metric":{"name":"%s","code":"%s","aggregation_type":"%s","field_name":"%s"}}' \
            "${name}" "${code}" "${agg_type}" "${field_name}")
    else
        body=$(printf '{"billable_metric":{"name":"%s","code":"%s","aggregation_type":"%s"}}' \
            "${name}" "${code}" "${agg_type}")
    fi

    local http_status response
    response=$(curl -s -w "\n%{http_code}" \
        -X POST \
        -H "${AUTH}" \
        -H "Content-Type: application/json" \
        -d "${body}" \
        "${BASE}/billable_metrics")
    http_status=$(printf '%s' "${response}" | tail -n1)
    local body_out
    body_out=$(printf '%s' "${response}" | head -n-1)

    if [ "${http_status}" = "200" ] || [ "${http_status}" = "201" ]; then
        echo "[rago-metrics] ${code}: created (HTTP ${http_status})"
    else
        echo "[rago-metrics] ERROR creating ${code}: HTTP ${http_status}" >&2
        echo "${body_out}" >&2
        exit 1
    fi
}

# ---------------------------------------------------------------------------
# metric 1: rithub_private_repo
#   aggregation: sum_agg on the "op" field.
#   The bridge emits op="+1" on private-repo create and op="-1" on delete.
#   Rago's sum_agg parses those strings as numbers, so the running total
#   reflects the current live private-repo count (creates add, deletes subtract).
# ---------------------------------------------------------------------------
create_metric \
    "rithub Private Repos" \
    "rithub_private_repo" \
    "sum_agg" \
    "op"

# ---------------------------------------------------------------------------
# metric 2: rithub_seat
#   aggregation: count_agg.
#   The bridge fires one event per member add/remove; properties carry the
#   username and action string but no numeric delta. count_agg meters the
#   number of seat-change events across the billing period.
# ---------------------------------------------------------------------------
create_metric \
    "rithub Seats" \
    "rithub_seat" \
    "count_agg"

# ---------------------------------------------------------------------------
# metric 3: rithub_ci_push
#   aggregation: count_agg.
#   The bridge fires one event per push (properties include commits count for
#   reference). count_agg meters push events for CI/compute billing.
# ---------------------------------------------------------------------------
create_metric \
    "rithub CI Pushes" \
    "rithub_ci_push" \
    "count_agg"

echo "[rago-metrics] done — all three billable metrics are present in Rago"
