//! The webhook settings: `WebhookSettingsController` (`/settings/webhooks`, with
//! `SendTestWebhookRequestJob`), `WebhookEventsController` (the event drawer with its resend
//! and refresh streams), `WebhookSecretController`, `WebhookHmacController` and
//! `WebhookPreferencesController`.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine as _;
use chrono::Utc;
use loco_db::webhooks::{self as db, AttemptRow, EventRow, WebhookUrlRow};
use loco_jobs::EnqueueOptions;
use serde_json::{Map, Value, json};
use sha1::{Digest as _, Sha1};

use super::{
    configs::{access_denied, require_hash},
    native_unsupported, render,
};
use crate::{
    api::{
        Params,
        create::values::ruby_to_s,
        params::to_i,
        permit::{Rule, permit_map},
        templates::blank,
    },
    auth::{Auth, RequireAuth},
    errors::AppError,
    highlight, l10n, locale,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::{
        builder::{head_ok, redirect_back},
        folders::render_modal,
        listings::url_for,
    },
    webhooks::{MANUAL_ATTEMPT, SendTestWebhook, SendWebhook, payload},
};

/// `WebhookUrl::EVENTS`.
pub const EVENTS: &[&str] = &[
    "form.viewed",
    "form.started",
    "form.completed",
    "form.declined",
    "submission.created",
    "submission.completed",
    "submission.expired",
    "submission.archived",
    "template.created",
    "template.updated",
    "template.archived",
];

/// The `events` default of a new `WebhookUrl`.
const DEFAULT_EVENTS: &[&str] = &[
    "form.viewed",
    "form.started",
    "form.completed",
    "form.declined",
];

/// `Pagy::OPTIONS[:limit]`.
const PAGE_LIMIT: i64 = 10;

const SETTINGS_PATH: &str = "/settings/webhooks";

/// A webhook with its encrypted columns read.
struct Webhook {
    id: Option<i64>,
    url: Option<String>,
    events: Vec<String>,
    secret: Map<String, Value>,
    hmac_secret: String,
}

impl Webhook {
    fn new_record() -> Self {
        Self {
            id: None,
            url: None,
            events: DEFAULT_EVENTS.iter().map(|e| (*e).to_owned()).collect(),
            secret: Map::new(),
            hmac_secret: String::new(),
        }
    }

    fn read(state: &AppState, row: &WebhookUrlRow) -> Result<Self, AppError> {
        let encryptor = &state.secrets.encryptor;
        let events: Value = serde_json::from_str(&row.events).unwrap_or(Value::Null);
        let secret: Value =
            serde_json::from_str(&encryptor.decrypt(&row.secret)?).unwrap_or(Value::Null);
        Ok(Self {
            id: Some(row.id),
            url: Some(encryptor.decrypt(&row.url)?),
            events: events
                .as_array()
                .map(|e| e.iter().map(ruby_to_s).collect())
                .unwrap_or_default(),
            secret: secret.as_object().cloned().unwrap_or_default(),
            hmac_secret: encryptor.decrypt(&row.hmac_secret)?,
        })
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "url": self.url,
            "events": self.events,
        })
    }
}

/// The JSON text of a serialized column (`coder: JSON`, with Active Support's escaping).
fn dump(value: &Value) -> String {
    crate::api::rails_json(value)
}

