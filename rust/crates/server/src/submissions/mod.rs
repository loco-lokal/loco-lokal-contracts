//! The signed-in submission pages: `SubmissionsController` (show, destroy, and
//! new/create in [`new`]), `SubmissionsArchivedController`,
//! `SubmissionsUnarchiveController`, `SubmissionsResendEmailController`,
//! `SubmissionsDownloadController`, `SubmissionEventsController` and
//! `SubmissionsExportController` (in [`export`]).
//!
//! `SubmissionsDebugController` (`/submissions/:slug/debug`) is routed only in
//! development, so its path answers 404 on both servers.

pub mod export;
pub mod new;

use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use loco_db::{
    signing,
    submissions::{self, Submission, Submitter},
    users,
};
use serde_json::{Value, json};

use crate::{
    api::{self, Params},
    auth::{Auth, RequireAuth},
    errors::AppError,
    l10n, locale,
    page::Page,
    session::Session,
    signing::{Form, actions::redirect_to},
    state::AppState,
    templates::{builder::redirect_back, folders::turbo_frame_request},
    webhooks::{self, EventRecord},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/submissions/archived", get(archived))
        .route("/submissions/{id}", get(show).delete(destroy))
        .route("/submissions/{id}/unarchive", post(unarchive))
        .route("/submissions/{id}/events", get(events))
        .route("/submissions/{id}/download", get(download))
        .route("/submissions/{id}/resend_email", post(resend_email))
        .route("/templates/{template_id}/submissions/new", get(new::new))
        .route("/templates/{template_id}/submissions", post(new::create))
        .route(
            "/templates/{template_id}/submissions_export",
            get(export::index),
        )
        .route(
            "/templates/{template_id}/submissions_export.csv",
            get(export::index_csv),
        )
        .route(
            "/templates/{template_id}/submissions_export.xlsx",
            get(export::index_xlsx),
        )
        .route(
            "/templates/{template_id}/submissions_export/new",
            get(export::new),
        )
}

/// `head status`: no body, with Rails' `text/html` content type.
fn head(status: StatusCode) -> Response {
    let mut response = status.into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/html"),
    );
    response
}

const NOT_AUTHORIZED: &str = "You are not authorized to access this page.";

fn not_found() -> AppError {
    AppError::Status(StatusCode::NOT_FOUND)
}

/// `CanCan::AccessDenied`, as `ApplicationController` rescues it in production.
pub(crate) fn access_denied(state: &AppState, session: &Session, headers: &HeaderMap) -> Response {
    session.flash_alert(NOT_AUTHORIZED);
    redirect_to(state, headers, "/")
}

/// `load_and_authorize_resource :submission`: `Submission.find(params[:id])` (404 when
/// missing) and `can :manage, Submission, account_id:` (every action of the ability).
pub(crate) async fn authorized_submission(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    id: &str,
) -> Result<Result<Submission, Response>, AppError> {
    let Some(submission) = submissions::find(&state.db, api::params::to_i(id)).await? else {
        return Err(not_found());
    };
    if !auth.ability().can_account_record(submission.account_id) {
        return Ok(Err(access_denied(state, session, headers)));
    }
    Ok(Ok(submission))
}

/// The submission with its submitters, as the signing form loads it (the form of the
/// first submitter). `None` for a submission without submitters.
async fn submission_form(
    state: &AppState,
    submission: &Submission,
) -> Result<Option<Form>, AppError> {
    let Some(first) = submissions::submitters_for(&state.db, &[submission.id])
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    Form::for_submitter(state, first).await.map(Some)
}

/// `GET /submissions/:id`: `submissions/show` in the `plain` layout.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let submission = match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(submission) => submission,
        Err(response) => return Ok(response),
    };
    let Some(form) = submission_form(&state, &submission).await? else {
        return Ok(api::unprocessable(
            "Submissions without submitters are not supported yet",
        ));
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    crate::signing::preview::render_show(
        &state,
        &session,
        Some(&auth),
        &headers,
        &form,
        &locale,
        crate::signing::preview::ShowMode::Show,
    )
    .await
}

