//! Persistence: Postgres (`inb_*` tables) or a directory of files.

use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use crate::arf::ArfReport;
use crate::config::Storage;
use crate::dmarc_report::DmarcAggregate;
use crate::error::InboundError;
use crate::sink::{BounceDetail, ComplaintDetail, ReceivedMessage};
use crate::tlsrpt_in::TlsRptReport;

pub enum Store {
    Postgres(PgPool),
    Dir(PathBuf),
    None,
}

fn write_json(dir: &Path, sub: &str, name: &str, value: &impl serde::Serialize) -> Result<String, InboundError> {
    let folder = dir.join(sub);
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(format!("{name}.json"));
    let json = serde_json::to_vec_pretty(value).map_err(|e| InboundError::Storage(e.to_string()))?;
    std::fs::write(&path, json)?;
    Ok(path.display().to_string())
}

fn stamp() -> String {
    Utc::now().format("%Y%m%dT%H%M%S%.3fZ").to_string()
}

impl Store {
    pub async fn init(storage: &Storage) -> Result<Self, InboundError> {
        match storage {
            Storage::Postgres(url) => {
                let pool = PgPoolOptions::new().max_connections(8).connect(url).await?;
                // Own bookkeeping table so these migrations coexist with
                // mail-core's and mail-mta's in the same database.
                let mut migrator = sqlx::migrate!("./migrations");
                migrator.dangerous_set_table_name("_inb_migrations");
                migrator.run(&pool).await?;
                Ok(Store::Postgres(pool))
            }
            Storage::Dir(dir) => {
                std::fs::create_dir_all(dir)?;
                Ok(Store::Dir(dir.clone()))
            }
            Storage::None => Ok(Store::None),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Store::Postgres(_) => "postgres".into(),
            Store::Dir(d) => format!("dir:{}", d.display()),
            Store::None => "none".into(),
        }
    }

    /// Stores the raw message; returns where it went.
    pub async fn store_message(&self, msg: &ReceivedMessage, kind: &str) -> Result<Option<String>, InboundError> {
        match self {
            Store::None => Ok(None),
            Store::Dir(dir) => {
                let folder = dir.join("messages");
                std::fs::create_dir_all(&folder)?;
                let eml = folder.join(format!("{}.eml", msg.id));
                std::fs::write(&eml, &msg.raw)?;
                let meta = serde_json::json!({ "kind": kind, "message": msg });
                write_json(dir, "messages", &msg.id, &meta)?;
                Ok(Some(eml.display().to_string()))
            }
            Store::Postgres(pool) => {
                let dkim = serde_json::to_string(&msg.auth.dkim).map_err(|e| InboundError::Storage(e.to_string()))?;
                sqlx::query(
                    "INSERT INTO inb_messages (id, kind, domain, mail_from, rcpt_to, remote_ip, helo, tls, spf, dkim, dmarc, arc, \
                     auth_results, from_header, subject, message_id, size, raw) \
                     VALUES ($1::uuid, $2, $3, $4, $5, $6::inet, $7, $8, $9, $10::jsonb, $11, $12, $13, $14, $15, $16, $17, $18)",
                )
                .bind(&msg.id)
                .bind(kind)
                .bind(&msg.domain)
                .bind(&msg.mail_from)
                .bind(&msg.rcpt_to)
                .bind(msg.remote_ip.to_string())
                .bind(&msg.helo)
                .bind(msg.tls)
                .bind(&msg.auth.spf)
                .bind(dkim)
                .bind(&msg.auth.dmarc)
                .bind(&msg.auth.arc)
                .bind(&msg.auth.header)
                .bind(&msg.from_header)
                .bind(&msg.subject)
                .bind(&msg.message_id)
                .bind(i32::try_from(msg.size).unwrap_or(i32::MAX))
                .bind(&msg.raw)
                .execute(pool)
                .await?;
                Ok(Some(format!("pg:inb_messages:{}", msg.id)))
            }
        }
    }

    pub async fn store_bounce(&self, mail_id: &str, hard: bool, d: &BounceDetail) -> Result<(), InboundError> {
        match self {
            Store::None => Ok(()),
            Store::Dir(dir) => {
                let value = serde_json::json!({ "mail_id": mail_id, "hard": hard, "detail": d });
                write_json(dir, "bounces", &format!("{}-{mail_id}", stamp()), &value).map(|_| ())
            }
            Store::Postgres(pool) => {
                sqlx::query(
                    "INSERT INTO inb_bounces (mail_id, hard, recipient, action, status, diagnostic, remote_mta, reporting_mta, reporter_ip) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::inet)",
                )
                .bind(mail_id)
                .bind(hard)
                .bind(&d.recipient)
                .bind(&d.action)
                .bind(&d.status)
                .bind(&d.diagnostic)
                .bind(&d.remote_mta)
                .bind(&d.reporting_mta)
                .bind(d.reporter_ip.to_string())
                .execute(pool)
                .await?;
                Ok(())
            }
        }
    }

