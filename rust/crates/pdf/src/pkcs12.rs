//! Reading uploaded signing certificates as `OpenSSL::PKCS12.new(der, password)` does in
//! `EsignSettingsController`: the certificate OpenSSL picks (the one matching the private
//! key) and its expiry, and the errors the settings form shows.

use x509_parser::prelude::{FromDer as _, X509Certificate};

/// Why a PKCS#12 file could not be read.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Pkcs12Error {
    /// The MAC does not match the password (`PKCS12_parse: mac verify failure`).
    #[error("PKCS12_parse: mac verify failure")]
    MacVerifyFailure,
    /// One complete ASN.1 value that is not a PKCS#12 structure: `d2i_PKCS12` fails and
    /// returns `NULL` (`PKCS12_parse: invalid null pkcs12 pointer`).
    #[error("PKCS12_parse: invalid null pkcs12 pointer")]
    NotPkcs12,
    /// Not even one complete ASN.1 value: OpenSSL's `asn1_d2i_read_bio` fails before
    /// decoding, Ruby keeps its empty `PKCS12` object, and parsing it fails
    /// (`PKCS12_parse: parse error`).
    #[error("PKCS12_parse: parse error")]
    Unreadable,
    /// A file OpenSSL may read where this reader cannot tell what it would do.
    #[error("{0}")]
    Unsupported(String),
}

/// What the settings page shows of a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkcs12Info {
    /// `pkcs.certificate.not_after` as a Unix time; `None` when OpenSSL has no
    /// certificate (no private key, or no certificate matching it).
    pub not_after: Option<i64>,
}

/// `OpenSSL::PKCS12.new(data, password)` reads the first ASN.1 value of `data` (anything
/// after it is ignored). Returns that value's length.
pub fn first_value_len(data: &[u8]) -> Result<usize, Pkcs12Error> {
    match read_header(data, 0, false) {
        Header::Value { end, .. } => Ok(end),
        Header::Indefinite => Err(Pkcs12Error::Unsupported(
            "Certificates with indefinite-length (BER) encoding are not supported yet".into(),
        )),
        Header::Invalid => Err(Pkcs12Error::Unreadable),
    }
}

/// `OpenSSL::PKCS12.new(data, password)`.
pub fn inspect(data: &[u8], password: &str) -> Result<Pkcs12Info, Pkcs12Error> {
    let der = &data[..first_value_len(data)?];
    if !pfx_shape(der) {
        if der.first() == Some(&0x30) && !is_der(der) && lenient_tree(der) {
            return Err(Pkcs12Error::Unsupported(
                "Certificates in BER encoding are not supported yet".into(),
            ));
        }
        return Err(Pkcs12Error::NotPkcs12);
    }
    if !is_der(der) {
        return Err(Pkcs12Error::Unsupported(
            "Certificates that are not DER encoded (OpenSSL re-encodes them) are not supported yet"
                .into(),
        ));
    }
    let archive = match p12_keystore::Pkcs12Archive::from_pkcs12(der, password) {
        Ok(archive) => archive,
        Err(p12_keystore::error::Error::MacError(_)) if password.is_empty() => {
            // OpenSSL then retries the MAC without a password (`NULL`), which this reader
            // cannot do.
            return Err(Pkcs12Error::Unsupported(
                "Certificates whose MAC does not use an empty password are not supported yet"
                    .into(),
            ));
        }
        Err(p12_keystore::error::Error::MacError(_)) => return Err(Pkcs12Error::MacVerifyFailure),
        Err(err) => {
            return Err(Pkcs12Error::Unsupported(format!(
                "Reading this certificate ({err}) is not supported yet"
            )));
        }
    };
    if archive.keys.is_empty() {
        return Ok(Pkcs12Info { not_after: None });
    }
    let key = match crate::edit::sign::SigningKey::from_pkcs12(der, password) {
        Ok(key) => key,
        Err(crate::edit::EditError::Unsupported(what))
            if what.contains("without its certificate") =>
        {
            return Ok(Pkcs12Info { not_after: None });
        }
        Err(_) => {
            return Err(Pkcs12Error::Unsupported(
                "Certificates with non-RSA keys are not supported yet".into(),
            ));
        }
    };
    let (_, certificate) = X509Certificate::from_der(&key.certificate).map_err(|e| {
        Pkcs12Error::Unsupported(format!(
            "Reading this certificate ({e}) is not supported yet"
        ))
    })?;
    Ok(Pkcs12Info {
        not_after: Some(certificate.validity().not_after.timestamp()),
    })
}

