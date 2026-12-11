//! `EmbedScriptsController` (`GET /js/:filename`).
//!
//! This edition has no embedded components: Rails answers every file name with the same
//! placeholder script, which defines `docuseal-builder` and `docuseal-form` elements that
//! say so. The controller is an `ActionController::Metal`, so there is no session, CSRF
//! check or format negotiation; Rack's `ETag` and `ConditionalGet` middleware still apply.

use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use sha2::Digest as _;

/// `EmbedScriptsController::DUMMY_SCRIPT` (a squiggly heredoc, so it ends with a newline).
pub const DUMMY_SCRIPT: &str = r#"const DummyBuilder = class extends HTMLElement {
  connectedCallback() {
    this.innerHTML = `
      <div style="text-align: center; padding: 20px; font-family: Arial, sans-serif;">
        <h2>Not available</h2>
        <p>Embedded components are not available in this edition</p>
      </div>
    `;
  }
};

const DummyForm = class extends DummyBuilder {};

if (!window.customElements.get('docuseal-builder')) {
  window.customElements.define('docuseal-builder', DummyBuilder);
}

if (!window.customElements.get('docuseal-form')) {
  window.customElements.define('docuseal-form', DummyForm);
}
"#;

/// Whether the last path segment matches the Rails route `/js/:filename(.:format)`:
/// `:filename` and `:format` are `[^/.?]+`, matched against the still-escaped path (an
/// escaped `%2E` is not a dot).
fn routable(uri: &Uri) -> bool {
    let path = uri.path().trim_end_matches('/');
    let Some(segment) = path.strip_prefix("/js/") else {
        return false;
    };
    let mut parts = segment.split('.');
    let filename = parts.next().unwrap_or_default();
    let format = parts.next();
    !filename.is_empty() && !segment.contains('/') && parts.next().is_none() && format != Some("")
}

/// `Rack::ETag`'s weak entity tag: the first 32 hex digits of the body's SHA-256.
fn etag() -> String {
    let digest = hex::encode(sha2::Sha256::digest(DUMMY_SCRIPT.as_bytes()));
    format!("W/\"{}\"", &digest[..32])
}

pub async fn show(uri: Uri, headers: HeaderMap) -> Response {
    if !routable(&uri) {
        return crate::not_found().await;
    }

    let etag = etag();
    // `Rack::ConditionalGet` compares `If-None-Match` with the entity tag as a whole string.
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag);

    let mut response = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut response = DUMMY_SCRIPT.into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript"),
        );
        response
    };
    let h = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, value);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("max-age=0, private, must-revalidate"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(path: &str) -> bool {
        routable(&path.parse::<Uri>().unwrap())
    }

    #[test]
    fn matches_the_rails_route() {
        assert!(ok("/js/form.js"));
        assert!(ok("/js/builder"));
        assert!(ok("/js/form.css"));
        assert!(ok("/js/form.js/"));
        assert!(ok("/js/a%2Eb.js"));
        assert!(!ok("/js/form.min.js"));
        assert!(!ok("/js/form."));
        assert!(!ok("/js/.js"));
        assert!(!ok("/js/a/b.js"));
        assert!(!ok("/js/"));
    }

    #[test]
    fn script_ends_like_the_heredoc() {
        assert!(DUMMY_SCRIPT.starts_with("const DummyBuilder"));
        assert!(DUMMY_SCRIPT.ends_with("}\n") && !DUMMY_SCRIPT.ends_with("\n\n"));
    }
}
