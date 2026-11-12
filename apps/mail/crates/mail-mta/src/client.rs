//! One SMTP client connection: connect (optionally from a bound source IP),
//! greeting, EHLO/HELO, STARTTLS, RSET and QUIT.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::TlsConnector;

use crate::config::SmtpTimeouts;
use crate::error::SmtpError;
use crate::reply::{read_reply, Reply};

pub trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}
pub type BoxStream = Box<dyn AsyncStream>;

/// Extensions advertised in the EHLO reply.
#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    pub pipelining: bool,
    pub starttls: bool,
    /// `Some(0)` means SIZE advertised without a limit.
    pub size: Option<usize>,
    pub eight_bit_mime: bool,
    pub smtputf8: bool,
    pub enhanced_status: bool,
    pub chunking: bool,
    /// SASL mechanisms from `AUTH PLAIN LOGIN ...` (upper-cased).
    pub auth_mechanisms: Vec<String>,
}

impl Capabilities {
    pub fn from_ehlo(reply: &Reply) -> Self {
        let mut caps = Capabilities::default();
        for line in reply.ehlo_keywords() {
            let mut parts = line.split_whitespace();
            let Some(keyword) = parts.next() else {
                continue;
            };
            match keyword.to_ascii_uppercase().as_str() {
                "PIPELINING" => caps.pipelining = true,
                "STARTTLS" => caps.starttls = true,
                "8BITMIME" => caps.eight_bit_mime = true,
                "SMTPUTF8" => caps.smtputf8 = true,
                "ENHANCEDSTATUSCODES" => caps.enhanced_status = true,
                "CHUNKING" => caps.chunking = true,
                "SIZE" => caps.size = Some(parts.next().and_then(|n| n.parse().ok()).unwrap_or(0)),
                "AUTH" => caps.auth_mechanisms.extend(parts.map(|m| m.to_ascii_uppercase())),
                _ => {}
            }
        }
        caps
    }
}

/// Connection parameters shared by every outbound session.
#[derive(Debug, Clone)]
pub struct ConnectParams {
    pub ehlo_hostname: String,
    pub source_ip: Option<IpAddr>,
    pub timeouts: SmtpTimeouts,
}

/// An established SMTP session with one remote MX.
pub struct SmtpConnection {
    pub(crate) io: BufReader<BoxStream>,
    pub caps: Capabilities,
    pub remote_host: String,
    pub remote_addr: SocketAddr,
    pub tls_active: bool,
    pub messages_sent: u32,
    pub last_used: Instant,
    pub(crate) timeouts: SmtpTimeouts,
    ehlo_hostname: String,
}

async fn open_tcp(
    addr: SocketAddr,
    source_ip: Option<IpAddr>,
    timeout: Duration,
) -> Result<TcpStream, SmtpError> {
    let socket = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4(),
        SocketAddr::V6(_) => TcpSocket::new_v6(),
    }
    .map_err(|e| SmtpError::io("socket", e))?;
    if let Some(ip) = source_ip {
        if ip.is_ipv4() == addr.is_ipv4() {
            socket
                .bind(SocketAddr::new(ip, 0))
                .map_err(|e| SmtpError::io("bind source ip", e))?;
        }
    }
    let stream = tokio::time::timeout(timeout, socket.connect(addr))
        .await
        .map_err(|_| SmtpError::Timeout("connect"))?
        .map_err(|e| SmtpError::io("connect", e))?;
    stream
        .set_nodelay(true)
        .map_err(|e| SmtpError::io("set_nodelay", e))?;
    Ok(stream)
}

impl SmtpConnection {
    /// Connects, reads the 220 greeting and completes EHLO (HELO fallback).
    pub async fn connect(
        addr: SocketAddr,
        host: &str,
        params: &ConnectParams,
    ) -> Result<Self, SmtpError> {
        let tcp = open_tcp(addr, params.source_ip, params.timeouts.connect).await?;
        Self::finish_connect(Box::new(tcp), addr, host, params, false).await
    }

    /// Implicit TLS (RFC 8314, port 465): the handshake happens before the
    /// greeting. Used for submission relays, never for MX delivery.
    pub async fn connect_implicit_tls(
        addr: SocketAddr,
        host: &str,
        params: &ConnectParams,
        tls: Arc<ClientConfig>,
    ) -> Result<Self, SmtpError> {
        let tcp = open_tcp(addr, params.source_ip, params.timeouts.connect).await?;
        let name = ServerName::try_from(host.trim_end_matches('.').to_owned())
            .map_err(|e| SmtpError::Tls(format!("invalid server name {host:?}: {e}")))?;
        let secured = tokio::time::timeout(params.timeouts.starttls, TlsConnector::from(tls).connect(name, tcp))
            .await
            .map_err(|_| SmtpError::Timeout("tls handshake"))?
            .map_err(|e| SmtpError::Tls(e.to_string()))?;
        Self::finish_connect(Box::new(secured), addr, host, params, true).await
    }