/// `WebhookUrls::Signatures.generate_secret`.
fn generate_secret() -> String {
    use rand::RngExt as _;
    let bytes: [u8; 24] = rand::rng().random();
    format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn sha1_hex(text: &str) -> String {
    hex::encode(Sha1::digest(text.as_bytes()))
}

fn t(state: &AppState, auth: &Auth, key: &str) -> String {
    let locale = locale::app_locale(state, Some(auth), None);
    state.views.t(&locale, key, &[])
}

/// `load_and_authorize_resource :webhook_url`: the account's webhook, 404 when missing,
/// `CanCan::AccessDenied` for another account's.
async fn load(
    state: &AppState,
    session: &Session,
    headers: &HeaderMap,
    auth: &Auth,
    id: &str,
) -> Result<Result<WebhookUrlRow, Response>, AppError> {
    let Some(row) = db::find_url_row(&state.db, to_i(id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if row.account_id != auth.account.id {
        return Ok(Err(access_denied(state, session, headers)));
    }
    Ok(Ok(row))
}

/// `params[:status]` as a string.
fn status_param(params: &Params) -> Option<String> {
    params.get("status").filter(|v| !blank(v)).map(|v| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// `request.query_parameters` without `keys`.
fn query_without(params: &Params, keys: &[&str]) -> Map<String, Value> {
    let mut query = params.0.as_object().cloned().unwrap_or_default();
    for key in keys {
        query.remove(*key);
    }
    query
}

/// `Rack::Utils::HTTP_STATUS_CODES` (rack 3.2).
fn reason(code: i32) -> Option<&'static str> {
    Some(match code {
        100 => "Continue",
        101 => "Switching Protocols",
        102 => "Processing",
        103 => "Early Hints",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        208 => "Already Reported",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        511 => "Network Authentication Required",
        _ => return None,
    })
}

/// `distance_of_time_in_words(from, to)` without seconds, for the next retry (at most
/// 1024 minutes away).
fn distance_in_words(state: &AppState, locale: &str, seconds: f64) -> String {
    let minutes = (seconds.abs() / 60.0).round();
    // The ranges keep the value well inside i64.
    #[allow(clippy::cast_possible_truncation)]
    let minutes = minutes as i64;
    let words = |key: &str, count: i64| {
        state.views.t(
            locale,
            &format!("datetime.distance_in_words.{key}"),
            &[("count", count.to_string())],
        )
    };
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    match minutes {
        0 => words("less_than_x_minutes", 1),
        1..45 => words("x_minutes", minutes),
        45..90 => words("about_x_hours", 1),
        90..1440 => words("about_x_hours", (minutes as f64 / 60.0).round() as i64),
        1440..2520 => words("x_days", 1),
        2520..43200 => words("x_days", (minutes as f64 / 1440.0).round() as i64),
        43200..86400 => words("about_x_months", (minutes as f64 / 43200.0).round() as i64),
        _ => words("x_months", (minutes as f64 / 43200.0).round() as i64),
    }
}

/// The locals of `webhook_events/_event_row`.
fn event_row(
    state: &AppState,
    auth: &Auth,
    webhook_id: i64,
    event: &EventRow,
    attempts: &[AttemptRow],
    with_status: bool,
) -> Value {
    let locale = &auth.account.locale;
    let last_status = attempts
        .iter()
        .filter(|a| a.webhook_event_id == event.id)
        .max_by_key(|a| a.id)
        .map(|a| a.response_status_code);
    json!({
        "id": event.id,
        "uuid": event.uuid,
        "status": event.status,
        "event_type": event.event_type,
        "url": format!("{SETTINGS_PATH}/{webhook_id}/events/{}", event.uuid),
        "resend_url": format!("{SETTINGS_PATH}/{webhook_id}/events/{}/resend", event.uuid),
        "button_uuid": uuid::Uuid::new_v4().to_string(),
        "status_code": if with_status { last_status } else { None },
        "time": l10n::time(state, locale, event.created_at, "UTC", "short"),
    })
}

/// The locals of `webhook_events/_drawer_events`.
fn drawer_events(
    state: &AppState,
    auth: &Auth,
    webhook_id: i64,
    event: &EventRow,
    attempts: &[AttemptRow],
) -> Result<Value, AppError> {
    let account = &auth.account;
    let locale = &account.locale;
    let view_locale = locale::app_locale(state, Some(auth), None);
    let mut attempts: Vec<&AttemptRow> = attempts
        .iter()
        .filter(|a| a.webhook_event_id == event.id)
        .collect();
    attempts.sort_by_key(|a| -a.id);
    let mut next_attempt = None;
    if event.status == "error" {
        // `max_by(&:attempt)`: the first of the highest.
        let last = attempts
            .iter()
            .filter(|a| a.attempt < MANUAL_ATTEMPT)
            .fold(None::<&&AttemptRow>, |best, a| match best {
                Some(b) if b.attempt >= a.attempt => Some(b),
                _ => Some(a),
            })
            .ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!(
                    "undefined method 'created_at' for nil (no automatic attempt)"
                ))
            })?;
        let next_at =
            last.created_at + chrono::Duration::minutes(1_i64 << last.attempt.clamp(0, 40));
        let now = Utc::now().naive_utc();
        if !attempts
            .iter()
            .any(|a| (200..400).contains(&a.response_status_code))
            && last.attempt <= 10
            && next_at > now - chrono::Duration::seconds(30)
        {
            #[allow(clippy::cast_precision_loss)]
            let seconds = (next_at - now).num_milliseconds() as f64 / 1000.0;
            next_attempt = Some(state.views.t(
                &view_locale,
                "next_attempt_in_time_in_words",
                &[(
                    "time_in_words",
                    distance_in_words(state, &view_locale, seconds),
                )],
            ));
        }
    }
    let rows: Vec<Value> = attempts
        .iter()
        .map(|a| {
            let success = (200..400).contains(&a.response_status_code);
            json!({
                "success": success,
                "time": l10n::time(state, locale, a.created_at, &account.timezone, "long"),
                "reason": reason(a.response_status_code),
                "status_code": a.response_status_code,
                "body": a.response_body.as_deref().filter(|b| !b.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| reason(a.response_status_code).map(str::to_owned)),
            })
        })
        .collect();
    Ok(json!({
        "id": event.id,
        "status": event.status,
        "next_attempt": next_attempt,
        "attempts": rows,
        "created": l10n::time(state, locale, event.created_at, &account.timezone, "long"),
        "resend_url": format!("{SETTINGS_PATH}/{webhook_id}/events/{}/resend", event.uuid),
        "button_uuid": uuid::Uuid::new_v4().to_string(),
    }))
}

/// `JSON.pretty_generate(...)` with `HighlightCode.call(code, 'JSON')`.
fn code(value: &Value, indent: bool) -> Value {
    let mut text = loco_rails_compat::json::pretty_generate(value);
    if indent {
        // `.gsub(/^/, '  ').sub(/^\s+/, '')`
        text = text
            .split('\n')
            .map(|line| format!("  {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        text = text.trim_start().to_owned();
    }
    json!({ "text": text, "html": highlight::json(&text) })
}

/// `webhook_settings/show` (also the index with one webhook or none).
#[allow(clippy::too_many_arguments)]
async fn show_page(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    params: &Params,
    webhook: &Webhook,
    path: &str,
    index: bool,
) -> Result<Response, AppError> {
    let status = status_param(params);
    let filter = status
        .as_deref()
        .filter(|s| *s == "success" || *s == "error");
    let mut log = Value::Null;
    let mut example = Value::Null;
    if let Some(id) = webhook.id {
        let page = match params.get("page") {
            None | Some(Value::Null) => 1,
            Some(Value::String(s)) if s.is_empty() => 1,
            Some(other) => {
                let text = ruby_to_s(other);
                to_i(text.split_whitespace().next().unwrap_or_default())
            }
        };
        let limit = match params.get("limit").map(ruby_to_s).map(|l| to_i(&l)) {
            None | Some(0) => PAGE_LIMIT,
            Some(l) => l.min(200),
        };
        if page < 1 || limit < 1 {
            return Err(AppError::Internal(anyhow::anyhow!(
                "Pagy::OptionError: expected :page >= 1 and :limit >= 1"
            )));
        }
        let offset = limit * (page - 1);
        let fetched = db::events_page(&state.db, id, filter, limit + 1, offset).await?;
        let fetched_size = i64::try_from(fetched.len()).unwrap_or(i64::MAX);
        let rows: Vec<EventRow> = fetched
            .into_iter()
            .take(usize::try_from(limit).unwrap_or(0))
            .collect();
        let events_present = !rows.is_empty();
        let (last, from, to, previous, next) = if fetched_size > 0 || page == 1 {
            let last = if fetched_size > limit { page + 1 } else { page };
            let count = fetched_size.min(limit);
            (
                last,
                if count == 0 { 0 } else { offset + 1 },
                offset + count,
                (page != 1).then(|| page - 1),
                (page != last).then(|| page + 1),
            )
        } else {
            let last = (page - 1).max(1);
            (last, 0, 0, Some(last), None)
        };
        if events_present || status.is_some() {
            let ids: Vec<i64> = rows.iter().map(|e| e.id).collect();
            let attempts = db::attempts(&state.db, &ids).await?;
            let page_url = |n: i64| {
                let mut query = query_without(params, &[]);
                query.insert("page".into(), Value::String(n.to_string()));
                format!("{}#log", url_for(path, &query))
            };
            let mut success = query_without(params, &["page"]);
            success.insert("status".into(), json!("success"));
            let mut error = query_without(params, &["page"]);
            error.insert("status".into(), json!("error"));
            log = json!({
                "status": status,
                "all_url": url_for(path, &query_without(params, &["status", "page"])),
                "success_url": url_for(path, &success),
                "error_url": url_for(path, &error),
                "rows": rows.iter().map(|e| event_row(state, auth, id, e, &attempts, false)).collect::<Vec<_>>(),
                "pagy": {
                    "pages": last, "page": page, "from": from, "to": to,
                    "previous_url": previous.map(page_url),
                    "next_url": next.map(page_url),
                },
            });
        }
    }
    if log.is_null()
        && let Some(submitter_id) =
            db::last_completed_submitter_id(&state.db, auth.account.id).await?
        && let Some(data) = payload(state, "form.completed", submitter_id).await?
    {
        example = json!({
            "code": code(&json!({
                "event_type": "form.completed",
                "timestamp": Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "data": data,
            }), true),
            "test": webhook.url.as_deref().is_some_and(|u| !u.trim().is_empty())
                && webhook.events.iter().any(|e| e == "form.completed"),
        });
    }
    render(
        state,
        session,
        auth,
        StatusCode::OK,
        "webhook_settings/show.html",
        json!({
            "index": index,
            "show_test_toggle": index && (!auth.impersonating() || auth.account.testing),
            "webhook": webhook.json(),
            "events": EVENTS.iter().map(|e| json!({ "name": e, "form": e.contains("form") })).collect::<Vec<_>>(),
            "log": log,
            "example": example,
        }),
    )
}

/// `GET /settings/webhooks`: the list with several webhooks, else the one webhook's page
/// (or the form for the first).
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The webhook settings page") {
        return Ok(response);
    }
    let rows = db::account_urls(&state.db, auth.account.id).await?;
    if rows.len() > 1 {
        let webhooks = rows
            .iter()
            .map(|row| Webhook::read(&state, row).map(|w| w.json()))
            .collect::<Result<Vec<_>, _>>()?;
        return render(
            &state,
            &session,
            &auth,
            StatusCode::OK,
            "webhook_settings/index.html",
            json!({ "webhooks": webhooks }),
        );
    }
    let webhook = match rows.first() {
        Some(row) => Webhook::read(&state, row)?,
        None => Webhook::new_record(),
    };
    show_page(
        &state,
        &session,
        &auth,
        &params,
        &webhook,
        SETTINGS_PATH,
        true,
    )
    .await
}

/// `GET /settings/webhooks/:id`.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    if let Some(response) = native_unsupported(&headers, "The webhook page") {
        return Ok(response);
    }
    let webhook = Webhook::read(&state, &row)?;
    let path = format!("{SETTINGS_PATH}/{}", row.id);
    show_page(&state, &session, &auth, &params, &webhook, &path, false).await
}

