//! `ActiveStorage::Blob#url` for the disk service (`DiskService#generate_url`) and
//! `ActiveStorage::DiskController#show`, which serves those URLs.
//!
//! The URL carries `ActiveStorage.verifier.generate({key, disposition, content_type,
//! service_name}, purpose: :blob_key, expires_in: service_urls_expire_in)`. Blobs on
//! cloud services get the blob proxy URL instead of a presigned one.

use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{Duration, Utc};
use loco_storage::Blob;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use crate::{errors::AppError, state::AppState};

/// `config.active_storage.service_urls_expire_in`.
pub const URLS_EXPIRE_IN_MINUTES: i64 = 240;

/// `ActiveStorage.content_types_allowed_inline`.
const ALLOWED_INLINE: &[&str] = &[
    "image/webp",
    "image/avif",
    "image/png",
    "image/gif",
    "image/jpeg",
    "image/tiff",
    "image/bmp",
    "image/vnd.adobe.photoshop",
    "image/vnd.microsoft.icon",
    "application/pdf",
];

/// `ActiveStorage.content_types_to_serve_as_binary`.
const SERVE_AS_BINARY: &[&str] = &[
    "text/html",
    "image/svg+xml",
    "application/postscript",
    "application/x-shockwave-flash",
    "text/xml",
    "application/xml",
    "application/xhtml+xml",
    "application/mathml+xml",
    "text/cache-manifest",
    "application/javascript",
    "text/javascript",
    "application/ecmascript",
    "text/ecmascript",
    "application/wasm",
];

/// RFC 5987 `attr-char`s, as `ActionDispatch::Http::ContentDisposition` keeps them.
const RFC5987: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// Path segments as `url_for` escapes the `*filename` glob.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

/// `ActionDispatch::Http::ContentDisposition.format`.
#[must_use]
pub fn content_disposition(disposition: &str, filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect::<String>()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "{disposition}; filename=\"{ascii}\"; filename*=UTF-8''{}",
        utf8_percent_encode(filename, RFC5987)
    )
}

/// `TRADITIONAL_ESCAPED_CHAR`: characters other than ASCII letters, digits, the space and
/// ``!#$+.^_`|~-`` are percent-escaped.
const TRADITIONAL: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b' ')
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// The `i18n.transliterate.rule`s of rails-i18n that differ from I18n's default
/// approximations, by language (`de-DE` falls back to `de`). `uk` has a Proc rule instead.
fn transliteration_rule(locale: &str, c: char) -> Option<&'static str> {
    match (locale.split('-').next().unwrap_or(locale), c) {
        ("de", 'ä') => Some("ae"),
        ("de", 'ü') => Some("ue"),
        ("de", 'ö') => Some("oe"),
        ("de", 'Ä') | ("fr" | "pt", 'Æ') => Some("Ae"),
        ("de", 'Ü') => Some("Ue"),
        ("de", 'Ö') | ("fr", 'Œ') => Some("Oe"),
        _ => None,
    }
}

/// `I18n.transliterate` in `locale`: the locale's rule, then the default approximations;
/// other non-ASCII characters become `?`. `None` for `uk`'s Proc rule (not ported).
fn i18n_transliterate(text: &str, locale: &str) -> Option<String> {
    if text.is_ascii() {
        return Some(text.to_owned());
    }
    if locale.split('-').next() == Some("uk") {
        return None;
    }
    Some(
        text.chars()
            .map(|c| {
                if let Some(rule) = transliteration_rule(locale, c) {
                    return rule.to_owned();
                }
                match c {
                    'Æ' => "AE".to_owned(),
                    'Þ' => "Th".to_owned(),
                    'ß' => "ss".to_owned(),
                    'ẞ' => "SS".to_owned(),
                    'æ' => "ae".to_owned(),
                    'þ' => "th".to_owned(),
                    'Ĳ' => "IJ".to_owned(),
                    'ĳ' => "ij".to_owned(),
                    'ŉ' => "'n".to_owned(),
                    'Ŋ' => "NG".to_owned(),
                    'ŋ' => "ng".to_owned(),
                    'Œ' => "OE".to_owned(),
                    'œ' => "oe".to_owned(),
                    c if c.is_ascii() => c.to_string(),
                    c => {
                        let mapped = loco_db::search::transliterate(&c.to_string());
                        if mapped.is_ascii() {
                            mapped
                        } else {
                            "?".to_owned()
                        }
                    }
                }
            })
            .collect(),
    )
}

