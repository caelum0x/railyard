//! Wire models for the Email Delivery (`20170907`) and Limits (`20190729`)
//! APIs. Only the fields we use; unknown fields are ignored.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailDomain {
    pub id: String,
    pub name: String,
    pub compartment_id: String,
    pub lifecycle_state: String,
    #[serde(default)]
    pub active_dkim_id: Option<String>,
    #[serde(default)]
    pub is_spf: Option<bool>,
    /// `NONE`, `DOMAINID` or `OTHER`.
    #[serde(default)]
    pub domain_verification_status: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub time_created: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateEmailDomainDetails<'a> {
    pub name: &'a str,
    pub compartment_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dkim {
    pub id: String,
    /// The selector.
    pub name: String,
    pub email_domain_id: String,
    pub lifecycle_state: String,
    /// `<selector>._domainkey.<domain>`: the record the customer creates.
    #[serde(default)]
    pub dns_subdomain_name: Option<String>,
    /// CNAME target (preferred setup).
    #[serde(default)]
    pub cname_record_value: Option<String>,
    /// TXT alternative to the CNAME.
    #[serde(default)]
    pub txt_record_value: Option<String>,
    #[serde(default)]
    pub key_length: Option<u32>,
    #[serde(default)]
    pub is_imported: Option<bool>,
    #[serde(default)]
    pub lifecycle_details: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDkimDetails<'a> {
    pub email_domain_id: &'a str,
    /// Selector. Must differ per region when a domain is managed in several.
    pub name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sender {
    pub id: String,
    pub email_address: String,
    pub compartment_id: String,
    pub lifecycle_state: String,
    #[serde(default)]
    pub email_domain_id: Option<String>,
    #[serde(default)]
    pub is_spf: Option<bool>,
    #[serde(default)]
    pub time_created: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSenderDetails<'a> {
    pub compartment_id: &'a str,
    pub email_address: &'a str,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailReturnPath {
    pub id: String,
    /// Fully qualified return-path subdomain, e.g. `bounce.scribase.com`.
    pub name: String,
    pub parent_resource_id: String,
    pub lifecycle_state: String,
    #[serde(default)]
    pub dns_subdomain_name: Option<String>,
    #[serde(default)]
    pub cname_record_value: Option<String>,
    #[serde(default)]
    pub lifecycle_details: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateEmailReturnPathDetails<'a> {
    pub parent_resource_id: &'a str,
    pub name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suppression {
    pub id: String,
    pub email_address: String,
    pub compartment_id: String,
    /// `UNKNOWN | HARDBOUNCE | COMPLAINT | MANUAL | SOFTBOUNCE | UNSUBSCRIBE`
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub time_created: Option<String>,
    #[serde(default)]
    pub time_last_suppressed: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub error_detail: Option<String>,
    #[serde(default)]
    pub error_source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSuppressionDetails<'a> {
    /// Must be the tenancy OCID.
    pub compartment_id: &'a str,
    pub email_address: &'a str,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    pub compartment_id: String,
    pub http_submit_endpoint: String,
    pub smtp_submit_endpoint: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitValue {
    pub name: String,
    #[serde(default)]
    pub scope_type: Option<String>,
    #[serde(default)]
    pub availability_domain: Option<String>,
    #[serde(default)]
    pub value: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitDefinition {
    pub name: String,
    #[serde(default)]
    pub service_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub scope_type: Option<String>,
}