/// `GET /settings/webhooks/new`: the new webhook modal.
pub async fn new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The new webhook modal") {
        return Ok(response);
    }
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "webhook_settings/new.html",
        json!({
            "webhook": Webhook::new_record().json(),
            "events": EVENTS.iter().map(|e| json!({ "name": e, "form": e.contains("form") })).collect::<Vec<_>>(),
        }),
    )
}

const CREATE_RULES: &[(&str, Rule)] = &[("url", Rule::Scalar), ("events", Rule::Scalars)];
const UPDATE_RULES: &[(&str, Rule)] = &[("url", Rule::Scalar)];

/// `POST /settings/webhooks`: saves a webhook with a URL, then to the list.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permit_map(require_hash(&params, "webhook_url")?, CREATE_RULES);
    let url = attrs.get("url").map(ruby_to_s);
    let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
        return Ok(redirect_back(&state, &headers, SETTINGS_PATH));
    };
    // `reverse_merge(events: [])`.
    let events = match attrs.get("events") {
        Some(Value::Array(events)) => {
            Value::Array(events.iter().map(|e| Value::String(ruby_to_s(e))).collect())
        }
        _ => json!([]),
    };
    let encryptor = &state.secrets.encryptor;
    db::insert_url(
        &state.db,
        auth.account.id,
        &encryptor.encrypt(&url),
        &dump(&events),
        &sha1_hex(&url),
        &encryptor.encrypt("{}"),
        &encryptor.encrypt(&generate_secret()),
    )
    .await?;
    session.flash_notice(t(&state, &auth, "webhook_url_has_been_saved"));
    Ok(redirect_to(&state, &headers, SETTINGS_PATH))
}