    async fn finish_connect(
        io: BoxStream,
        addr: SocketAddr,
        host: &str,
        params: &ConnectParams,
        tls_active: bool,
    ) -> Result<Self, SmtpError> {
        let mut conn = SmtpConnection {
            io: BufReader::new(io),
            caps: Capabilities::default(),
            remote_host: host.to_owned(),
            remote_addr: addr,
            tls_active,
            messages_sent: 0,
            last_used: Instant::now(),
            timeouts: params.timeouts.clone(),
            ehlo_hostname: params.ehlo_hostname.clone(),
        };
        let greeting = conn.read(params.timeouts.greeting, "greeting").await?;
        if greeting.code != 220 {
            return Err(SmtpError::Reply {
                phase: "greeting",
                reply: greeting,
            });
        }
        conn.ehlo().await?;
        Ok(conn)
    }

    pub(crate) async fn read(
        &mut self,
        timeout: Duration,
        phase: &'static str,
    ) -> Result<Reply, SmtpError> {
        read_reply(&mut self.io, timeout, phase).await
    }

    pub(crate) async fn write_all(
        &mut self,
        bytes: &[u8],
        timeout: Duration,
        phase: &'static str,
    ) -> Result<(), SmtpError> {
        tokio::time::timeout(timeout, async {
            self.io.get_mut().write_all(bytes).await?;
            self.io.get_mut().flush().await
        })
        .await
        .map_err(|_| SmtpError::Timeout(phase))?
        .map_err(|e| SmtpError::io(phase, e))
    }

    /// Sends one command line and reads its reply.
    pub(crate) async fn command(
        &mut self,
        line: &str,
        timeout: Duration,
        phase: &'static str,
    ) -> Result<Reply, SmtpError> {
        tracing::trace!(host = %self.remote_host, ">> {}", line.trim_end());
        self.write_all(line.as_bytes(), timeout, phase).await?;
        let reply = self.read(timeout, phase).await?;
        tracing::trace!(host = %self.remote_host, "<< {}", reply);
        Ok(reply)
    }

    async fn ehlo(&mut self) -> Result<(), SmtpError> {
        let t = self.timeouts.ehlo;
        let line = format!("EHLO {}\r\n", self.ehlo_hostname);
        let reply = self.command(&line, t, "ehlo").await?;
        if reply.is_positive() {
            self.caps = Capabilities::from_ehlo(&reply);
            return Ok(());
        }
        if reply.is_permanent() {
            let line = format!("HELO {}\r\n", self.ehlo_hostname);
            let reply = self.command(&line, t, "ehlo").await?;
            if reply.is_positive() {
                self.caps = Capabilities::default();
                return Ok(());
            }
            return Err(SmtpError::Reply {
                phase: "ehlo",
                reply,
            });
        }
        Err(SmtpError::Reply {
            phase: "ehlo",
            reply,
        })
    }

    /// Upgrades to TLS (RFC 3207) and re-issues EHLO over the secure channel.
    pub async fn starttls(
        &mut self,
        tls: Arc<ClientConfig>,
        server_name: &str,
    ) -> Result<(), SmtpError> {
        if !self.caps.starttls {
            return Err(SmtpError::TlsRequired);
        }
        let t = self.timeouts.starttls;
        let reply = self.command("STARTTLS\r\n", t, "starttls").await?;
        if reply.code != 220 {
            return Err(SmtpError::Reply {
                phase: "starttls",
                reply,
            });
        }
        let name = ServerName::try_from(server_name.trim_end_matches('.').to_owned())
            .map_err(|e| SmtpError::Tls(format!("invalid server name {server_name:?}: {e}")))?;
        let placeholder: BoxStream = Box::new(tokio::io::empty());
        let plain = std::mem::replace(&mut self.io, BufReader::new(placeholder)).into_inner();
        let secured = tokio::time::timeout(t, TlsConnector::from(tls).connect(name, plain))
            .await
            .map_err(|_| SmtpError::Timeout("tls handshake"))?
            .map_err(|e| SmtpError::Tls(e.to_string()))?;
        self.io = BufReader::new(Box::new(secured) as BoxStream);
        self.tls_active = true;
        // Capabilities must be re-learned after STARTTLS (RFC 3207 §4.2).
        self.caps = Capabilities::default();
        self.ehlo().await
    }

    pub async fn rset(&mut self) -> Result<(), SmtpError> {
        let t = self.timeouts.mail;
        let reply = self.command("RSET\r\n", t, "rset").await?;
        if reply.is_positive() {
            Ok(())
        } else {
            Err(SmtpError::Reply {
                phase: "rset",
                reply,
            })
        }
    }

    /// Polite close; errors are ignored because the session is over anyway.
    pub async fn quit(mut self) {
        let t = self.timeouts.quit;
        let _ = self.command("QUIT\r\n", t, "quit").await;
        let _ = self.io.get_mut().shutdown().await;
    }

    /// Whether this session may carry another message.
    pub fn is_reusable(&self, idle_ttl: Duration, max_messages: u32) -> bool {
        self.last_used.elapsed() < idle_ttl && self.messages_sent < max_messages
    }
}
