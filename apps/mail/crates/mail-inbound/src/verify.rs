//! SPF, DKIM, ARC and DMARC verification with the `mail-auth` library, plus
//! the `Authentication-Results` header we stamp on every message.

use std::net::IpAddr;
use std::sync::Arc;

use mail_auth_lib::dmarc::verify::DmarcParameters;
use mail_auth_lib::headers::HeaderWriter;
use mail_auth_lib::spf::verify::SpfParameters;
use mail_auth_lib::{AuthenticatedMessage, AuthenticationResults, MessageAuthenticator, Parameters, SpfOutput};

use crate::dns_cache::AuthCaches;
use crate::error::InboundError;
use crate::sink::AuthSummary;

pub struct Verifier {
    auth: MessageAuthenticator,
    caches: Arc<AuthCaches>,
    hostname: String,
}

impl Verifier {
    /// Uses the system resolver (`/etc/resolv.conf`).
    pub fn new(hostname: &str, caches: Arc<AuthCaches>) -> Result<Self, InboundError> {
        let auth = MessageAuthenticator::new_system_conf()
            .map_err(|e| InboundError::Resolver(e.to_string()))?;
        Ok(Verifier {
            auth,
            caches,
            hostname: hostname.to_owned(),
        })
    }

    fn spf_params<'x>(&'x self, ip: IpAddr, helo: &'x str, mail_from: &'x str) -> SpfParameters<'x> {
        if mail_from.is_empty() {
            SpfParameters::helo(ip, helo, &self.hostname)
        } else {
            SpfParameters::helo_and_mail_from(ip, helo, &self.hostname, mail_from)
        }
    }

    /// SPF needs the connecting MTA's IP. Over SMTP that is the peer; over
    /// the HTTPS ingest we usually do not have it, so SPF is `none` and
    /// DMARC is evaluated on DKIM alone.
    async fn spf(&self, remote_ip: Option<IpAddr>, helo: &str, mail_from: &str) -> SpfOutput {
        let Some(ip) = remote_ip else {
            return SpfOutput::default();
        };
        let caches: &AuthCaches = &self.caches;
        self.auth
            .verify_spf(Parameters::new(self.spf_params(ip, helo, mail_from)).with_cache(caches))
            .await
    }

    fn results_header(&self, remote_ip: Option<IpAddr>, helo: &str, mail_from: &str, spf: &SpfOutput) -> AuthenticationResults<'_> {
        let results = AuthenticationResults::new(&self.hostname);
        match remote_ip {
            Some(ip) => results.with_spf_result(spf, &self.spf_params(ip, helo, mail_from)),
            None => results,
        }
    }

    /// Runs every check and summarises the outcome. Never fails: an
    /// unparseable message yields `none` results.
    pub async fn verify(&self, raw: &[u8], remote_ip: Option<IpAddr>, helo: &str, mail_from: &str) -> AuthSummary {
        let caches: &AuthCaches = &self.caches;
        let spf = self.spf(remote_ip, helo, mail_from).await;
        let Some(message) = AuthenticatedMessage::parse(raw) else {
            let header = self
                .results_header(remote_ip, helo, mail_from, &spf)
                .to_header()
                .trim_end()
                .to_owned();
            return AuthSummary {
                spf: spf.result().to_string(),
                dkim: Vec::new(),
                dmarc: "none".into(),
                dmarc_policy: "none".into(),
                arc: "none".into(),
                header,
            };
        };
        let dkim = self
            .auth
            .verify_dkim(Parameters::new(&message).with_cache(caches))
            .await;
        let arc = self
            .auth
            .verify_arc(Parameters::new(&message).with_cache(caches))
            .await;
        let mail_from_domain = mail_from.rsplit_once('@').map(|(_, d)| d).unwrap_or(helo);
        let dmarc = self
            .auth
            .verify_dmarc(
                Parameters::new(DmarcParameters {
                    message: &message,
                    dkim_output: &dkim,
                    dkim2_output: None,
                    mail_from_domain,
                    spf_output: &spf,
                })
                .with_cache(caches),
            )
            .await;
        let header_from = message.first_from_address();
        let header = self
            .results_header(remote_ip, helo, mail_from, &spf)
            .with_dkim_results(&dkim, header_from)
            .with_arc_result(&arc, remote_ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)))
            .with_dmarc_result(&dmarc)
            .to_header()
            .trim_end()
            .to_owned();
        AuthSummary {
            spf: spf.result().to_string(),
            dkim: dkim
                .iter()
                .map(|d| {
                    let domain = d.signature().map(|s| s.d.clone()).unwrap_or_default();
                    (domain, d.result().to_string())
                })
                .collect(),
            dmarc: dmarc.result().to_string(),
            dmarc_policy: format!("{:?}", dmarc.policy()).to_lowercase(),
            arc: arc.result().to_string(),
            header,
        }
    }
}
