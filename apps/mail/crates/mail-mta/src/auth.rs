//! SMTP AUTH (RFC 4954) for submission relays: PLAIN (RFC 4616) preferred,
//! LOGIN as the fallback some relays still require. Credentials are never
//! sent over cleartext unless the caller explicitly allows it (local sinks).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

use crate::client::SmtpConnection;
use crate::error::SmtpError;

impl SmtpConnection {
    /// Authenticates with the best mechanism the server offered.
    pub async fn authenticate(
        &mut self,
        username: &str,
        password: &str,
        allow_cleartext: bool,
    ) -> Result<(), SmtpError> {
        if !self.tls_active && !allow_cleartext {
            return Err(SmtpError::Protocol(
                "refusing to send credentials over a cleartext connection".into(),
            ));
        }
        let mechs = &self.caps.auth_mechanisms;
        if mechs.iter().any(|m| m == "PLAIN") {
            self.auth_plain(username, password).await
        } else if mechs.iter().any(|m| m == "LOGIN") {
            self.auth_login(username, password).await
        } else if mechs.is_empty() {
            // Some relays only advertise AUTH after STARTTLS; try PLAIN anyway.
            self.auth_plain(username, password).await
        } else {
            Err(SmtpError::Protocol(format!(
                "server offers no supported AUTH mechanism (got {})",
                mechs.join(" ")
            )))
        }
    }

    async fn auth_plain(&mut self, username: &str, password: &str) -> Result<(), SmtpError> {
        let mut blob = Vec::with_capacity(username.len() + password.len() + 2);
        blob.push(0);
        blob.extend_from_slice(username.as_bytes());
        blob.push(0);
        blob.extend_from_slice(password.as_bytes());
        let line = format!("AUTH PLAIN {}\r\n", B64.encode(blob));
        let t = self.timeouts.mail;
        // Do not trace the command line: it carries the password.
        self.write_all(line.as_bytes(), t, "auth").await?;
        let reply = self.read(t, "auth").await?;
        if reply.code == 235 {
            return Ok(());
        }
        Err(SmtpError::Reply { phase: "auth", reply })
    }

    async fn auth_login(&mut self, username: &str, password: &str) -> Result<(), SmtpError> {
        let t = self.timeouts.mail;
        let reply = self.command("AUTH LOGIN\r\n", t, "auth").await?;
        if reply.code != 334 {
            return Err(SmtpError::Reply { phase: "auth", reply });
        }
        self.write_all(format!("{}\r\n", B64.encode(username)).as_bytes(), t, "auth").await?;
        let reply = self.read(t, "auth").await?;
        if reply.code != 334 {
            return Err(SmtpError::Reply { phase: "auth", reply });
        }
        self.write_all(format!("{}\r\n", B64.encode(password)).as_bytes(), t, "auth").await?;
        let reply = self.read(t, "auth").await?;
        if reply.code == 235 {
            return Ok(());
        }
        Err(SmtpError::Reply { phase: "auth", reply })
    }
}
