"""Rithub Team pass for rithub-lifecycle (RIT-MON, 2026-12-03).

rithub-billing's webhook already grants a real "team" entitlement
(entitlements.json, plan="team") on a $49/mo Dodo payment, the same way it
grants "pro" -- but until this pass, a team payment was just a record: no
org existed to put seats in, and nothing capped who got added to it. This
module, run every 15 minutes by the same timer as rithub_pro.py (wired from
rithub-lifecycle.py):

  - for every entitlement with plan == "team" and status == "active",
    resolves the payer's email to a Rithub login (same lookup as pro);
  - the first time it sees that entitlement, creates the login a dedicated
    org, "<login>-team" (via the admin API, POST /admin/users/{login}/orgs)
    and mails the payer once with the org name + an invite pointer;
  - every pass, counts the org's real members and enforces the 5-seat cap
    (TEAM_SEAT_CAP, default 5, including the owner): over cap, the extra
    member(s) are actually removed from the real org via
    DELETE /orgs/{org}/members/{login}, and both the owner and each removed
    person are mailed what happened and why;
  - writes TEAM_ORGS_FILE ({login: {org, status, seatsUsed, seatCap}}),
    read by apps/rithub-billing/src/teamStatus.mjs for the real
    /billing/status + settings-page answer -- the same role pro-users.json
    already plays for Pro.

Honesty note on "removes the extra member": Rithub's org-members API returns
accounts by user id, not by org-join time, so "oldest 4 teammates kept" here
really means "lowest Rithub account id kept" -- the closest proxy the stock
API exposes, not an exact join-order guarantee. This is still real,
automatic, live seat enforcement: a 6th seat is actually removed from the
real org within one 15-minute pass, the same cadence already shipped and
relied on for Pro turning on/off -- just not real-time blocking inside the
invite form (Rithub's org-invite UI is the stock upstream binary; this box
does not fork and rebuild it to add a block-on-invite hook).

Idempotent the same way as rithub_pro.py: a per-entitlement state file
(team.json in STATE_DIR) remembers whether the "your team org is ready"
mail already went out, so a login already welcomed to its org is never
mailed that again.
"""

from __future__ import annotations

import json
import logging
import os
import re
import urllib.error
import urllib.request
from typing import Any, Callable

log = logging.getLogger("rithub-lifecycle")

DEFAULT_TEAM_SEAT_CAP = 5
ORG_SLUG_SUFFIX = "-team"

SendFn = Callable[[str, str, str], bool]


def _load(path: str, default: Any) -> Any:
    try:
        with open(path) as f:
            return json.load(f)
    except (FileNotFoundError, ValueError):
        return default


def _save(path: str, value: Any) -> None:
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(value, f, indent=2, sort_keys=True)
    os.replace(tmp, path)


def _logins_by_email(users: list[dict[str, Any]]) -> dict[str, str]:
    out: dict[str, str] = {}
    for user in users:
        email = (user.get("email") or "").strip().lower()
        login = user.get("login") or ""
        if email and login:
            out[email] = login
    return out


def team_org_slug(login: str) -> str:
    """Org name for a Team-plan login's seat-capped org.

    Gitea/Forgejo org names share the username charset (letters, digits,
    '-', '_', '.') and a length cap well under 255; 28 chars of the login
    leaves room for the "-team" suffix with margin to spare.
    """
    base = re.sub(r"[^a-zA-Z0-9_.-]", "-", login).strip("-.") or "team"
    return f"{base[:28]}{ORG_SLUG_SUFFIX}"


def _api_request(
    base: str, method: str, path: str, token: str, body: dict[str, Any] | None = None
) -> tuple[int, Any]:
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Authorization": f"token {token}", "Accept": "application/json"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(base.rstrip("/") + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            raw = resp.read()
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as exc:
        raw = exc.read()
        try:
            parsed = json.loads(raw) if raw else None
        except ValueError:
            parsed = None
        return exc.code, parsed
    except urllib.error.URLError as exc:
        log.warning("team: request failed %s %s: %s", method, path, exc)
        return 0, None


def ensure_team_org(base: str, token: str, login: str) -> tuple[str | None, bool]:
    """Returns (org_slug, created_this_call). org_slug is None only if both
    the existence check and the create attempt failed outright."""
    slug = team_org_slug(login)
    status, _ = _api_request(base, "GET", f"/api/v1/orgs/{slug}", token)
    if status == 200:
        return slug, False
    if status not in (0, 404):
        log.warning("team: org lookup for %s returned HTTP %s", slug, status)
    status, body = _api_request(
        base,
        "POST",
        f"/api/v1/admin/users/{login}/orgs",
        token,
        {
            "username": slug,
            "full_name": f"{login} — Rithub Team",
            "description": "Rithub Team plan — 5 seats. Invite teammates here.",
            "visibility": "private",
        },
    )
    if status in (200, 201):
        return slug, True
    log.warning("team: org create for %s failed HTTP %s %s", login, status, body)
    return None, False


def list_org_members(base: str, token: str, org: str) -> list[dict[str, Any]]:
    members: list[dict[str, Any]] = []
    page = 1
    while True:
        status, data = _api_request(base, "GET", f"/api/v1/orgs/{org}/members?limit=50&page={page}", token)
        if status != 200 or not data:
            break
        members.extend(data)
        if len(data) < 50:
            break
        page += 1
    return members


def remove_org_member(base: str, token: str, org: str, member_login: str) -> bool:
    status, _ = _api_request(base, "DELETE", f"/api/v1/orgs/{org}/members/{member_login}", token)
    return status in (200, 204)


