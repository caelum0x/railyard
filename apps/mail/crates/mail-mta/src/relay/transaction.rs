//! One SMTP transaction against a submission relay, phase by phase, so the
//! pool knows exactly where a failure happened (and whether the message may
//! already have been accepted).

use mail_types::{DeliveryOutcome, Envelope, RecipientResult};

use crate::client::SmtpConnection;
use crate::error::SmtpError;
use crate::relay::classify::{is_quota_reply, reject_kind, rejected_results, RelayFailure};
use crate::reply::Reply;
use crate::send::dot_stuff;

/// Outcome of one attempt on one relay.
#[derive(Debug)]
pub enum RelayAttempt {
    /// The relay took the transaction; per-recipient results follow (a
    /// recipient 5xx here is a real bounce and must not trigger failover).
    Done(Vec<RecipientResult>),
    /// Relay-level trouble before anything was accepted: try the next relay.
    Failed(RelayFailure),
    /// The relay refused the message as a whole (5xx on MAIL/DATA/body).
    Rejected(Vec<RecipientResult>),
    /// The connection died after the final `.` was sent: the relay may have
    /// accepted the message. Never fail over (duplicate risk); defer.
    Ambiguous(Vec<RecipientResult>),
}

fn result_from(rcpt: &str, reply: &Reply, host: &str) -> RecipientResult {
    RecipientResult {
        rcpt: rcpt.to_owned(),
        code: reply.code,
        enhanced: reply.enhanced.clone(),
        message: reply.message(),
        outcome: reply.outcome(),
        remote_host: Some(host.to_owned()),
    }
}

fn failure_from(e: &SmtpError) -> RelayFailure {
    RelayFailure::Connection(e.to_string())
}

/// Decides what a non-2xx reply to MAIL FROM / DATA means.
fn envelope_problem(relay: &str, phase: &str, reply: &Reply, rcpts: &[String]) -> RelayAttempt {
    if reply.is_permanent() {
        return RelayAttempt::Rejected(rejected_results(rcpts, relay, phase, reply, reject_kind(reply)));
    }
    let text = format!("{relay} {phase}: {reply}");
    if is_quota_reply(reply) {
        RelayAttempt::Failed(RelayFailure::QuotaExhausted(text))
    } else {
        RelayAttempt::Failed(RelayFailure::Transient(text))
    }
}

/// Runs MAIL FROM → RCPT TO* → DATA → body on an authenticated session.
/// Sequential on purpose: relays reply per phase and we want the phase.
pub async fn relay_transaction(conn: &mut SmtpConnection, relay: &str, envelope: &Envelope, raw: &[u8]) -> RelayAttempt {
    // `remote_host` on results reads `oci/smtp.email…` so logs and the status
    // page show which relay answered, not just its hostname.
    let host = format!("{relay}/{}", conn.remote_host);
    let rcpts = &envelope.rcpt_to;
    let t_mail = conn.timeouts.mail;
    let t_rcpt = conn.timeouts.rcpt;
    let t_data = conn.timeouts.data_init;

    let mail_line = format!("MAIL FROM:<{}>\r\n", envelope.mail_from);
    let mail_reply = match conn.command(&mail_line, t_mail, "mail").await {
        Ok(r) => r,
        Err(e) => return RelayAttempt::Failed(failure_from(&e)),
    };
    if !mail_reply.is_positive() {
        let _ = conn.rset().await;
        return envelope_problem(relay, "MAIL FROM", &mail_reply, rcpts);
    }

    let mut results: Vec<Option<RecipientResult>> = Vec::with_capacity(rcpts.len());
    let mut accepted = 0usize;
    for rcpt in rcpts {
        let reply = match conn.command(&format!("RCPT TO:<{rcpt}>\r\n"), t_rcpt, "rcpt").await {
            Ok(r) => r,
            Err(e) => return RelayAttempt::Failed(failure_from(&e)),
        };
        if reply.is_positive() {
            accepted += 1;
            results.push(None);
        } else {
            // A relay's per-recipient answer (suppressed, invalid, ...) is final
            // for that recipient; it is never a reason to fail over.
            results.push(Some(result_from(rcpt, &reply, &host)));
        }
    }
    if accepted == 0 {
        let _ = conn.rset().await;
        return RelayAttempt::Done(results.into_iter().flatten().collect());
    }

    let data_reply = match conn.command("DATA\r\n", t_data, "data").await {
        Ok(r) => r,
        Err(e) => return RelayAttempt::Failed(failure_from(&e)),
    };
    if data_reply.code != 354 {
        let _ = conn.rset().await;
        return envelope_problem(relay, "DATA", &data_reply, rcpts);
    }

    let stuffed = dot_stuff(raw);
    for chunk in stuffed.chunks(64 * 1024) {
        if let Err(e) = conn.write_all(chunk, conn.timeouts.data_block, "data block").await {
            return RelayAttempt::Failed(failure_from(&e));
        }
    }
    if let Err(e) = conn.write_all(b".\r\n", conn.timeouts.data_block, "data terminator").await {
        return RelayAttempt::Failed(failure_from(&e));
    }
    let final_reply = match conn.read(conn.timeouts.data_term, "data termination").await {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("{relay}: connection lost after end-of-data ({e}); delivery state unknown");
            return RelayAttempt::Ambiguous(
                rcpts
                    .iter()
                    .map(|r| RecipientResult {
                        rcpt: r.clone(),
                        code: 451,
                        enhanced: Some("4.4.2".into()),
                        message: msg.clone(),
                        outcome: DeliveryOutcome::Deferred,
                        remote_host: Some(host.clone()),
                    })
                    .collect(),
            );
        }
    };
    if !final_reply.is_positive() {
        return envelope_problem(relay, "end-of-data", &final_reply, rcpts);
    }
    conn.messages_sent += 1;
    conn.last_used = std::time::Instant::now();
    RelayAttempt::Done(
        results
            .into_iter()
            .zip(rcpts.iter())
            .map(|(r, rcpt)| r.unwrap_or_else(|| result_from(rcpt, &final_reply, &host)))
            .collect(),
    )
}
