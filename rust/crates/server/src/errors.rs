//! Error responses, matching `ErrorsController`: the static pages in `app/views/errors/`
//! for browsers, `{"status": …, "error": …}` JSON for API and JSON requests.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use serde_json::json;

use crate::state::AppState;

/// Handler-level error type. Unexpected errors are logged and returned as 500.
#[derive(Debug)]
pub enum AppError {
    Status(StatusCode),
    /// A branch that is not ported yet: 422 with `{"error": "… is not supported yet"}`.
    Unsupported(String),
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(err: E) -> Self {
        Self::Internal(err.into())
    }
}

impl AppError {
    /// For code outside requests (jobs) that reuses request helpers.
    #[must_use]
    pub fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Status(status) => anyhow::anyhow!("request failed with {status}"),
            Self::Unsupported(message) => anyhow::anyhow!(message),
            Self::Internal(err) => err,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Status(status) => status,
            Self::Unsupported(message) => {
                tracing::warn!(error = message, "request needs an unported branch");
                return crate::api::unprocessable(message);
            }
            Self::Internal(err) => {
                tracing::error!(error = format!("{err:#}"), "request failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        // Rendered with the request context by `render_error` (see `error_page_layer`).
        let mut response = status.into_response();
        response.extensions_mut().insert(ErrorPage);
        response
    }
}

/// Marks a bare status response so the error layer renders the error page for it.
#[derive(Clone, Copy)]
pub struct ErrorPage;

/// Marks the 404 of a request no route matched: Rails' `ErrorsController` picks its
/// format from the request alone, without the API's JSON default.
#[derive(Clone, Copy)]
pub struct Unrouted;

/// The message of `ActionDispatch::Http::Parameters::ParseError`, which
/// `ErrorsController` shows in its JSON.
#[derive(Clone, Copy)]
pub struct ParseError;

const PARSE_ERROR_MESSAGE: &str = "Error occurred while parsing request parameters";

/// The 400 of a request body that does not parse, in the request's format.
pub(crate) fn parse_error() -> Response {
    let mut response = StatusCode::BAD_REQUEST.into_response();
    response.extensions_mut().insert(ErrorPage);
    response.extensions_mut().insert(Unrouted);
    response.extensions_mut().insert(ParseError);
    response
}

/// Middleware that replaces marked error responses with the HTML or JSON error body.
pub async fn error_page_layer(
    State(state): State<AppState>,
    request: Request,
    next: axum::middleware::Next,
) -> Response {
    let wants_json = wants_json(request.uri().path(), request.headers());
    let unrouted_json = unrouted_wants_json(request.uri().path(), request.headers());
    let response = next.run(request).await;

    if response.extensions().get::<ErrorPage>().is_none() {
        return response;
    }

    let json = if response.extensions().get::<Unrouted>().is_some() {
        unrouted_json
    } else {
        wants_json
    };
    let message = response
        .extensions()
        .get::<ParseError>()
        .map(|_| PARSE_ERROR_MESSAGE);
    render_error(&state, response.status(), json, message)
}

/// `request.format` for `respond_to { json; any }`: a `.json` path, else the `Accept`
/// header unless it is missing or browser-like (`text/html, */*`), where `*/*` picks
/// the first format, JSON.
fn unrouted_wants_json(path: &str, headers: &HeaderMap) -> bool {
    if std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let browser_like = accept.split(',').count() > 1 && accept.contains("*/*");
    if accept.trim().is_empty() || browser_like {
        return false;
    }
    accept.split(',').map(str::trim).find_map(|media| {
        let media = media.split(';').next().unwrap_or_default().trim();
        match media {
            "application/json" | "*/*" => Some(true),
            "text/html" | "application/xhtml+xml" | "text/*" => Some(false),
            _ => None,
        }
    }) == Some(true)
}

fn wants_json(path: &str, headers: &HeaderMap) -> bool {
    path.starts_with("/api/")
        || std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        || headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.contains("application/json"))
}

fn render_error(
    state: &AppState,
    status: StatusCode,
    json: bool,
    message: Option<&str>,
) -> Response {
    if json {
        let body = match message {
            Some(message) => json!({ "status": status.as_u16(), "error": message }),
            None => json!({ "status": status.as_u16() }),
        };
        let mut response = crate::api::render(status, &body);
        let headers = response.headers_mut();
        for (name, value) in [
            ("access-control-allow-origin", "*"),
            (
                "access-control-allow-methods",
                "POST, GET, PUT, PATCH, DELETE, OPTIONS",
            ),
            ("access-control-allow-headers", "*"),
            ("access-control-max-age", "1728000"),
            ("access-control-allow-credentials", "true"),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        return response;
    }

    let page = match status.as_u16() {
        404 => "404",
        422 => "422",
        500 => "500",
        // `ErrorsController` has no page for other statuses (such as 400 for
        // `ActionController::ParameterMissing`), so Rails answers with its failsafe.
        _ => return failsafe(),
    };
    let path = state
        .config
        .app_root
        .join("app/views/errors")
        .join(format!("{page}.html"));

    match std::fs::read_to_string(&path) {
        Ok(html) => (status, Html(html)).into_response(),
        Err(_) => status.into_response(),
    }
}

/// `ActionDispatch::ShowExceptions#render_exception` when the error page itself fails.
pub(crate) fn failsafe() -> Response {
    let mut response = (
        StatusCode::INTERNAL_SERVER_ERROR,
        "500 Internal Server Error\nIf you are the administrator of this website, then please \
         read this web application's log file and/or the web server's log file to find out \
         what went wrong.",
    )
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}