/// `PUT /settings/webhooks/:id`: a new URL, then back.
pub async fn update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    let attrs = permit_map(require_hash(&params, "webhook_url")?, UPDATE_RULES);
    if let Some(url) = attrs.get("url") {
        let url = ruby_to_s(url);
        if url.is_empty() {
            // The empty URL is read back as `nil`, and `set_sha1` raises.
            return Err(AppError::Internal(anyhow::anyhow!(
                "TypeError: no implicit conversion of nil into String"
            )));
        }
        let current = state.secrets.encryptor.decrypt(&row.url)?;
        if url != current {
            db::update_url(
                &state.db,
                row.id,
                &state.secrets.encryptor.encrypt(&url),
                &sha1_hex(&url),
            )
            .await?;
        }
    }
    session.flash_notice(t(&state, &auth, "webhook_url_has_been_updated"));
    Ok(redirect_back(
        &state,
        &headers,
        &format!("{SETTINGS_PATH}/{}", row.id),
    ))
}

/// `DELETE /settings/webhooks/:id`.
pub async fn destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    db::delete_url(&state.db, row.id).await?;
    session.flash_notice(t(&state, &auth, "webhook_url_has_been_deleted"));
    Ok(redirect_to(&state, &headers, SETTINGS_PATH))
}

