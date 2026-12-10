//! Request preprocessing that Rails does before routing:
//!
//! - `Rack::MethodOverride`: a POST form with `_method=put|patch|delete` is routed as that
//!   method (`button_to ... method: :delete`, `form_for` updates).
//! - `protect_from_forgery with: :exception` ([`csrf_layer`], on routed requests only, as
//!   Rails answers unrouted ones with a 404 first): unsafe requests outside `/api` need a
//!   valid authenticity token, from the `X-CSRF-Token` header (Turbo, Vue) or the
//!   `authenticity_token` field of a URL-encoded form or JSON body, and a matching
//!   `Origin` header when one is sent. Multipart forms (the signing form) may send the
//!   token as a field. A JSON body that does not parse fails as
//!   `ActionDispatch::Http::Parameters::ParseError` (400) when the check reads it.
//!
//! URL-encoded bodies are buffered (up to [`MAX_FORM_BYTES`]) and multipart bodies (up to
//! the API limit), then handed on unchanged.

use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{errors::AppError, session::Session, state::AppState};

pub const MAX_FORM_BYTES: usize = 10 * 1024 * 1024;

/// Paths without CSRF protection: `ActionController::API` controllers (`/api` and the
/// signing form's `view`, `click_email`, `upload` and `prefill_attachments` endpoints) and
/// `SendSubmissionEmailController`, and POST to the enterprise paths (unrouted in Rails;
/// the other methods reach `show`, `update` and `destroy`, which Rails checks).
fn csrf_exempt(method: &Method, path: &str) -> bool {
    if path == "/api"
        || path.starts_with("/api/")
        || path == "/send_submission_email"
        || (*method == Method::POST && crate::routes::ENTERPRISE_PATHS.contains(&path))
    {
        return true;
    }
    path.strip_prefix("/s/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(_, action)| {
            matches!(
                action,
                "view" | "click_email" | "upload" | "prefill_attachments"
            )
        })
}

fn is_urlencoded(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';').next().is_some_and(|m| {
                m.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        })
}

/// Must run outside the router, so that the overridden method is routed.
pub async fn forms_layer(request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();

    let mut form_token = None;
    let mut method_param: Option<String> = None;
    let boundary = (parts.method == Method::POST)
        .then(|| crate::api::params::multipart_boundary(&parts.headers))
        .flatten();
    let body = if let Some(boundary) = boundary {
        let Ok(bytes) = to_bytes(body, crate::api::params::MAX_BODY_BYTES).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if let Ok((fields, _)) = crate::api::params::parse_multipart(bytes.clone(), &boundary).await
        {
            if let Some(value) = fields.get("_method") {
                method_param = Some(value.as_str().unwrap_or_default().to_owned());
            }
            form_token = fields
                .get("authenticity_token")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
        }
        Body::from(bytes)
    } else if parts.method == Method::POST && is_urlencoded(&parts.headers) {
        let Ok(bytes) = to_bytes(body, MAX_FORM_BYTES).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };

        for (key, value) in form_urlencoded::parse(&bytes) {
            match key.as_ref() {
                "_method" => method_param = Some(value.into_owned()),
                "authenticity_token" => form_token = Some(value.into_owned()),
                _ => {}
            }
        }
        Body::from(bytes)
    } else {
        body
    };

    // `Rack::MethodOverride`: the `_method` parameter, else the `X-HTTP-Method-Override`
    // header, of a POST.
    if parts.method == Method::POST {
        let value = method_param.or_else(|| {
            parts
                .headers
                .get("x-http-method-override")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        });
        if let Some(method) = value.as_deref().and_then(override_method) {
            parts.method = method;
        }
    }
    parts.extensions.insert(FormToken(form_token));
    next.run(Request::from_parts(parts, body)).await
}

/// The `authenticity_token` of a URL-encoded or multipart form, read by [`forms_layer`].
#[derive(Clone)]
struct FormToken(Option<String>);

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

