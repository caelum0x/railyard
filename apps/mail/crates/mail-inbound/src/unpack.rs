//! Report attachment extraction: finds candidate parts and unpacks
//! gzip / zip / plain payloads by magic bytes.

use std::io::{Cursor, Read};

use mail_parser::Message;

use crate::error::ReportError;

/// Hard limit on an unpacked report (DMARC XML from big senders is a few MB).
const MAX_UNPACKED: u64 = 32 * 1024 * 1024;

const REPORT_TYPES: &[(&str, &str)] = &[
    ("application", "zip"),
    ("application", "gzip"),
    ("application", "x-gzip"),
    ("application", "xml"),
    ("text", "xml"),
    ("application", "json"),
    ("application", "tlsrpt+gzip"),
    ("application", "tlsrpt+json"),
    ("application", "octet-stream"),
];

const REPORT_SUFFIXES: &[&str] = &[".zip", ".gz", ".xml", ".json"];

/// Decoded bodies of every part that could carry a report.
pub fn candidate_payloads(message: &Message<'_>) -> Vec<(Option<String>, Vec<u8>)> {
    let mut out = Vec::new();
    for part in message.parts() {
        if part.is_multipart() || part.is_message() {
            continue;
        }
        let name = part.attachment_name().map(str::to_lowercase);
        let by_type = part.content_type().is_some_and(|ct| {
            REPORT_TYPES.iter().any(|(t, s)| {
                ct.ctype().eq_ignore_ascii_case(t) && ct.subtype().is_some_and(|x| x.eq_ignore_ascii_case(s))
            })
        });
        let by_name = name
            .as_deref()
            .is_some_and(|n| REPORT_SUFFIXES.iter().any(|s| n.ends_with(s)));
        if by_type || by_name {
            out.push((name, part.decoded().into_owned()));
        }
    }
    out
}

fn read_limited(reader: impl Read) -> Result<Vec<u8>, ReportError> {
    let mut buf = Vec::new();
    reader
        .take(MAX_UNPACKED + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ReportError::Decompress(e.to_string()))?;
    if buf.len() as u64 > MAX_UNPACKED {
        return Err(ReportError::Decompress("unpacked report too large".into()));
    }
    Ok(buf)
}

/// Unpacks one payload into one or more documents (zip may hold several).
pub fn unpack(bytes: &[u8]) -> Result<Vec<Vec<u8>>, ReportError> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(vec![read_limited(flate2::read::MultiGzDecoder::new(bytes))?]);
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| ReportError::Decompress(format!("zip: {e}")))?;
        let mut docs = Vec::new();
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| ReportError::Decompress(format!("zip entry {i}: {e}")))?;
            if entry.is_dir() {
                continue;
            }
            docs.push(read_limited(entry)?);
        }
        if docs.is_empty() {
            return Err(ReportError::Decompress("zip archive is empty".into()));
        }
        return Ok(docs);
    }
    Ok(vec![bytes.to_vec()])
}

/// Every unpacked document whose content passes `looks_right`.
pub fn documents(message: &Message<'_>, looks_right: impl Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, ReportError> {
    let mut docs = Vec::new();
    let mut last_err = None;
    for (_, payload) in candidate_payloads(message) {
        match unpack(&payload) {
            Ok(unpacked) => docs.extend(unpacked.into_iter().filter(|d| looks_right(d))),
            Err(e) => last_err = Some(e),
        }
    }
    if docs.is_empty() {
        return Err(last_err.unwrap_or(ReportError::MissingPart("report attachment")));
    }
    Ok(docs)
}