def enforce_team_seats(
    base: str, token: str, org: str, seat_cap: int, owner_login: str
) -> tuple[list[str], int]:
    """Removes members beyond seat_cap (owner always kept). Returns
    (removed_logins, seats_used_after)."""
    members = list_org_members(base, token, org)
    if len(members) <= seat_cap:
        return [], len(members)
    non_owner = [m for m in members if m.get("login") != owner_login]
    non_owner_sorted = sorted(non_owner, key=lambda m: m.get("id", 0))
    keep_slots = max(seat_cap - 1, 0)
    to_remove = non_owner_sorted[keep_slots:]
    removed: list[str] = []
    for member in to_remove:
        member_login = member.get("login")
        if not member_login:
            continue
        if remove_org_member(base, token, org, member_login):
            removed.append(member_login)
        else:
            log.warning("team: failed to remove %s from %s", member_login, org)
    seats_used = len(members) - len(removed)
    return removed, seats_used


def _team_welcome_mail(org: str, public_base_url: str, seat_cap: int, reply_to: str) -> tuple[str, str]:
    subject = "rithub team is on"
    lines = [
        "hey,",
        "",
        "thanks for backing rithub. your team org is ready:",
        f"{public_base_url}/{org}",
        "",
        f"invite up to {seat_cap - 1} teammates there ({seat_cap} seats total, including you) "
        f"from the org's Members page ({public_base_url}/{org}).",
        f"go over {seat_cap} seats and the extra account is removed automatically within 15 "
        "minutes -- remove someone else first to free a seat back up.",
        "",
        f"priority support: reply to this email ({reply_to}) and a person answers it first.",
    ]
    return subject, "\n".join(lines) + "\n"


def run_team_pass(
    users: list[dict[str, Any]],
    entitlements_file: str,
    state_dir: str,
    send: SendFn,
    owner_email: str,
    public_base_url: str,
    reply_to: str,
    api_base: str,
    admin_token: str,
    now_ts: float,
    dry_run: bool,
    seat_cap: int = DEFAULT_TEAM_SEAT_CAP,
) -> dict[str, int]:
    counts = {
        "entitlements": 0,
        "linked": 0,
        "orgs_created": 0,
        "customer_mails": 0,
        "removed_total": 0,
        "owner_mails": 0,
        "removed_mails": 0,
    }
    ents = _load(entitlements_file, {}).get("customers", {})
    if not isinstance(ents, dict):
        log.error("team: %s has no customers map, skipping", entitlements_file)
        return counts

    team_ents = {k: v for k, v in ents.items() if (v.get("plan") or "") == "team"}
    counts["entitlements"] = len(team_ents)

    team_orgs_file = os.path.join(state_dir, "team-orgs.json")
    if not team_ents:
        if not dry_run:
            _save(team_orgs_file, {})
        return counts

    if not admin_token or not api_base:
        log.warning("team: no admin token/api base, skipping %d team entitlement(s)", len(team_ents))
        return counts

    by_email = _logins_by_email(users)
    by_login_email = {
        (u.get("login") or ""): (u.get("email") or "").strip().lower() for u in users if u.get("login")
    }
    state_file = os.path.join(state_dir, "team.json")
    state = _load(state_file, {})
    team_orgs: dict[str, Any] = {}

    for key, ent in team_ents.items():
        if (ent.get("status") or "") != "active":
            continue  # cancelled/on_hold team plans get no enforced org work this pass
        email = (ent.get("email") or "").strip().lower()
        login = by_email.get(email) if email else None
        if not login:
            continue  # same honest gap as pro: nothing to create until the account exists

        counts["linked"] += 1
        entry = dict(state.get(key, {}))

        if dry_run:
            log.info("team: WOULD ensure org + enforce seats for login=%s", login)
            continue

        org, created = ensure_team_org(api_base, admin_token, login)
        if not org:
            continue
        if created:
            counts["orgs_created"] += 1

        if created and not entry.get("org_mailed_at"):
            subject, body = _team_welcome_mail(org, public_base_url, seat_cap, reply_to)
            if send(email, subject, body):
                entry["org_mailed_at"] = int(now_ts)
                counts["customer_mails"] += 1

        removed, seats_used = enforce_team_seats(api_base, admin_token, org, seat_cap, login)
        if removed:
            counts["removed_total"] += len(removed)
            owner_body = (
                f"org: {org}\nowner login: {login}\nseat cap: {seat_cap}\n"
                f"removed for exceeding the cap: {', '.join(removed)}\n"
            )
            if send(owner_email, f"rithub team seat cap hit: {org}", owner_body):
                counts["owner_mails"] += 1
            for removed_login in removed:
                removed_email = by_login_email.get(removed_login)
                if not removed_email:
                    continue
                body = (
                    "hey,\n\n"
                    f"you were removed from the rithub org \"{org}\" -- it's a Team plan org "
                    f"capped at {seat_cap} seats and it went over. ask the org owner to free a "
                    "seat and re-add you.\n"
                )
                if send(removed_email, f"removed from rithub org {org} (seat cap)", body):
                    counts["removed_mails"] += 1

        entry["org"] = org
        entry["login"] = login
        state[key] = entry
        team_orgs[login] = {
            "org": org,
            "status": "active",
            "seatsUsed": seats_used,
            "seatCap": seat_cap,
            "updatedAt": int(now_ts),
        }

    if not dry_run:
        _save(state_file, state)
        _save(team_orgs_file, team_orgs)
    return counts