/// The CSRF check, as a route layer so that only routed requests are checked.
pub async fn csrf_layer(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) || csrf_exempt(request.method(), request.uri().path())
    {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Some(session) = parts.extensions.get::<Session>().cloned() else {
        return AppError::Internal(anyhow::anyhow!("session layer is not installed"))
            .into_response();
    };
    let verify = |token: &str| {
        session.has_csrf_secret() && loco_rails_compat::csrf::verify(&session.csrf_secret(), token)
    };
    let header_token = parts
        .headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let form_token = parts
        .extensions
        .get::<FormToken>()
        .and_then(|t| t.0.clone());
    let mut token_ok = header_token
        .iter()
        .chain(form_token.iter())
        .any(|t| verify(t));

    let mut body = body;
    if !token_ok && is_json(&parts.headers) {
        // `params[:authenticity_token]` parses the JSON body.
        let Ok(bytes) = to_bytes(body, crate::api::params::MAX_BODY_BYTES).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if !bytes.iter().all(u8::is_ascii_whitespace) {
            match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(value) => {
                    token_ok = value
                        .get("authenticity_token")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(verify);
                }
                Err(_) => return crate::errors::parse_error(),
            }
        }
        body = Body::from(bytes);
    }

    if !token_ok || !origin_ok(&parts.headers, state.config.force_ssl) {
        tracing::warn!(path = parts.uri.path(), "invalid authenticity token");
        // ActionController::InvalidAuthenticityToken is rendered as 422.
        return AppError::Status(StatusCode::UNPROCESSABLE_ENTITY).into_response();
    }
    next.run(Request::from_parts(parts, body)).await
}

/// `Rack::MethodOverride::HTTP_METHODS`.
fn override_method(value: &str) -> Option<Method> {
    let value = value.to_ascii_uppercase();
    [
        "GET", "HEAD", "PUT", "POST", "DELETE", "OPTIONS", "PATCH", "LINK", "UNLINK",
    ]
    .contains(&value.as_str())
    .then(|| Method::from_bytes(value.as_bytes()).ok())
    .flatten()
}

/// `forgery_protection_origin_check`: an `Origin` header, when present, must be this
/// host. `null` (privacy-sensitive contexts) fails, as in Rails.
fn origin_ok(headers: &HeaderMap, force_ssl: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let Some(host) = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };

    let forwarded_https = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let schemes: &[&str] = if force_ssl || forwarded_https {
        &["https"]
    } else {
        &["http", "https"]
    };

    schemes
        .iter()
        .any(|scheme| origin.eq_ignore_ascii_case(&format!("{scheme}://{host}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().unwrap());
        }
        map
    }

    #[test]
    fn checks_origin_against_host() {
        assert!(origin_ok(&headers(&[("host", "localhost:8080")]), false));
        assert!(origin_ok(
            &headers(&[
                ("host", "localhost:8080"),
                ("origin", "http://localhost:8080")
            ]),
            false
        ));
        assert!(!origin_ok(
            &headers(&[("host", "localhost:8080"), ("origin", "http://evil.test")]),
            false
        ));
        assert!(!origin_ok(
            &headers(&[("host", "sign.test"), ("origin", "http://sign.test")]),
            true
        ));
        assert!(!origin_ok(
            &headers(&[("host", "sign.test"), ("origin", "null")]),
            false
        ));
    }

    #[test]
    fn overrides_only_known_methods() {
        assert_eq!(override_method("delete"), Some(Method::DELETE));
        assert_eq!(override_method("PATCH"), Some(Method::PATCH));
        assert_eq!(override_method("get"), Some(Method::GET));
        assert_eq!(override_method("bogus"), None);
    }

    #[test]
    fn exempts_only_post_to_enterprise_paths() {
        assert!(csrf_exempt(&Method::POST, "/templates/html"));
        assert!(csrf_exempt(&Method::POST, "/submissions/pdf"));
        for method in [Method::PUT, Method::PATCH, Method::DELETE] {
            assert!(!csrf_exempt(&method, "/templates/html"));
            assert!(!csrf_exempt(&method, "/submissions/html"));
        }
        assert!(!csrf_exempt(&Method::POST, "/templates"));
        assert!(csrf_exempt(&Method::DELETE, "/api/templates/html"));
        assert!(csrf_exempt(&Method::POST, "/s/abc/view"));
    }
}
