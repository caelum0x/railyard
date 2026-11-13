//! Attachment checks: executable and script types are refused by extension,
//! declared MIME type and magic bytes (API sends) or by the part headers
//! (raw SMTP submissions).

use base64::Engine;

use crate::error::{CoreError, Result};
use crate::model::Attachment;

/// File extensions never accepted (Gmail/Outlook block the same families).
pub const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe",
    "dll",
    "com",
    "bat",
    "cmd",
    "scr",
    "pif",
    "msi",
    "msp",
    "mst",
    "cpl",
    "msc",
    "hta",
    "jar",
    "jnlp",
    "js",
    "jse",
    "vbs",
    "vbe",
    "vb",
    "wsf",
    "wsh",
    "ws",
    "ps1",
    "ps1xml",
    "ps2",
    "psc1",
    "psc2",
    "reg",
    "lnk",
    "inf",
    "scf",
    "sct",
    "shb",
    "shs",
    "chm",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "apk",
    "appx",
    "app",
    "dmg",
    "pkg",
    "sh",
    "bash",
    "zsh",
    "csh",
    "run",
    "bin",
    "elf",
    "ade",
    "adp",
    "mde",
    "msh",
    "msh1",
    "msh2",
    "mshxml",
    "xbap",
    "gadget",
    "diagcab",
    "appinstaller",
    "library-ms",
    "settingcontent-ms",
    "url",
    "wsc",
    "cab",
    "ace",
    "arj",
];

/// MIME types that name an executable regardless of the file name.
pub const BLOCKED_CONTENT_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-executable",
    "application/x-dosexec",
    "application/vnd.microsoft.portable-executable",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-bat",
    "application/java-archive",
    "application/x-java-archive",
    "application/vnd.android.package-archive",
    "application/x-apple-diskimage",
    "application/x-ms-shortcut",
    "application/hta",
    "application/x-msi",
    "application/x-elf",
    "application/x-mach-binary",
    "text/javascript",
    "application/javascript",
    "application/x-javascript",
];

fn extension(filename: &str) -> Option<String> {
    let name = filename.trim().trim_end_matches('.');
    // `invoice.pdf  .exe` style padding: collapse spaces before the dot.
    let name = name.replace(' ', "");
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.is_empty() && ext.len() <= 16)
}

fn blocked_by_name(filename: &str) -> bool {
    extension(filename).is_some_and(|ext| BLOCKED_EXTENSIONS.contains(&ext.as_str()))
}

fn blocked_by_type(content_type: Option<&str>) -> bool {
    content_type
        .map(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .is_some_and(|ct| BLOCKED_CONTENT_TYPES.contains(&ct.as_str()))
}

/// PE (`MZ`), ELF, Mach-O (both endiannesses, fat) and `#!` scripts.
fn executable_magic(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
        || head.starts_with(b"\x7fELF")
        || head.starts_with(&[0xFE, 0xED, 0xFA, 0xCE])
        || head.starts_with(&[0xFE, 0xED, 0xFA, 0xCF])
        || head.starts_with(&[0xCE, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
        || head.starts_with(b"#!")
}

fn decode_head(b64: &str) -> Vec<u8> {
    // 16 base64 chars → 12 bytes, enough for every magic above.
    let prefix: String = b64
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(16)
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(&prefix)
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(prefix.trim_end_matches('='))
        })
        .unwrap_or_default()
}

fn refuse(filename: &str, why: &str) -> CoreError {
    CoreError::ContentBlocked(format!(
        "Attachment `{filename}` was refused: {why}. Executables and scripts cannot be sent; link to a download instead."
    ))
}

/// Refuse executable attachments on an API send.
pub fn check_attachments(attachments: &[Attachment]) -> Result<()> {
    for a in attachments {
        if blocked_by_name(&a.filename) {
            return Err(refuse(&a.filename, "executable or script file type"));
        }
        if blocked_by_type(a.content_type.as_deref()) {
            return Err(refuse(&a.filename, "executable content type"));
        }
        if executable_magic(&decode_head(&a.content)) {
            return Err(refuse(&a.filename, "the content is an executable"));
        }
    }
    Ok(())
}

/// Refuse executable parts in a finished RFC 5322 message by its
/// `Content-Type` / `Content-Disposition` part headers.
pub fn check_raw_parts(raw: &[u8]) -> Result<()> {
    let text = String::from_utf8_lossy(raw);
    for line in text.lines() {
        let lower = line.trim().to_ascii_lowercase();
        let is_part_header =
            lower.starts_with("content-type:") || lower.starts_with("content-disposition:");
        if !is_part_header {
            continue;
        }
        if let Some(ct) = lower.strip_prefix("content-type:") {
            if blocked_by_type(Some(ct.trim())) {
                return Err(refuse("(part)", "executable content type"));
            }
        }
        for key in ["filename=", "name="] {
            if let Some(idx) = lower.find(key) {
                let value = lower[idx + key.len()..]
                    .trim_start_matches('"')
                    .split(['"', ';'])
                    .next()
                    .unwrap_or("");
                if blocked_by_name(value) {
                    return Err(refuse(value, "executable or script file type"));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(name: &str, ct: Option<&str>, content: &str) -> Attachment {
        Attachment {
            filename: name.into(),
            content: content.into(),
            content_type: ct.map(str::to_string),
            cid: None,
        }
    }

    #[test]
    fn blocks_by_extension_type_and_magic() {
        let mz = base64::engine::general_purpose::STANDARD.encode(b"MZ\x90\x00\x03");
        assert!(check_attachments(&[att("setup.exe", None, "aGk=")]).is_err());
        assert!(check_attachments(&[att("invoice.pdf .exe", None, "aGk=")]).is_err());
        assert!(
            check_attachments(&[att("x.pdf", Some("application/x-msdownload"), "aGk=")]).is_err()
        );
        assert!(check_attachments(&[att("x.pdf", Some("application/pdf"), &mz)]).is_err());
        assert!(
            check_attachments(&[att("x.pdf", Some("application/pdf"), "JVBERi0xLjQK")]).is_ok()
        );
    }

    #[test]
    fn blocks_raw_part_headers() {
        let raw = b"From: a@b.co\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Disposition: attachment; filename=\"run.bat\"\r\n\r\nAAA\r\n--x--\r\n";
        assert!(check_raw_parts(raw).is_err());
        let ok = b"From: a@b.co\r\n\r\n--x\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\n\r\nAAA\r\n";
        assert!(check_raw_parts(ok).is_ok());
    }
}
