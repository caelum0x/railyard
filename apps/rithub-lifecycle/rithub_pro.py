"""Rithub Pro pass for rithub-lifecycle (RIT-MON, 2026-11-30).

rithub-billing (Dodo checkout + signed webhook) records who paid in
ENTITLEMENTS_FILE but never told anyone and never linked a payment to a
Rithub account. This pass, run every 15 minutes by the lifecycle timer:

  - links each entitlement to the Rithub login whose email matches the
    payer's email (case-insensitive);
  - on a new/changed status, mails the customer once when Pro turns on, and
    mails the owner on every change (active / revoked / on_hold);
  - writes PRO_USERS_FILE ({login: status}) as the single place later
    enforcement (quotas, badges, rate limits) reads from.

Idempotent: what was already announced is kept in pro.json in the state dir,
keyed by the entitlement key, so a status is never mailed twice.
"""

from __future__ import annotations

import json
import logging
import os
from typing import Any, Callable

log = logging.getLogger("rithub-lifecycle")

DEFAULT_ENTITLEMENTS_FILE = "/home/deploy/apps/rithub-billing/data/entitlements.json"
GRANTED = "active"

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


def build_customer_mail(email: str, login: str | None, public_base_url: str, reply_to: str) -> tuple[str, str]:
    account = f" (account: {login})" if login else ""
    lines = [
        "hey,",
        "",
        f"thanks for backing rithub. pro is on for {email}{account}.",
        "",
        f"priority support: reply to this email ({reply_to}) and a person answers it first.",
        "new paid features (more storage, team seats) come to your account first as they ship.",
        "",
    ]
    if not login:
        lines += [
            "we could not find a rithub account with this email yet.",
            f"sign up with {email} at {public_base_url}/user/sign_up and it links by itself.",
            "",
        ]
    lines += ["to cancel or change the plan, use the link in your dodo payments receipt."]
    return "rithub pro is on", "\n".join(lines) + "\n"


def build_owner_mail(key: str, ent: dict[str, Any], login: str | None) -> tuple[str, str]:
    status = ent.get("status", "unknown")
    subject = f"rithub pro {status}: {ent.get('email') or key}"
    lines = [
        f"status: {status}",
        f"email: {ent.get('email')}",
        f"rithub login: {login or '(no matching account yet)'}",
        f"plan: {ent.get('plan')}",
        f"subscription: {ent.get('subscriptionId')}",
        f"dodo customer: {ent.get('customerId')}",
        f"last event: {ent.get('lastEventType')} at {ent.get('updatedAt')}",
    ]
    return subject, "\n".join(lines) + "\n"


def run_pro_pass(
    users: list[dict[str, Any]],
    entitlements_file: str,
    state_dir: str,
    send: SendFn,
    owner_email: str,
    public_base_url: str,
    reply_to: str,
    now_ts: float,
    dry_run: bool,
) -> dict[str, int]:
    counts = {"entitlements": 0, "customer_mails": 0, "owner_mails": 0, "linked": 0}
    ents = _load(entitlements_file, {}).get("customers", {})
    if not isinstance(ents, dict):
        log.error("pro: %s has no customers map, skipping", entitlements_file)
        return counts
    counts["entitlements"] = len(ents)

    state_file = os.path.join(state_dir, "pro.json")
    state = _load(state_file, {})
    by_email = _logins_by_email(users)
    pro_users: dict[str, str] = {}

    for key, ent in ents.items():
        email = (ent.get("email") or "").strip().lower()
        status = ent.get("status") or "unknown"
        login = by_email.get(email) if email else None
        if login:
            counts["linked"] += 1
            pro_users[login] = status
        entry = dict(state.get(key, {}))

        if entry.get("announced_status") != status:
            if dry_run:
                log.info("pro: WOULD announce key=%s status=%s login=%s", key, status, login)
            else:
                subject, body = build_owner_mail(key, ent, login)
                if send(owner_email, subject, body):
                    counts["owner_mails"] += 1
                customer_ok = True
                if status == GRANTED and not entry.get("customer_mailed_at") and email:
                    subject, body = build_customer_mail(email, login, public_base_url, reply_to)
                    customer_ok = send(email, subject, body)
                    if customer_ok:
                        entry["customer_mailed_at"] = int(now_ts)
                        counts["customer_mails"] += 1
                if customer_ok:
                    entry["announced_status"] = status
                    entry["announced_at"] = int(now_ts)
        entry["login"] = login
        state[key] = entry

    if not dry_run:
        _save(state_file, state)
        _save(os.path.join(state_dir, "pro-users.json"), pro_users)
    return counts
