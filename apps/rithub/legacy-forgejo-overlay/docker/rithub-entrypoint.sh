#!/bin/sh
# rithub-entrypoint.sh — container start-up for the Rithub (Forgejo) image.
#
# 1. Sets safe defaults for any RITHUB_* env var that was not supplied.
# 2. Renders the template config with envsubst (RITHUB_* vars only, so other
#    ${…} tokens in the ini are never accidentally expanded).
# 3. Exec's the Forgejo binary — PID 1 stays the forge process.
#
# Env vars consumed (all prefixed RITHUB_*):
#   RITHUB_RUN_USER          OS user Forgejo runs as (default: git)
#   RITHUB_DOMAIN            public hostname (default: localhost)
#   RITHUB_ROOT_URL          external base URL (default: http://localhost:3000/)
#   RITHUB_DB_HOST           Postgres host:port (default: db:5432)
#   RITHUB_DB_NAME           database name (default: rithub)
#   RITHUB_DB_USER           database user (default: rithub)
#   RITHUB_DB_PASSWD         database password (default: ""; prefer GITEA__database__PASSWD)
#   RITHUB_DB_SSL_MODE       ssl mode (default: require)
#   RITHUB_SMTP_HOST         SMTP host (default: localhost)
#   RITHUB_SMTP_PORT         SMTP port (default: 587)
#   RITHUB_SMTP_USER         SMTP login user (default: "")
#   RITHUB_MAIL_FROM         From address (default: noreply@<RITHUB_DOMAIN>)
#   RITHUB_WEBHOOK_ALLOWED_HOSTS  allow-list for outbound webhooks
#                            (default: loopback,bridge,quota-guard)
#   RITHUB_LOG_LEVEL         log verbosity (default: Info)
#
# Secrets (never written to the ini file, supplied as env only):
#   GITEA__security__SECRET_KEY
#   GITEA__security__INTERNAL_TOKEN
#   GITEA__database__PASSWD   (overrides RITHUB_DB_PASSWD when set)
#   GITEA__mailer__PASSWD

set -e

# ---------------------------------------------------------------------------
# Defaults — safe values used when the caller did not supply the var.
# ---------------------------------------------------------------------------
: "${RITHUB_RUN_USER:=git}"
: "${RITHUB_DOMAIN:=localhost}"
: "${RITHUB_ROOT_URL:=http://localhost:3000/}"
: "${RITHUB_DB_HOST:=db:5432}"
: "${RITHUB_DB_NAME:=rithub}"
: "${RITHUB_DB_USER:=rithub}"
: "${RITHUB_DB_PASSWD:=}"
: "${RITHUB_DB_SSL_MODE:=require}"
: "${RITHUB_SMTP_HOST:=localhost}"
: "${RITHUB_SMTP_PORT:=587}"
: "${RITHUB_SMTP_USER:=}"
: "${RITHUB_MAIL_FROM:=noreply@${RITHUB_DOMAIN}}"
: "${RITHUB_WEBHOOK_ALLOWED_HOSTS:=loopback,bridge,quota-guard,*.railyard.local}"
: "${RITHUB_LOG_LEVEL:=Info}"

# Runtime config paths.
CUSTOM_DIR="${GITEA_CUSTOM:-/data/gitea/custom}"
TEMPLATE_INI="${CUSTOM_DIR}/conf/app.ini"
RUNTIME_CONF_DIR="/data/gitea/conf"
RUNTIME_INI="${RUNTIME_CONF_DIR}/app.ini"

echo "[rithub-entrypoint] starting Rithub (Forgejo) overlay"
echo "  domain       : ${RITHUB_DOMAIN}"
echo "  root_url     : ${RITHUB_ROOT_URL}"
echo "  db host      : ${RITHUB_DB_HOST} / ${RITHUB_DB_NAME} (ssl=${RITHUB_DB_SSL_MODE})"
echo "  log level    : ${RITHUB_LOG_LEVEL}"
echo "  custom dir   : ${CUSTOM_DIR}"
echo "  template ini : ${TEMPLATE_INI}"
echo "  runtime ini  : ${RUNTIME_INI}"

# ---------------------------------------------------------------------------
# Warn loudly when production-critical vars look like defaults.
# ---------------------------------------------------------------------------
if [ "${RITHUB_DOMAIN}" = "localhost" ]; then
  echo "[rithub-entrypoint] WARN: RITHUB_DOMAIN is 'localhost' — set it for production"
fi
if [ -z "${GITEA__security__SECRET_KEY}" ]; then
  echo "[rithub-entrypoint] WARN: GITEA__security__SECRET_KEY is unset — generate with: forgejo generate secret SECRET_KEY"
fi
if [ -z "${GITEA__security__INTERNAL_TOKEN}" ]; then
  echo "[rithub-entrypoint] WARN: GITEA__security__INTERNAL_TOKEN is unset — generate with: forgejo generate secret INTERNAL_TOKEN"
fi

# ---------------------------------------------------------------------------
# Render the template config: substitute RITHUB_* vars only so that other
# ${…} tokens in the ini (if any) are left untouched. envsubst accepts an
# explicit variable list as its first argument.
# ---------------------------------------------------------------------------
if [ ! -f "${TEMPLATE_INI}" ]; then
  echo "[rithub-entrypoint] ERROR: template not found at ${TEMPLATE_INI}"
  exit 1
fi

mkdir -p "${RUNTIME_CONF_DIR}"

envsubst '${RITHUB_RUN_USER}
${RITHUB_DOMAIN}
${RITHUB_ROOT_URL}
${RITHUB_DB_HOST}
${RITHUB_DB_NAME}
${RITHUB_DB_USER}
${RITHUB_DB_PASSWD}
${RITHUB_DB_SSL_MODE}
${RITHUB_SMTP_HOST}
${RITHUB_SMTP_PORT}
${RITHUB_SMTP_USER}
${RITHUB_MAIL_FROM}
${RITHUB_WEBHOOK_ALLOWED_HOSTS}
${RITHUB_LOG_LEVEL}' \
  < "${TEMPLATE_INI}" > "${RUNTIME_INI}"

echo "[rithub-entrypoint] config rendered to ${RUNTIME_INI}"

# ---------------------------------------------------------------------------
# Hand off to the Forgejo binary. exec replaces this shell so Forgejo is PID 1
# and receives signals directly (clean shutdown on SIGTERM/SIGINT).
# ---------------------------------------------------------------------------
FORGEJO_BIN="${FORGEJO_BIN:-/usr/local/bin/forgejo}"

echo "[rithub-entrypoint] exec ${FORGEJO_BIN} -c ${RUNTIME_INI} web"
exec "${FORGEJO_BIN}" -c "${RUNTIME_INI}" web
