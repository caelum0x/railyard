"""Rithub Team pass for rithub-lifecycle (RIT-MON, 2026-12-03).

rithub-billing's webhook already grants a real "team" entitlement
(entitlements.json, plan="team") on a $49/mo Dodo payment, the same way it
grants "pro" -- but until the first version of this pass, a team payment was
just a record: no org existed to put seats in, and nothing capped who got
added to it. This module, run every 15 minutes by the same timer as
rithub_pro.py (wired from rithub-lifecycle.py):

  - for every entitlement with plan == "team" and status == "active",
    resolves the payer's email to a Rithub login (same lookup as pro);
  - the first time it sees that entitlement, creates the login a dedicated
    org, "<login>-team" (via the admin API, POST /admin/users/{login}/orgs)
    and mails the payer once with the org name + an invite pointer;
  - every pass, counts the org's real members against the 5-seat cap
    (TEAM_SEAT_CAP, default 5, including the owner) and runs the
    warn-then-grace policy below -- it never deletes a member who was
    already in the org when the cap was first exceeded;
  - writes TEAM_ORGS_FILE ({login: {org, status, seatsUsed, seatCap,
    overCap, overCapSince, graceDeadline, blocked}}), read by
    apps/rithub-billing/src/teamStatus.mjs for the real /billing/status +
    settings-page answer -- the same role pro-users.json already plays for
    Pro.

Seat-cap policy (owner decision, 2026-12-03, overrides the first version's
"actually removes the 6th member" design shipped in b2d32470 the same day):
**warn + 7-day grace, never auto-remove a member who was already there.**
Going over the cap gets the org owner an in-app banner (via
/billing/status's team.overCap/graceDeadline, rendered by header.tmpl) plus
ONE email: "you have N of <cap> seats, upgrade or remove someone within
<grace> days." After the grace window, still over cap, this job starts
blocking *new* adds: any member who was NOT in the org at the moment the cap
was first exceeded gets removed on sight (they joined after the owner was
already told to fix it), but the members who were already there at that
moment keep their seats forever, however far over cap that leaves the org.
Falling back at/under the cap at any point clears the grace state, so a
later overage starts its own fresh 7-day clock.

Honesty note: Rithub's org-invite UI is the stock upstream binary; this box
does not fork and rebuild it to add a true block-on-invite hook inside the
form itself. "Block adding new members" here means the next 15-minute pass
finds and removes anyone added after the grace deadline who was not part of
the frozen baseline -- real enforcement, just not instantaneous.

Idempotent the same way as rithub_pro.py: a per-entitlement state file
(team.json in STATE_DIR) remembers whether the "your team org is ready"
mail and the one seat-cap warning mail already went out, so neither is ever
sent twice for the same episode.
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
DEFAULT_TEAM_GRACE_DAYS = 7
SECONDS_PER_DAY = 86400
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

    Rithub's underlying forge shares its org-name charset with usernames
    (letters, digits, '-', '_', '.') and a length cap well under 255; 28 chars of the login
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


def check_seat_cap(
    base: str,
    token: str,
    org: str,
    seat_cap: int,
    owner_email: str,
    by_login_email: dict[str, str],
    entry: dict[str, Any],
    now_ts: float,
    grace_days: int,
    send: SendFn,
) -> tuple[dict[str, Any], int, dict[str, int], list[str]]:
    """Warn + grace seat-cap check. NEVER removes a member who was already
    in the org at the moment the cap was first exceeded this episode.

    Mutates and returns `entry` (the per-entitlement state-file record) with
    the grace bookkeeping (`over_cap_since`, `grace_baseline`,
    `warn_mailed_at`), plus the seats-used count after any new-joiner
    blocking this pass, plus mail counters, plus the real logins still
    seated after this pass (RIT-MON, 2026-12-05: apps/rithub-agent-gateway's
    push-cap bypass for Team reads this list back from team-orgs.json, so a
    seated member -- not just the org owner -- gets the pricing page's
    promised "no push limit", and a member blocked by the seat cap never
    does).
    """
    counts = {"owner_mails": 0, "blocked_mails": 0}
    members = list_org_members(base, token, org)
    member_logins = {m.get("login") for m in members if m.get("login")}
    seated_logins = set(member_logins)
    seats_used = len(members)

    if seats_used <= seat_cap:
        if entry.get("over_cap_since"):
            log.info("team: %s back at/under cap (%d/%d), clearing grace state", org, seats_used, seat_cap)
        entry.pop("over_cap_since", None)
        entry.pop("grace_baseline", None)
        entry.pop("warn_mailed_at", None)
        return entry, seats_used, counts, sorted(seated_logins)

    # Over cap. First pass this episode freezes a baseline -- every member
    # counted right now is "existing" and this job will never remove them,
    # however long the org stays over cap -- and sends ONE owner warning.
    if not entry.get("over_cap_since"):
        entry["over_cap_since"] = int(now_ts)
        entry["grace_baseline"] = sorted(member_logins)
        warn_body = (
            f"you have {seats_used} of {seat_cap} seats used in {org}.\n\n"
            f"upgrade or remove someone within {grace_days} days.\n"
            f"after that, adding new people to {org} gets blocked until you're back at "
            f"{seat_cap} or fewer -- nobody already in the org is ever removed automatically.\n"
        )
        if send(
            owner_email,
            f"rithub team: {seats_used} of {seat_cap} seats used in {org}",
            warn_body,
        ):
            entry["warn_mailed_at"] = int(now_ts)
            counts["owner_mails"] += 1

    grace_deadline = entry["over_cap_since"] + grace_days * SECONDS_PER_DAY
    baseline = set(entry.get("grace_baseline") or [])

    if now_ts >= grace_deadline:
        # Grace expired and still over cap: block further growth by removing
        # anyone added AFTER the baseline was frozen. Baseline members are
        # never touched, no matter how long this stays over cap.
        new_joiners = [m for m in members if m.get("login") and m.get("login") not in baseline]
        for member in new_joiners:
            member_login = member["login"]
            if remove_org_member(base, token, org, member_login):
                seats_used -= 1
                seated_logins.discard(member_login)
                removed_email = by_login_email.get(member_login)
                if removed_email:
                    body = (
                        "hey,\n\n"
                        f"you were added to the rithub org \"{org}\" after it already went over "
                        f"its {seat_cap}-seat cap and the owner's {grace_days}-day grace window to "
                        "fix it had passed, so new adds are blocked until it's back at or under "
                        "cap. nobody who was already in the org was removed -- ask the owner to "
                        "free a seat first, then re-add you.\n"
                    )
                    if send(removed_email, f"can't add you to rithub org {org} (seat cap)", body):
                        counts["blocked_mails"] += 1
            else:
                log.warning("team: failed to block new-joiner %s in %s", member_login, org)

    return entry, seats_used, counts, sorted(seated_logins)


def _team_welcome_mail(org: str, public_base_url: str, seat_cap: int, grace_days: int, reply_to: str) -> tuple[str, str]:
    subject = "rithub team is on"
    lines = [
        "hey,",
        "",
        "thanks for backing rithub. your team org is ready:",
        f"{public_base_url}/{org}",
        "",
        f"invite up to {seat_cap - 1} teammates there ({seat_cap} seats total, including you) "
        f"from the org's Members page ({public_base_url}/{org}).",
        f"go over {seat_cap} seats and you get a heads-up email with a {grace_days}-day grace "
        "window to fix it before new adds get blocked -- nobody already in the org is ever "
        "removed automatically.",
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
    grace_days: int = DEFAULT_TEAM_GRACE_DAYS,
) -> dict[str, int]:
    counts = {
        "entitlements": 0,
        "linked": 0,
        "orgs_created": 0,
        "customer_mails": 0,
        "owner_mails": 0,
        "blocked_mails": 0,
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
            log.info("team: WOULD ensure org + check seat cap for login=%s", login)
            continue

        org, created = ensure_team_org(api_base, admin_token, login)
        if not org:
            continue
        if created:
            counts["orgs_created"] += 1

        if created and not entry.get("org_mailed_at"):
            subject, body = _team_welcome_mail(org, public_base_url, seat_cap, grace_days, reply_to)
            if send(email, subject, body):
                entry["org_mailed_at"] = int(now_ts)
                counts["customer_mails"] += 1

        entry, seats_used, seat_counts, seated_logins = check_seat_cap(
            api_base, admin_token, org, seat_cap, owner_email, by_login_email, entry, now_ts, grace_days, send
        )
        counts["owner_mails"] += seat_counts["owner_mails"]
        counts["blocked_mails"] += seat_counts["blocked_mails"]

        over_cap = seats_used > seat_cap
        over_cap_since = entry.get("over_cap_since")
        grace_deadline = over_cap_since + grace_days * SECONDS_PER_DAY if over_cap_since else None

        entry["org"] = org
        entry["login"] = login
        state[key] = entry
        team_orgs[login] = {
            "org": org,
            "status": "active",
            "seatsUsed": seats_used,
            "seatCap": seat_cap,
            "updatedAt": int(now_ts),
            # Real logins currently seated (owner + members), post any
            # seat-cap removal above -- RIT-MON, 2026-12-05: this is what
            # apps/rithub-agent-gateway/src/entitlementStatus.mjs reads to
            # give every seated Team login (not just the org owner) the
            # pricing page's promised unlimited push cap.
            "members": seated_logins,
            "overCap": over_cap,
            "overCapSince": over_cap_since,
            "graceDeadline": grace_deadline,
            "blocked": bool(grace_deadline and now_ts >= grace_deadline and over_cap),
        }

    if not dry_run:
        _save(state_file, state)
        _save(team_orgs_file, team_orgs)
    return counts