/// `ActionDispatch::Http::ContentDisposition.format` as Rails 8.1's `send_data` writes it
/// in `locale`: the plain `filename` transliterated and percent-escaped. `None` when the
/// name needs a transliteration that is not ported.
#[must_use]
pub fn send_data_disposition(disposition: &str, filename: &str, locale: &str) -> Option<String> {
    Some(format!(
        "{disposition}; filename=\"{}\"; filename*=UTF-8''{}",
        utf8_percent_encode(&i18n_transliterate(filename, locale)?, TRADITIONAL),
        utf8_percent_encode(filename, RFC5987)
    ))
}

/// `Blob#content_type_for_serving` and `#forced_disposition_for_serving`.
fn serving(blob: &Blob) -> (String, &'static str) {
    let content_type = blob
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    let binary = SERVE_AS_BINARY.contains(&content_type.as_str());
    let content_type = if binary {
        "application/octet-stream".to_owned()
    } else {
        content_type
    };
    let disposition = if binary || !ALLOWED_INLINE.contains(&content_type.as_str()) {
        "attachment"
    } else {
        "inline"
    };
    (content_type, disposition)
}

/// `blob.url` (a loaded blob, with its uuid ensured for the proxy fallback). `origin` is
/// the request's base URL (`ActiveStorage::Current.url_options`).
#[must_use]
pub fn blob_url(state: &AppState, origin: &str, blob: &Blob) -> String {
    if !state.storage.is_disk(&blob.service_name) {
        return crate::files::url_for(
            state,
            blob.uuid.as_deref().unwrap_or_default(),
            &blob.filename,
            None,
        );
    }
    let (content_type, disposition) = serving(blob);
    let token = state.secrets.active_storage_verifier.generate(
        &json!({
            "key": blob.key,
            "disposition": content_disposition(disposition, &blob.filename),
            "content_type": content_type,
            "service_name": blob.service_name,
        }),
        Some("blob_key"),
        Some(Utc::now() + Duration::minutes(URLS_EXPIRE_IN_MINUTES)),
    );
    format!(
        "{origin}/disk/{token}/{}",
        utf8_percent_encode(&blob.filename, PATH)
    )
}

/// `GET /disk/:encoded_key/*filename` (Rails sets `active_storage.routes_prefix = ''`).
pub async fn show(
    State(state): State<AppState>,
    Path((encoded_key, _filename)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let Ok(key) = state
        .secrets
        .active_storage_verifier
        .verify(&encoded_key, Some("blob_key"))
    else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let field = |name: &str| key.get(name).and_then(Value::as_str).unwrap_or_default();
    let service_name = match field("service_name") {
        "" => state.storage.default_service(),
        name => name.to_owned(),
    };
    let data = match state
        .storage
        .download_key(&service_name, field("key"))
        .await
    {
        Ok(data) => data,
        Err(err) if err.is_not_found() => return Ok(StatusCode::NOT_FOUND.into_response()),
        Err(err) => return Err(err.into()),
    };
    let mut response = data.into_response();
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, field("content_type")),
        (header::CONTENT_DISPOSITION, field("disposition")),
        (header::CACHE_CONTROL, "public, max-age=31536000"),
    ] {
        if let Ok(value) = HeaderValue::from_str(value)
            && !value.is_empty()
        {
            headers.insert(name, value);
        }
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_send_data_dispositions_like_rails() {
        // Rails 8.1's header for `send_data(…, filename: 'Export, "Two" Pärty.csv')`.
        assert_eq!(
            send_data_disposition("attachment", "Export, \"Two\" Pärty.csv", "en-US").as_deref(),
            Some(
                "attachment; filename=\"Export%2C %22Two%22 Party.csv\"; \
                 filename*=UTF-8''Export%2C%20%22Two%22%20P%C3%A4rty.csv"
            )
        );
        assert_eq!(
            send_data_disposition("attachment", "Export Pärty.csv", "de-DE").as_deref(),
            Some(
                "attachment; filename=\"Export Paerty.csv\"; filename*=UTF-8''Export%20P%C3%A4rty.csv"
            )
        );
        assert_eq!(
            send_data_disposition("attachment", "Straße 日本.xlsx", "en").as_deref(),
            Some(
                "attachment; filename=\"Strasse %3F%3F.xlsx\"; \
                 filename*=UTF-8''Stra%C3%9Fe%20%E6%97%A5%E6%9C%AC.xlsx"
            )
        );
        assert_eq!(send_data_disposition("attachment", "Звіт.csv", "uk"), None);
        assert!(send_data_disposition("attachment", "report.csv", "uk").is_some());
    }

    #[test]
    fn formats_content_disposition_like_rails() {
        assert_eq!(
            content_disposition("inline", "sig näme.png"),
            "inline; filename=\"sig n?me.png\"; filename*=UTF-8''sig%20n%C3%A4me.png"
        );
    }
}