/// `DELETE /submissions/:id`: archives the submission (with `submission.archived`), or
/// deletes it with `permanently=true`; then back to the referring page with a notice.
pub async fn destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let submission = match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(submission) => submission,
        Err(response) => return Ok(response),
    };
    let native_stream = crate::templates::folders::hotwire_native(&headers)
        && headers
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("text/vnd.turbo-stream.html"));
    if native_stream {
        return Ok(api::unprocessable(
            "Removing submissions in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    // `params[:permanently].in?(['true', true])`.
    let permanently = matches!(params.get("permanently"), Some(Value::Bool(true)))
        || params.get("permanently").and_then(Value::as_str) == Some("true");
    if permanently {
        let mut tx = state.db.begin().await?;
        let blobs = loco_db::destroy::submissions(&mut tx, &[submission.id]).await?;
        tx.commit().await?;
        crate::purge::purge_later(&state, blobs).await?;
        session.flash_notice(state.views.t(&locale, "submission_has_been_removed", &[]));
    } else {
        submissions::set_archived(&state.db, submission.id, true).await?;
        webhooks::enqueue(
            &state,
            "submission.archived",
            &[EventRecord {
                id: submission.id,
                account_id: submission.account_id,
            }],
        )
        .await;
        session.flash_notice(state.views.t(&locale, "submission_has_been_archived", &[]));
    }
    let fallback = submission
        .template_id
        .map_or_else(|| "/".to_owned(), |id| format!("/templates/{id}"));
    Ok(redirect_back(&state, &headers, &fallback))
}

/// `POST /submissions/:submission_id/unarchive`.
pub async fn unarchive(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let submission = match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(submission) => submission,
        Err(response) => return Ok(response),
    };
    // `update!(archived_at: nil)` writes (and touches `updated_at`) only when archived.
    if submission.archived_at.is_some() {
        submissions::set_archived(&state.db, submission.id, false).await?;
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(
        state
            .views
            .t(&locale, "submission_has_been_unarchived", &[]),
    );
    Ok(redirect_to(
        &state,
        &headers,
        &format!("/submissions/{}", submission.id),
    ))
}

/// `POST /submissions/:submission_id/resend_email`. The controller authorizes
/// `:manage, :resend_all`, which this edition's `Ability` never grants, so every request
/// for a found submission is denied.
pub async fn resend_email(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(_) => Ok(access_denied(&state, &session, &headers)),
        Err(response) => Ok(response),
    }
}

/// `GET /submissions/:submission_id/download`: links to the last completed party's
/// documents (generated when missing), or `[combined_url]` with `combined=true`.
pub async fn download(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let submission = match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(submission) => submission,
        Err(response) => return Ok(response),
    };
    // `submitters.where.not(completed_at: nil).order(:completed_at).last`.
    let last = submissions::submitters_for(&state.db, &[submission.id])
        .await?
        .into_iter()
        .filter(|s| s.completed_at.is_some())
        .max_by_key(|s| (s.completed_at, s.id));
    let Some(last) = last else {
        return Ok(head(StatusCode::NOT_FOUND));
    };
    crate::signing::results::ensure_result_generated(&state, &last).await?;
    if params.str("combined").as_deref() == Some("true") {
        let form = Form::for_submitter(&state, last).await?;
        return Ok(
            match crate::signing::combined::build_combined_url(&state, &form).await? {
                Some(url) => api::ok(&Value::Array(vec![Value::String(url)])),
                None => head(StatusCode::NOT_FOUND),
            },
        );
    }
    let urls = crate::signing::downloads::build_document_urls(&state, last).await?;
    Ok(api::ok(&urls))
}

/// `SubmissionEventsController::SUBMISSION_EVENT_ICONS`.
const EVENT_ICONS: &[(&str, &str)] = &[
    ("view_form", "eye"),
    ("start_form", "player_play"),
    ("complete_form", "check"),
    ("send_email", "mail_forward"),
    ("click_email", "hand_click"),
    ("api_complete_form", "check"),
    ("send_reminder_email", "mail_forward"),
    ("send_2fa_sms", "2fa"),
    ("send_2fa_email", "2fa"),
    ("send_sms", "send"),
    ("phone_verified", "phone_check"),
    ("email_verified", "email_check"),
    ("click_sms", "hand_click"),
    ("decline_form", "x"),
    ("delegate_form", "user_share"),
    ("start_verification", "player_play"),
    ("complete_verification", "check"),
    ("invite_party", "user_plus"),
];

const EVENT_COLORS: [&str; 10] = [
    "bg-red-200",
    "bg-sky-200",
    "bg-emerald-200",
    "bg-yellow-200",
    "bg-purple-200",
    "bg-pink-200",
    "bg-cyan-200",
    "bg-orange-200",
    "bg-lime-200",
    "bg-indigo-200",
];

