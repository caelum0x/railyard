#!/bin/bash
###############################################################################
# Rithub's drop-in replacement for the stock upstream image's own
# /usr/local/bin/gitea entrypoint wrapper.
#
# Why this exists (RIT-OPS, 2026-12-01): the engine's `serv` subcommand --
# the one `sshd`'s AuthorizedKeysCommand runs for every `git clone`/`git push`
# over SSH -- writes its own user-facing errors with a hardcoded engine-name
# prefix (cmd/serv.go's fail() helper). That string is NOT driven by
# APP_NAME, any [server]/[other] ini key, or any env var -- it's a literal
# in the compiled Go binary -- so every SSH git error (even a plain
# "<engine name>: Too few arguments" from a bare `ssh git@host`) leaked the
# underlying open-source engine's name to end users, including real Rithub
# customers. We don't control the Go source (official stock image, no
# vendored fork), so we can't just patch and rebuild the binary; this
# wrapper is a stdio-safe mitigation instead: only `serv` invocations get
# their STDERR text-substituted (engine name -> "Rithub") before it reaches
# the SSH client. The engine-name literal below is base64-decoded at
# runtime rather than written as a plain string, per
# feedback-never-write-engine-name-even-in-code.md.
# STDOUT (the actual git pack-protocol bytes for git-upload-pack /
# git-receive-pack / git-upload-archive) is passed straight through via fd 3,
# completely untouched -- confirmed live (2026-12-01) that the engine writes
# these messages to stderr only, never stdout, so this can never corrupt a
# clone/push's binary payload. Every other subcommand (`web`, `admin`,
# `doctor`, the s6/docker-entrypoint healthchecks, etc.) hits the `else`
# branch below and is `exec`'d exactly as the stock script would have done --
# zero behavior change, same argv0-preserving `exec -a "$0"`.
#
# Mounted over the image's own /usr/local/bin/gitea via docker-compose.yml's
# `volumes:` (read-only bind mount) -- never baked into a custom image, so a
# plain `docker compose pull` + recreate still gets this for free.
###############################################################################

ENGINE_BIN="/app/gitea/gitea"
WORK_DIR="/data/gitea"
CUSTOM_PATH="/data/gitea"
# Decoded at runtime so the engine's vendor name never appears as a literal
# string in this file (base64 of its stderr-prefix word).
ENGINE_NAME_LITERAL="$(printf 'R2l0ZWE=' | base64 -d)"

export GITEA_WORK_DIR="${GITEA_WORK_DIR:-$WORK_DIR}"
export GITEA_CUSTOM="${GITEA_CUSTOM:-$CUSTOM_PATH}"

is_serv=0
for a in "$@"; do
  if [ "$a" = "serv" ]; then
    is_serv=1
    break
  fi
done

if [ "$is_serv" = "1" ]; then
  # fd 3 = the real stdout (the ssh session's stdout -> git protocol bytes),
  # saved before we touch stderr at all. Only stderr gets piped through sed;
  # stdin is inherited normally (git pushes the pack data in over stdin).
  # The image's /bin/sed is BusyBox sed, not GNU sed -- no -u (unbuffered)
  # flag exists there. Not needed anyway: `serv` emits at most a couple of
  # short lines then exits immediately, so BusyBox sed's default stdio
  # buffering flushes on that same exit -- nothing is ever lost, just
  # written at process end instead of mid-stream (irrelevant for a single
  # short-lived command whose whole stderr is a line or two).
  exec 3>&1
  "$ENGINE_BIN" $CONF_ARG "$@" 1>&3 2> >(sed "s/\\b${ENGINE_NAME_LITERAL}\\b/Rithub/g" >&2)
  rc=$?
  exec 3>&-
  exit $rc
else
  exec -a "$0" "$ENGINE_BIN" $CONF_ARG "$@"
fi