/// `POST /settings/webhooks/:webhook_id/resend`: the test webhook with the last completed
/// party, then back.
pub async fn resend(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    // `authorize!(:read, nil)` raises without a completed party.
    let Some(submitter_id) = db::last_completed_submitter_id(&state.db, auth.account.id).await?
    else {
        return Ok(access_denied(&state, &session, &headers));
    };
    loco_jobs::enqueue(
        &state.db,
        &SendTestWebhook {
            submitter_id,
            event_uuid: uuid::Uuid::new_v4().to_string(),
            webhook_url_id: row.id,
        },
        EnqueueOptions::default(),
    )
    .await?;
    session.flash_notice(t(&state, &auth, "webhook_request_has_been_sent"));
    Ok(redirect_back(&state, &headers, SETTINGS_PATH))
}

/// `GET /webhook_secret/:id`: the security modal's header tab.
pub async fn secret_show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    if let Some(response) = native_unsupported(&headers, "The webhook security modal") {
        return Ok(response);
    }
    let webhook = Webhook::read(&state, &row)?;
    let first = webhook.secret.iter().next();
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "webhook_secret/show.html",
        json!({
            "id": row.id,
            "key": first.map(|(k, _)| k.clone()),
            "value": first.map(|(_, v)| ruby_to_s(v)),
        }),
    )
}

const SECRET_RULES: &[(&str, Rule)] = &[(
    "secret",
    Rule::Object(&[("key", Rule::Scalar), ("value", Rule::Scalar)]),
)];