/// `DetectBrowserDevice.call(user_agent)`.
fn browser_device(user_agent: &str) -> Option<&'static str> {
    use std::sync::LazyLock;
    static MOBILE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy_regex::Regex::new(
            r"(?i)iPhone|iPod|Android.*Mobile|Opera Mini|Opera Mobi|webOS|IEMobile|Windows Phone|BlackBerry|BB10|Mobile",
        )
        .expect("valid regex")
    });
    static TABLET: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy_regex::Regex::new(r"(?i)iPad|Android(?!.*Mobile)|Tablet|Kindle|PlayBook|Silk")
            .expect("valid regex")
    });
    if user_agent.trim().is_empty() {
        return None;
    }
    if MOBILE.is_match(user_agent).unwrap_or(false) {
        return Some("mobile");
    }
    if TABLET.is_match(user_agent).unwrap_or(false) {
        return Some("tablet");
    }
    Some("desktop")
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Ruby's `a || b` over optional strings (`nil` falls through, `""` does not).
fn or<'a>(items: &[Option<&'a str>]) -> Option<&'a str> {
    items.iter().find_map(|v| *v)
}

/// `GET /submissions/:submission_id/events`: the event log modal (`plain` layout).
pub async fn events(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let submission = match authorized_submission(&state, &auth, &session, &headers, &id).await? {
        Ok(submission) => submission,
        Err(response) => return Ok(response),
    };
    if crate::templates::folders::hotwire_native(&headers) {
        return Ok(api::unprocessable(
            "The event log in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    // `_html` translations: the interpolated values are escaped, the text is markup.
    let t = |key: &str, args: &[(&str, String)]| -> String {
        let args: Vec<(&str, String)> = args
            .iter()
            .map(|(k, v)| (*k, loco_views::escape_html(v)))
            .collect();
        state.views.t(&locale, key, &args)
    };
    let account_time = |at: chrono::NaiveDateTime| {
        l10n::time(
            &state,
            &auth.account.locale,
            at,
            &auth.account.timezone,
            "long",
        )
    };

    let template = match submission.template_id {
        Some(id) => loco_db::templates::find(&state.db, id).await?,
        None => None,
    };
    // `(@submission.template_submitters || @submission.template.submitters).pluck('uuid')`.
    let template_submitters = match (&submission.template_submitters, &template) {
        (Some(s), _) => s.0.clone(),
        (None, Some(t)) => t.submitters.0.clone(),
        (None, None) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'submitters' for nil"
            )));
        }
    };
    let uuids: Vec<&str> = template_submitters
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| str_of(s, "uuid").unwrap_or_default())
        .collect();

    let created_by = match submission.created_by_user_id {
        Some(id) => users::find(&state.db, id).await?,
        None => None,
    };
    let source = t(&format!("submission_sources.{}", submission.source), &[]);
    let created_html = if submission.source == "invite" {
        let email = created_by
            .as_ref()
            .map(|u| u.email.clone())
            .ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!("undefined method 'email' for nil"))
            })?;
        t("submission_created_by_email_html", &[("email", email)])
    } else if let Some(user) = &created_by {
        t(
            "submission_created_by_email_via_source_html",
            &[("email", user.email.clone()), ("source", source)],
        )
    } else {
        t("submission_created_via_source_html", &[("source", source)])
    };

    let submitters: Vec<Submitter> =
        submissions::submitters_for(&state.db, &[submission.id]).await?;
    let ids: Vec<i64> = submitters.iter().map(|s| s.id).collect();
    let mut versions: std::collections::HashMap<i64, Vec<signing::SubmitterVersion>> =
        std::collections::HashMap::new();
    for version in signing::submitter_versions(&state.db, &ids).await? {
        versions
            .entry(version.submitter_id)
            .or_default()
            .push(version);
    }
    let mut events = submissions::events_for_submissions(&state.db, &[submission.id]).await?;
    // `order(:event_timestamp)`.
    events.sort_by_key(|e| (e.event_timestamp, e.id));

    let mut items = Vec::new();
    for event in &events {
        let submitter = submitters
            .iter()
            .find(|s| Some(s.id) == event.submitter_id)
            .ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!("undefined method 'uuid' for nil"))
            })?;
        let index = uuids
            .iter()
            .position(|u| *u == submitter.uuid)
            .ok_or_else(|| AppError::Internal(anyhow::anyhow!("undefined method '%' for nil")))?;
        let bg_class = EVENT_COLORS[index % EVENT_COLORS.len()];
        let empty = Vec::new();
        let submitter_versions = versions.get(&submitter.id).unwrap_or(&empty);
        let active = submitter_versions
            .iter()
            .find(|v| v.created_at > event.event_timestamp);
        let data = &event.data.0;
        let kind = event.event_type.as_str();
        let submitter_name = if kind.contains("sms") || kind.contains("phone") {
            or(&[
                str_of(data, "phone"),
                active.and_then(|v| v.phone.as_deref()),
                submitter.phone.as_deref(),
            ])
        } else {
            or(&[
                active.and_then(|v| v.name.as_deref()),
                active.and_then(|v| v.email.as_deref()),
                active.and_then(|v| v.phone.as_deref()),
                submitter.name.as_deref(),
                submitter.email.as_deref(),
                submitter.phone.as_deref(),
            ])
        }
        .unwrap_or_default()
        .to_owned();
        let name_arg = ("submitter_name", submitter_name.clone());

        let invited = (kind == "invite_party")
            .then(|| {
                let uuid = str_of(data, "uuid")?;
                let invited = submitters.iter().find(|s| s.uuid == uuid)?;
                // `@submission.template_submitters.find` (nil raises; the column is set
                // whenever a party is invited).
                let name = submission
                    .template_submitters
                    .as_ref()?
                    .0
                    .as_array()?
                    .iter()
                    .find(|s| str_of(s, "uuid") == Some(uuid))?
                    .get("name")
                    .filter(|n| !n.is_null())
                    .map(crate::api::create::values::ruby_to_s)?;
                let who = or(&[
                    invited.name.as_deref(),
                    invited.email.as_deref(),
                    invited.phone.as_deref(),
                ])
                .unwrap_or_default();
                Some(format!("{who} {name}"))
            })
            .flatten();

        let text = if kind == "complete_verification" {
            t(
                "submission_event_names.complete_verification_by_html",
                &[
                    (
                        "provider",
                        data.get("method")
                            .map(crate::api::create::values::ruby_to_s)
                            .unwrap_or_default(),
                    ),
                    name_arg,
                ],
            )
        } else if let Some(invited) = invited {
            t(
                "submission_event_names.invite_party_by_html",
                &[("invited_submitter_name", invited), name_arg],
            )
        } else if kind == "delegate_form" {
            let from = data
                .get("old_email")
                .filter(|v| !crate::api::create::values::blank(Some(v)))
                .map(crate::api::create::values::ruby_to_s)
                .or_else(|| {
                    submitter_versions
                        .iter()
                        .rev()
                        .find(|v| v.created_at <= event.event_timestamp)
                        .and_then(|v| or(&[v.name.as_deref(), v.phone.as_deref()]))
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            t(
                "submission_event_names.delegate_form_by_html",
                &[
                    ("from", from),
                    (
                        "to",
                        data.get("email")
                            .map(crate::api::create::values::ruby_to_s)
                            .unwrap_or_default(),
                    ),
                ],
            )
        } else if kind.contains("send_") {
            t(
                &format!("submission_event_names.{kind}_to_html"),
                &[name_arg],
            )
        } else if kind.starts_with("bounce_") || kind.starts_with("complaint_") {
            t(&format!("submission_event_names.{kind}_html"), &[name_arg])
        } else {
            t(
                &format!("submission_event_names.{kind}_by_html"),
                &[name_arg],
            )
        };

        let device = data
            .get("ua")
            .and_then(Value::as_str)
            .and_then(browser_device);
        items.push(json!({
            "bg_class": bg_class,
            "icon": EVENT_ICONS
                .iter()
                .find(|(k, _)| *k == kind)
                .map_or("circle_dot", |(_, icon)| *icon),
            "time": account_time(event.event_timestamp),
            "device": device,
            "device_title": device.map(|d| state.views.t(&locale, d, &[])),
            "text": text,
        }));
    }

    Page::new(&state, &session, locale.clone())
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "frame": turbo_frame_request(&headers),
            "created_time": account_time(submission.created_at),
            "created_html": created_html,
            "events": items,
        }))
        .render("submission_events/index.html")
}

/// `GET /submissions/archived` (`SubmissionsArchivedController#index`). The list is a
/// variant of the dashboard's submission list (`templates/_submission`, `Submissions.search`
/// and `Submissions::Filter`), which is ported with the dashboard (issue #16).
pub async fn archived(RequireAuth(_auth): RequireAuth) -> Response {
    api::unprocessable("The archived submissions page is not supported yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_devices_like_detect_browser_device() {
        assert_eq!(browser_device(""), None);
        assert_eq!(
            browser_device("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)"),
            Some("mobile")
        );
        assert_eq!(
            browser_device("Mozilla/5.0 (Linux; Android 14; SM-X710) AppleWebKit/537.36"),
            Some("tablet")
        );
        assert_eq!(
            browser_device("Mozilla/5.0 (Linux; Android 14; Pixel 8) Mobile Safari/537.36"),
            Some("mobile")
        );
        assert_eq!(
            browser_device("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"),
            Some("desktop")
        );
    }
}