/// `OpenSSL::X509::Certificate.new(pem).not_after` as a Unix time.
#[must_use]
pub fn pem_not_after(pem: &str) -> Option<i64> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).ok()?;
    let (_, certificate) = X509Certificate::from_der(&pem.contents).ok()?;
    Some(certificate.validity().not_after.timestamp())
}

enum Header {
    Value { content: usize, end: usize, tag: u8 },
    Indefinite,
    Invalid,
}

/// `ASN1_get_object` as `asn1_d2i_read_bio` uses it: any tag, short or long lengths of up
/// to eight bytes (non-minimal ones too), the content within `data`. With `der`, only the
/// minimal definite lengths DER allows.
fn read_header(data: &[u8], pos: usize, der: bool) -> Header {
    let Some(&tag) = data.get(pos) else {
        return Header::Invalid;
    };
    let mut pos = pos + 1;
    if tag & 0x1f == 0x1f {
        loop {
            let Some(&byte) = data.get(pos) else {
                return Header::Invalid;
            };
            pos += 1;
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    let Some(&first) = data.get(pos) else {
        return Header::Invalid;
    };
    pos += 1;
    let len = match first {
        0..0x80 => usize::from(first),
        0x80 => {
            return if der || tag & 0x20 == 0 {
                Header::Invalid
            } else {
                Header::Indefinite
            };
        }
        _ => {
            let count = usize::from(first & 0x7f);
            if count > 8 || (der && (count > 4 || data.get(pos) == Some(&0))) {
                return Header::Invalid;
            }
            let mut len = 0usize;
            for _ in 0..count {
                let Some(&byte) = data.get(pos) else {
                    return Header::Invalid;
                };
                len = len.checked_shl(8).unwrap_or(usize::MAX) | usize::from(byte);
                pos += 1;
            }
            if der && len < 0x80 {
                return Header::Invalid;
            }
            len
        }
    };
    match pos.checked_add(len) {
        Some(end) if end <= data.len() => Header::Value {
            content: pos,
            end,
            tag,
        },
        _ => Header::Invalid,
    }
}

/// The children of a constructed DER value, as `(tag, content, end)`.
fn children(data: &[u8], start: usize, end: usize) -> Option<Vec<(u8, usize, usize)>> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos < end {
        let Header::Value {
            content,
            end: next,
            tag,
        } = read_header(&data[..end], pos, true)
        else {
            return None;
        };
        out.push((tag, content, next));
        pos = next;
    }
    Some(out)
}

/// Whether `der` has the shape OpenSSL decodes as a `PKCS12`: `SEQUENCE { INTEGER,
/// ContentInfo { OID, [0] EXPLICIT ... }, MacData OPTIONAL }`.
fn pfx_shape(der: &[u8]) -> bool {
    let Header::Value {
        content,
        end,
        tag: 0x30,
    } = read_header(der, 0, true)
    else {
        return false;
    };
    let Some(parts) = children(der, content, end) else {
        return false;
    };
    let content_info = |(tag, start, end): (u8, usize, usize)| {
        tag == 0x30
            && children(der, start, end).is_some_and(|c| {
                matches!(c.as_slice(), [(0x06, _, _)] | [(0x06, _, _), (0xa0, _, _)])
            })
    };
    let mac_data = |(tag, start, end): (u8, usize, usize)| {
        tag == 0x30
            && children(der, start, end).is_some_and(|c| match c.as_slice() {
                [(0x30, ds, de), (0x04, _, _), rest @ ..] => {
                    matches!(rest, [] | [(0x02, _, _)])
                        && children(der, *ds, *de)
                            .is_some_and(|d| matches!(d.as_slice(), [(0x30, _, _), (0x04, _, _)]))
                }
                _ => false,
            })
    };
    match parts.as_slice() {
        [(0x02, _, _), info] => content_info(*info),
        [(0x02, _, _), info, mac] => content_info(*info) && mac_data(*mac),
        _ => false,
    }
}

/// Whether `data` reads as nested BER values (definite or indefinite lengths), so that a
/// structure DER rejects may still be one OpenSSL decodes.
fn lenient_tree(data: &[u8]) -> bool {
    fn walk(data: &[u8], mut pos: usize, end: usize, depth: usize) -> Option<usize> {
        if depth > 32 {
            return None;
        }
        while pos < end {
            if data.get(pos..pos + 2) == Some(&[0, 0]) {
                return Some(pos + 2);
            }
            match read_header(&data[..end], pos, false) {
                Header::Value {
                    content,
                    end: next,
                    tag,
                } => {
                    if tag & 0x20 != 0 {
                        walk(data, content, next, depth + 1)?;
                    }
                    pos = next;
                }
                Header::Indefinite => {
                    let mut header_end = pos + 1;
                    while data.get(header_end) != Some(&0x80) {
                        header_end += 1;
                    }
                    pos = walk(data, header_end + 1, end, depth + 1)?;
                }
                Header::Invalid => return None,
            }
        }
        Some(pos)
    }
    walk(data, 0, data.len(), 0).is_some()
}

/// Reads one TLV at `pos` with DER length rules: `(content start, content end, tag)`.
fn read_tlv(data: &[u8], pos: usize) -> Option<(usize, usize, u8)> {
    match read_header(data, pos, true) {
        Header::Value { content, end, tag } => Some((content, end, tag)),
        _ => None,
    }
}

/// Whether `data` is one DER value whose constructed parts are DER too, so that
/// OpenSSL's `i2d_PKCS12` writes it back unchanged (`pkcs.to_der`). BER inputs
/// (indefinite lengths, constructed strings) are re-encoded by OpenSSL.
#[must_use]
pub fn is_der(data: &[u8]) -> bool {
    fn walk(data: &[u8], start: usize, end: usize) -> bool {
        let mut pos = start;
        while pos < end {
            let Some((content, next, tag)) = read_tlv(&data[..end], pos) else {
                return false;
            };
            let constructed = tag & 0x20 != 0;
            // Constructed OCTET/BIT/character strings only exist in BER.
            let string =
                matches!(tag & 0x1f, 0x03 | 0x04 | 0x0c | 0x13 | 0x16 | 0x1e) && tag & 0xc0 == 0;
            if constructed && string {
                return false;
            }
            if constructed && !walk(data, content, next) {
                return false;
            }
            pos = next;
        }
        true
    }
    match read_tlv(data, 0) {
        Some((_, end, 0x30)) if end == data.len() => walk(data, 0, end),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_der() {
        assert!(!is_der(&[0x30, 0x80, 0x00, 0x00]));
        assert!(is_der(&[0x30, 0x03, 0x02, 0x01, 0x01]));
        assert!(!is_der(&[0x30, 0x81, 0x03, 0x02, 0x01, 0x01]));
        assert!(!is_der(&[0x30, 0x04, 0x24, 0x02, 0x04, 0x00]));
        assert_eq!(inspect(b"", "x"), Err(Pkcs12Error::Unreadable));
        assert_eq!(
            inspect(&[0x30, 0x82, 0x09], "x"),
            Err(Pkcs12Error::Unreadable)
        );
        assert_eq!(
            inspect(&[0x42, 0xda, 0x00], "x"),
            Err(Pkcs12Error::Unreadable)
        );
        assert_eq!(
            inspect(&[0x30, 0x03, 0x02, 0x01, 0x05], "x"),
            Err(Pkcs12Error::NotPkcs12)
        );
        assert_eq!(
            inspect(&[0xbd, 0x01, 0x00, 0x05], "x"),
            Err(Pkcs12Error::NotPkcs12)
        );
        assert_eq!(
            inspect(&b"not a certificate ".repeat(20), "x"),
            Err(Pkcs12Error::NotPkcs12)
        );
    }
}