/// `PUT /webhook_secret/:id`: one extra request header (a blank value removes it).
pub async fn secret_update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    let attrs = permit_map(require_hash(&params, "webhook_url")?, SECRET_RULES);
    let secret = attrs
        .get("secret")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let fallback = format!("{SETTINGS_PATH}/{}", row.id);
    let key = secret.get("key").map(ruby_to_s);
    if let Some(key) = key.as_deref().filter(|k| !k.trim().is_empty())
        && !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        session.flash_alert(t(&state, &auth, "unable_to_save"));
        return Ok(redirect_back(&state, &headers, &fallback));
    }
    // `{ key => value }.compact_blank`
    let mut value = Map::new();
    if let Some(v) = secret.get("value").filter(|v| !blank(v)) {
        value.insert(key.unwrap_or_default(), v.clone());
    }
    let value = Value::Object(value);
    let current = Webhook::read(&state, &row)?;
    if Value::Object(current.secret) != value {
        db::update_url_secret(
            &state.db,
            row.id,
            &state.secrets.encryptor.encrypt(&dump(&value)),
        )
        .await?;
    }
    session.flash_notice(t(&state, &auth, "webhook_secret_has_been_saved"));
    Ok(redirect_back(&state, &headers, &fallback))
}

/// `GET /webhook_hmac/:id`: the security modal's signing secret tab.
pub async fn hmac_show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    if let Some(response) = native_unsupported(&headers, "The webhook security modal") {
        return Ok(response);
    }
    let webhook = Webhook::read(&state, &row)?;
    let token = webhook.hmac_secret;
    let chars: Vec<char> = token.chars().collect();
    let obscured: String =
        chars.iter().take(10).collect::<String>() + &"*".repeat(chars.len().saturating_sub(10));
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "webhook_hmac/show.html",
        json!({ "id": row.id, "token": token, "obscured": obscured }),
    )
}

const PREFERENCES_RULES: &[(&str, Rule)] = &[("events", Rule::AnyHash)];

/// `PUT /webhook_preferences/:id`: turns events on (`1`) and off (`0`).
pub async fn preferences_update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let row = match load(&state, &session, &headers, &auth, &id).await? {
        Ok(row) => row,
        Err(response) => return Ok(response),
    };
    let attrs = permit_map(require_hash(&params, "webhook_url")?, PREFERENCES_RULES);
    let Some(changes) = attrs.get("events").and_then(Value::as_object) else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'each' for nil"
        )));
    };
    let stored: Value = serde_json::from_str(&row.events).unwrap_or(Value::Null);
    let mut events: Vec<Value> = stored.as_array().cloned().unwrap_or_default();
    for (event, value) in changes {
        let event = Value::String(event.clone());
        match value.as_str() {
            Some("0") => events.retain(|e| *e != event),
            Some("1") if !events.contains(&event) => events.push(event),
            _ => {}
        }
    }
    let events = Value::Array(events);
    if events != stored {
        db::update_url_events(&state.db, row.id, &dump(&events)).await?;
    }
    Ok(head_ok())
}

/// The webhook and its event for `/settings/webhooks/:webhook_id/events/:uuid`.
async fn load_event(
    state: &AppState,
    session: &Session,
    headers: &HeaderMap,
    auth: &Auth,
    webhook_id: &str,
    uuid: &str,
) -> Result<Result<(WebhookUrlRow, EventRow), Response>, AppError> {
    let row = match load(state, session, headers, auth, webhook_id).await? {
        Ok(row) => row,
        Err(response) => return Ok(Err(response)),
    };
    let Some(event) = db::find_event(&state.db, row.id, uuid).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    Ok(Ok((row, event)))
}

/// Whether the event's record exists and belongs to the account (`can?(:read, record)`).
async fn readable(state: &AppState, auth: &Auth, event: &EventRow) -> Result<bool, AppError> {
    let account_id: Option<i64> = match event.record_type.as_str() {
        "Submitter" => loco_db::submissions::find_submitter(&state.db, event.record_id)
            .await?
            .map(|s| s.account_id),
        "Submission" => loco_db::submissions::find(&state.db, event.record_id)
            .await?
            .map(|s| s.account_id),
        "Template" => loco_db::templates::find(&state.db, event.record_id)
            .await?
            .map(|t| t.account_id),
        _ => None,
    };
    Ok(account_id == Some(auth.account.id))
}

