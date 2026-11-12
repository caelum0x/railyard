//! Message transmission on an established session: MAIL/RCPT/DATA with
//! PIPELINING (RFC 2920), SIZE (RFC 1870), 8BITMIME (RFC 6152),
//! SMTPUTF8 (RFC 6531) and dot-stuffing (RFC 5321 §4.5.2).

use mail_types::{DeliveryOutcome, Envelope, RecipientResult};

use crate::client::SmtpConnection;
use crate::error::SmtpError;
use crate::reply::Reply;

/// Converts a message to CRLF line endings and dot-stuffs it. The result
/// always ends with CRLF so `.\r\n` can be appended directly.
pub fn dot_stuff(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 64 + 8);
    for line in raw.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.first() == Some(&b'.') {
            out.push(b'.');
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    // `split` yields a trailing empty piece when the input ends with '\n';
    // drop the extra blank line that would create.
    if raw.last() == Some(&b'\n') {
        out.truncate(out.len() - 2);
    }
    out
}

fn needs_utf8(addr: &str) -> bool {
    !addr.is_ascii()
}

fn has_8bit(raw: &[u8]) -> bool {
    raw.iter().any(|&b| b >= 0x80)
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

impl SmtpConnection {
    fn mail_from_line(&self, envelope: &Envelope, raw: &[u8], utf8: bool) -> String {
        let mut line = format!("MAIL FROM:<{}>", envelope.mail_from);
        if self.caps.size.is_some() {
            line.push_str(&format!(" SIZE={}", raw.len()));
        }
        if self.caps.eight_bit_mime && has_8bit(raw) {
            line.push_str(" BODY=8BITMIME");
        }
        if utf8 {
            line.push_str(" SMTPUTF8");
        }
        line.push_str("\r\n");
        line
    }

    /// Sends one message to the envelope recipients. Each recipient gets its
    /// own result; a failed MAIL FROM or DATA applies to all of them.
    pub async fn send(
        &mut self,
        envelope: &Envelope,
        raw: &[u8],
    ) -> Result<Vec<RecipientResult>, SmtpError> {
        if let Some(limit) = self.caps.size.filter(|&l| l > 0) {
            if raw.len() > limit {
                return Err(SmtpError::TooLarge {
                    size: raw.len(),
                    limit,
                });
            }
        }
        let utf8 = needs_utf8(&envelope.mail_from) || envelope.rcpt_to.iter().any(|r| needs_utf8(r));
        if utf8 && !self.caps.smtputf8 {
            return Err(SmtpError::Utf8Unsupported);
        }
        let mail = self.mail_from_line(envelope, raw, utf8);
        let rcpts: Vec<String> = envelope
            .rcpt_to
            .iter()
            .map(|r| format!("RCPT TO:<{r}>\r\n"))
            .collect();
        let host = self.remote_host.clone();

        let (mail_reply, rcpt_replies, data_reply) = if self.caps.pipelining {
            self.pipelined_envelope(&mail, &rcpts).await?
        } else {
            self.sequential_envelope(&mail, &rcpts).await?
        };

        if !mail_reply.is_positive() {
            let _ = self.rset().await;
            return Ok(envelope
                .rcpt_to
                .iter()
                .map(|r| result_from(r, &mail_reply, &host))
                .collect());
        }
        let mut results: Vec<Option<RecipientResult>> = Vec::with_capacity(rcpts.len());
        let mut accepted = Vec::new();
        for (rcpt, reply) in envelope.rcpt_to.iter().zip(rcpt_replies.iter()) {
            if reply.is_positive() {
                accepted.push(rcpt.clone());
                results.push(None);
            } else {
                results.push(Some(result_from(rcpt, reply, &host)));
            }
        }
        let Some(data_reply) = data_reply else {
            // Sequential mode with no accepted recipient: DATA was never sent.
            let _ = self.rset().await;
            return Ok(results.into_iter().flatten().collect());
        };
        if accepted.is_empty() {
            let _ = self.rset().await;
            return Ok(results.into_iter().flatten().collect());
        }
        if data_reply.code != 354 {
            let _ = self.rset().await;
            return Ok(results
                .into_iter()
                .zip(envelope.rcpt_to.iter())
                .map(|(r, rcpt)| r.unwrap_or_else(|| result_from(rcpt, &data_reply, &host)))
                .collect());
        }
        let final_reply = self.send_body(raw).await?;
        self.messages_sent += 1;
        self.last_used = std::time::Instant::now();
        Ok(results
            .into_iter()
            .zip(envelope.rcpt_to.iter())
            .map(|(r, rcpt)| r.unwrap_or_else(|| result_from(rcpt, &final_reply, &host)))
            .collect())
    }

    /// RFC 2920: MAIL, all RCPTs and DATA in one write, then replies in order.
    async fn pipelined_envelope(
        &mut self,
        mail: &str,
        rcpts: &[String],
    ) -> Result<(Reply, Vec<Reply>, Option<Reply>), SmtpError> {
        let mut batch = String::with_capacity(mail.len() + rcpts.iter().map(String::len).sum::<usize>() + 8);
        batch.push_str(mail);
        for r in rcpts {
            batch.push_str(r);
        }
        batch.push_str("DATA\r\n");
        let t = self.timeouts.mail;
        self.write_all(batch.as_bytes(), t, "pipelined envelope").await?;
        let mail_reply = self.read(t, "mail").await?;
        let mut rcpt_replies = Vec::with_capacity(rcpts.len());
        for _ in rcpts {
            rcpt_replies.push(self.read(self.timeouts.rcpt, "rcpt").await?);
        }
        let data_reply = self.read(self.timeouts.data_init, "data").await?;
        Ok((mail_reply, rcpt_replies, Some(data_reply)))
    }

    async fn sequential_envelope(
        &mut self,
        mail: &str,
        rcpts: &[String],
    ) -> Result<(Reply, Vec<Reply>, Option<Reply>), SmtpError> {
        let mail_reply = self.command(mail, self.timeouts.mail, "mail").await?;
        if !mail_reply.is_positive() {
            return Ok((mail_reply, Vec::new(), None));
        }
        let mut rcpt_replies = Vec::with_capacity(rcpts.len());
        let mut any_ok = false;
        for r in rcpts {
            let reply = self.command(r, self.timeouts.rcpt, "rcpt").await?;
            any_ok |= reply.is_positive();
            rcpt_replies.push(reply);
        }
        if !any_ok {
            return Ok((mail_reply, rcpt_replies, None));
        }
        let data_reply = self.command("DATA\r\n", self.timeouts.data_init, "data").await?;
        Ok((mail_reply, rcpt_replies, Some(data_reply)))
    }

    async fn send_body(&mut self, raw: &[u8]) -> Result<Reply, SmtpError> {
        let stuffed = dot_stuff(raw);
        const CHUNK: usize = 64 * 1024;
        for chunk in stuffed.chunks(CHUNK) {
            self.write_all(chunk, self.timeouts.data_block, "data block").await?;
        }
        self.write_all(b".\r\n", self.timeouts.data_block, "data terminator").await?;
        let reply = self.read(self.timeouts.data_term, "data termination").await?;
        tracing::debug!(host = %self.remote_host, reply = %reply, "message transmitted");
        Ok(reply)
    }
}

/// Builds a result for recipients that never reached a server reply.
pub fn synthetic_result(rcpt: &str, code: u16, enhanced: &str, message: &str, host: Option<&str>) -> RecipientResult {
    let outcome = match code / 100 {
        2 => DeliveryOutcome::Delivered,
        5 => DeliveryOutcome::Bounced,
        _ => DeliveryOutcome::Deferred,
    };
    RecipientResult {
        rcpt: rcpt.to_owned(),
        code,
        enhanced: (!enhanced.is_empty()).then(|| enhanced.to_owned()),
        message: message.to_owned(),
        outcome,
        remote_host: host.map(str::to_owned),
    }
}