    pub async fn store_complaint(&self, mail_id: Option<&str>, d: &ComplaintDetail, report: &ArfReport) -> Result<(), InboundError> {
        match self {
            Store::None => Ok(()),
            Store::Dir(dir) => {
                let value = serde_json::json!({ "mail_id": mail_id, "detail": d, "version": report.version });
                write_json(dir, "complaints", &format!("{}-{}", stamp(), mail_id.unwrap_or("unknown")), &value).map(|_| ())
            }
            Store::Postgres(pool) => {
                sqlx::query(
                    "INSERT INTO inb_complaints (mail_id, feedback_type, user_agent, source_ip, original_mail_from, original_rcpt_to, \
                     arrival_date, reported_domain, original_message_id, reporter) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                )
                .bind(mail_id)
                .bind(&d.feedback_type)
                .bind(&d.user_agent)
                .bind(&d.source_ip)
                .bind(&d.original_mail_from)
                .bind(&d.original_rcpt_to)
                .bind(&d.arrival_date)
                .bind(&d.reported_domain)
                .bind(&d.original_message_id)
                .bind(&d.reporter)
                .execute(pool)
                .await?;
                Ok(())
            }
        }
    }

    /// Stores the report, its rows, and rolls per-domain pass/fail into `inb_dmarc_domain_stats`.
    pub async fn store_dmarc(&self, report: &DmarcAggregate) -> Result<(), InboundError> {
        let stats = report.stats();
        match self {
            Store::None => Ok(()),
            Store::Dir(dir) => {
                let value = serde_json::json!({ "report": report, "stats": stats });
                let name = format!("{}-{}-{}", stamp(), report.org_name.replace(['/', ' '], "_"), report.report_id);
                write_json(dir, "dmarc", &name, &value).map(|_| ())
            }
            Store::Postgres(pool) => {
                let begin = Utc.timestamp_opt(report.begin, 0).single().unwrap_or_else(Utc::now);
                let end = Utc.timestamp_opt(report.end, 0).single().unwrap_or_else(Utc::now);
                let mut tx = pool.begin().await?;
                let row: Option<(i64,)> = sqlx::query_as(
                    "INSERT INTO inb_dmarc_reports (org_name, email, report_id, domain, begin_at, end_at, policy_p, policy_sp, adkim, aspf, pct, \
                     total, pass_count, fail_count, raw_xml) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
                     ON CONFLICT (org_name, report_id) DO NOTHING RETURNING id",
                )
                .bind(&report.org_name)
                .bind(&report.email)
                .bind(&report.report_id)
                .bind(&report.domain)
                .bind(begin)
                .bind(end)
                .bind(&report.policy)
                .bind(&report.subdomain_policy)
                .bind(&report.adkim)
                .bind(&report.aspf)
                .bind(report.pct.map(|p| p as i32))
                .bind(stats.total as i64)
                .bind(stats.pass as i64)
                .bind(stats.fail as i64)
                .bind(&report.raw_xml)
                .fetch_optional(&mut *tx)
                .await?;
                let Some((report_pk,)) = row else {
                    tracing::info!(org = %report.org_name, report_id = %report.report_id, "duplicate DMARC report ignored");
                    return tx.commit().await.map_err(Into::into);
                };
                for r in &report.records {
                    let auth_dkim = serde_json::to_string(&r.auth_dkim).map_err(|e| InboundError::Storage(e.to_string()))?;
                    let auth_spf = serde_json::to_string(&r.auth_spf).map_err(|e| InboundError::Storage(e.to_string()))?;
                    sqlx::query(
                        "INSERT INTO inb_dmarc_records (report_id, source_ip, count, disposition, dkim_eval, spf_eval, header_from, envelope_from, auth_dkim, auth_spf) \
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::jsonb, $10::jsonb)",
                    )
                    .bind(report_pk)
                    .bind(&r.source_ip)
                    .bind(r.count as i64)
                    .bind(&r.disposition)
                    .bind(&r.dkim_eval)
                    .bind(&r.spf_eval)
                    .bind(&r.header_from)
                    .bind(&r.envelope_from)
                    .bind(auth_dkim)
                    .bind(auth_spf)
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query(
                    "INSERT INTO inb_dmarc_domain_stats (domain, day, total, pass_count, fail_count, dkim_pass, spf_pass, reports) \
                     VALUES ($1, $2::date, $3, $4, $5, $6, $7, 1) \
                     ON CONFLICT (domain, day) DO UPDATE SET total = inb_dmarc_domain_stats.total + EXCLUDED.total, \
                     pass_count = inb_dmarc_domain_stats.pass_count + EXCLUDED.pass_count, \
                     fail_count = inb_dmarc_domain_stats.fail_count + EXCLUDED.fail_count, \
                     dkim_pass = inb_dmarc_domain_stats.dkim_pass + EXCLUDED.dkim_pass, \
                     spf_pass = inb_dmarc_domain_stats.spf_pass + EXCLUDED.spf_pass, \
                     reports = inb_dmarc_domain_stats.reports + 1, updated_at = now()",
                )
                .bind(&report.domain)
                .bind(begin.date_naive())
                .bind(stats.total as i64)
                .bind(stats.pass as i64)
                .bind(stats.fail as i64)
                .bind(stats.dkim_pass as i64)
                .bind(stats.spf_pass as i64)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok(())
            }
        }
    }

    pub async fn store_tlsrpt(&self, report: &TlsRptReport) -> Result<(), InboundError> {
        let (ok, failed) = report.totals();
        match self {
            Store::None => Ok(()),
            Store::Dir(dir) => {
                let name = format!("{}-{}-{}", stamp(), report.organization_name.replace(['/', ' '], "_"), report.report_id.replace('/', "_"));
                write_json(dir, "tlsrpt", &name, report).map(|_| ())
            }
            Store::Postgres(pool) => {
                let raw = serde_json::to_string(&report.raw).map_err(|e| InboundError::Storage(e.to_string()))?;
                sqlx::query(
                    "INSERT INTO inb_tlsrpt_reports (org_name, report_id, domain, start_at, end_at, success_count, failure_count, report) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb)",
                )
                .bind(&report.organization_name)
                .bind(&report.report_id)
                .bind(report.domain())
                .bind(&report.start_datetime)
                .bind(&report.end_datetime)
                .bind(ok as i64)
                .bind(failed as i64)
                .bind(raw)
                .execute(pool)
                .await?;
                Ok(())
            }
        }
    }
}
