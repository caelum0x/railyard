#!/usr/bin/env bash
# seed-mint-accounts.sh — create the platform treasury account and per-org Mint
# accounts, then print the env vars the bridge needs.
#
# Idempotent:
#   - If MINT_PLATFORM_ACCT is already exported in the environment, treasury
#     creation is skipped.
#   - For each org in MINT_SEED_ORGS: if MINT_ORG_ACCT_MAP already contains
#     that org key, it is not re-created.
#
# Required env:
#   MINT_BASE_URL     e.g. http://127.0.0.1:8080
#   MINT_API_KEY      Bearer key for Mint (sent as X-Api-Key header)
#   MINT_SEED_ORGS    Space-separated list of rithub org names to create accounts
#                     for (e.g. "railyard acme-corp another-org").
#                     Set to "" to skip org account creation.
#
# Optional:
#   MINT_PLATFORM_ACCT      Pre-existing treasury account id — skips creation.
#   MINT_ORG_ACCT_MAP       Existing JSON map; orgs already present are skipped.
#
# Output:
#   Prints the env var lines to add to your .env / service configuration:
#     MINT_PLATFORM_ACCT=<id>
#     MINT_ORG_ACCT_MAP=<json>
#
# Mint API used (see apps/mint/crates/mint-server/src/router.rs):
#   POST /v1/accounts  { "kind": "Treasury"|"Org", "owner_ref": "<org name>" }
#   -> 201  { "data": { "account_id": "<id>" } }
#   Auth: X-Api-Key header

set -euo pipefail

: "${MINT_BASE_URL:?MINT_BASE_URL is required (e.g. http://127.0.0.1:8080)}"
: "${MINT_API_KEY:?MINT_API_KEY is required}"
: "${MINT_SEED_ORGS+x}"   # allow empty but must be declared

BASE="${MINT_BASE_URL}/v1"
AUTH_HEADER="X-Api-Key: ${MINT_API_KEY}"

# ---------------------------------------------------------------------------
# helper: create_account KIND [OWNER_REF]
# Calls POST /v1/accounts and echoes the returned account_id.
# ---------------------------------------------------------------------------
create_account() {
    local kind="$1"
    local owner_ref="${2:-}"

    local body
    if [ -n "${owner_ref}" ]; then
        body=$(printf '{"kind":"%s","owner_ref":"%s"}' "${kind}" "${owner_ref}")
    else
        body=$(printf '{"kind":"%s"}' "${kind}")
    fi

    local response http_status body_out
    response=$(curl -s -w "\n%{http_code}" \
        -X POST \
        -H "${AUTH_HEADER}" \
        -H "Content-Type: application/json" \
        -d "${body}" \
        "${BASE}/accounts")
    http_status=$(printf '%s' "${response}" | tail -n1)
    body_out=$(printf '%s' "${response}" | head -n-1)

    if [ "${http_status}" != "201" ]; then
        echo "[mint-accounts] ERROR creating ${kind} account (owner_ref='${owner_ref}'): HTTP ${http_status}" >&2
        echo "${body_out}" >&2
        exit 1
    fi

    # Extract account_id: try data.account_id (real server) and fall back to
    # a plain account_id field (devserver shape variants).
    local acct_id
    acct_id=$(printf '%s' "${body_out}" \
        | grep -o '"account_id":"[^"]*"' \
        | head -n1 \
        | sed 's/"account_id":"//;s/"//')

    if [ -z "${acct_id}" ]; then
        echo "[mint-accounts] ERROR: could not parse account_id from response" >&2
        echo "${body_out}" >&2
        exit 1
    fi

    printf '%s' "${acct_id}"
}

# ---------------------------------------------------------------------------
# 1. Platform treasury account
# ---------------------------------------------------------------------------

PLATFORM_ACCT="${MINT_PLATFORM_ACCT:-}"

if [ -n "${PLATFORM_ACCT}" ]; then
    echo "[mint-accounts] MINT_PLATFORM_ACCT already set (${PLATFORM_ACCT}), skipping treasury creation"
else
    echo "[mint-accounts] Creating platform Treasury account..."
    PLATFORM_ACCT=$(create_account "Treasury")
    echo "[mint-accounts] Treasury created: ${PLATFORM_ACCT}"
fi

# ---------------------------------------------------------------------------
# 2. Per-org accounts
# ---------------------------------------------------------------------------

# Start from any existing map so we can append without overwriting known orgs.
EXISTING_MAP="${MINT_ORG_ACCT_MAP:-{}}"

# We'll build the output map as a simple series of key:value pairs and
# assemble the JSON at the end (no jq dependency required).
# Collect lines of the form  "orgname":"acct_id"  in ORG_PAIRS.
ORG_PAIRS=""

# Seed pairs from the existing map (strip outer braces, split on '","').
# This is a best-effort parse sufficient for well-formed maps from this script.
if [ "${EXISTING_MAP}" != "{}" ]; then
    inner=$(printf '%s' "${EXISTING_MAP}" | sed 's/^{//;s/}$//')
    ORG_PAIRS="${inner}"
fi

for org in ${MINT_SEED_ORGS:-}; do
    # Skip if this org already appears in the existing map.
    if printf '%s' "${EXISTING_MAP}" | grep -q "\"${org}\""; then
        echo "[mint-accounts] org '${org}': already in MINT_ORG_ACCT_MAP, skipping"
        continue
    fi

    echo "[mint-accounts] Creating Org account for '${org}'..."
    acct=$(create_account "Org" "${org}")
    echo "[mint-accounts] Org '${org}' account: ${acct}"

    if [ -n "${ORG_PAIRS}" ]; then
        ORG_PAIRS="${ORG_PAIRS},\"${org}\":\"${acct}\""
    else
        ORG_PAIRS="\"${org}\":\"${acct}\""
    fi
done

ORG_MAP="{${ORG_PAIRS}}"

# ---------------------------------------------------------------------------
# 3. Print the env vars the bridge (bridge.mjs) and quota-guard need.
# ---------------------------------------------------------------------------

echo ""
echo "# ---- Add to your .env / service environment -------------------------"
echo "MINT_PLATFORM_ACCT=${PLATFORM_ACCT}"
echo "MINT_ORG_ACCT_MAP=${ORG_MAP}"
echo "# ----------------------------------------------------------------------"
echo ""
echo "[mint-accounts] done"