/// `GET /settings/webhooks/:webhook_id/events/:uuid`: the event drawer.
pub async fn event_show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path((webhook_id, uuid)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let (row, event) =
        match load_event(&state, &session, &headers, &auth, &webhook_id, &uuid).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    if let Some(response) = native_unsupported(&headers, "The webhook event drawer") {
        return Ok(response);
    }
    let attempts = db::attempts(&state.db, &[event.id]).await?;
    let mut data = Value::Null;
    if readable(&state, &auth, &event).await?
        && EVENTS.contains(&event.event_type.as_str())
        && let Some(value) = payload(&state, &event.event_type, event.record_id).await?
    {
        data = code(
            &json!({
                "event_type": event.event_type,
                "timestamp": crate::api::serialize::time(event.created_at),
                "data": value,
            }),
            false,
        );
    }
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "webhook_events/show.html",
        json!({
            "drawer_title": event.event_type,
            "webhook_id": row.id,
            "drawer": drawer_events(&state, &auth, row.id, &event, &attempts)?,
            "data": data,
        }),
    )
}

fn turbo_stream(body: String) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/vnd.turbo-stream.html; charset=utf-8"),
    );
    response
}

/// `POST /settings/webhooks/:webhook_id/events/:uuid/resend`: sends the event again, and
/// adds the form that polls `refresh` after the button.
pub async fn event_resend(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path((webhook_id, uuid)): Path<(String, String)>,
    params: Params,
) -> Result<Response, AppError> {
    let (row, event) =
        match load_event(&state, &session, &headers, &auth, &webhook_id, &uuid).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    if !EVENTS.contains(&event.event_type.as_str()) {
        return Err(AppError::Internal(anyhow::anyhow!(
            "unknown webhook event type {}",
            event.event_type
        )));
    }
    let attempts = db::attempts(&state.db, &[event.id]).await?;
    let last_attempt_id = attempts.iter().map(|a| a.id).max();
    loco_jobs::enqueue(
        &state.db,
        &SendWebhook {
            event_type: event.event_type.clone(),
            record_id: event.record_id,
            webhook_url_id: row.id,
            event_uuid: event.uuid.clone(),
            attempt: MANUAL_ATTEMPT,
            last_status: Some(0),
        },
        EnqueueOptions::default(),
    )
    .await?;
    let target = params.get("button_id").map(ruby_to_s).unwrap_or_default();
    let html = state.views.render(
        "webhook_events/_refresh.html",
        json!({
            "csrf_token": session.csrf_token(),
            "url": format!("{SETTINGS_PATH}/{}/events/{}/refresh", row.id, event.uuid),
            "last_attempt_id": last_attempt_id,
        }),
    )?;
    Ok(turbo_stream(format!(
        "<turbo-stream action=\"after\" target=\"{}\"><template>{html}</template></turbo-stream>",
        loco_views::assets::escape_attr(&target)
    )))
}

/// `POST /settings/webhooks/:webhook_id/events/:uuid/refresh`: `head :ok` until a new
/// attempt is recorded, then the event's row and drawer again.
pub async fn event_refresh(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path((webhook_id, uuid)): Path<(String, String)>,
    params: Params,
) -> Result<Response, AppError> {
    let (row, event) =
        match load_event(&state, &session, &headers, &auth, &webhook_id, &uuid).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let attempts = db::attempts(&state.db, &[event.id]).await?;
    let last = attempts.iter().map(|a| a.id).max();
    let requested = params
        .get("last_attempt_id")
        .map_or(0, |v| to_i(&ruby_to_s(v)));
    if last == Some(requested) {
        // `head :ok` keeps the turbo stream format of the request.
        let mut response = head_ok();
        if headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("text/vnd.turbo-stream.html"))
        {
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("text/vnd.turbo-stream.html"),
            );
        }
        return Ok(response);
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let row_html = state.views.render(
        "webhook_events/_event_row.html",
        json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "webhook_event": event_row(&state, &auth, row.id, &event, &attempts, true),
        }),
    )?;
    let drawer_html = state.views.render(
        "webhook_events/_drawer_events.html",
        json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "drawer": drawer_events(&state, &auth, row.id, &event, &attempts)?,
        }),
    )?;
    Ok(turbo_stream(format!(
        "<turbo-stream action=\"replace\" target=\"webhook_event_{id}\"><template>{row_html}\n</template></turbo-stream><turbo-stream action=\"replace\" target=\"drawer_events_webhook_event_{id}\"><template>{drawer_html}\n</template></turbo-stream>",
        id = event.id
    )))
}
