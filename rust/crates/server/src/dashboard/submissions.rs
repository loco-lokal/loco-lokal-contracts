//! `SubmissionsDashboardController#index` (`/submissions`, and `/` with the
//! `dashboard_view=submissions` cookie), and the `templates/_submission` cards it shares
//! with the template dashboard's search results.
//!
//! Not supported yet (422): Turbo infinite scroll and the Hotwire Native apps.

use axum::{extract::State, http::HeaderMap, response::Response};
use loco_db::dashboard::{self, ListedSubmission, ListedSubmitter, SubmissionListFilter};
use serde_json::{Value, json};

use super::filters::{self, AppliedOptions, FilterStore};
use crate::{
    api::Params,
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    state::AppState,
    templates::listings::{Pager, TAGGED_EMAIL, name_parts, query_param, search_json},
};

/// `Pagy::OPTIONS[:limit]`.
pub(crate) const DEFAULT_LIMIT: i64 = 10;

/// `SubmissionsController::STATUS_BADGES`.
fn badge(status: &str) -> &'static str {
    match status {
        "completed" => "badge-success",
        "opened" => "badge-warning",
        "declined" => "badge-error",
        _ => "badge-info",
    }
}

/// `SubmissionsController::STATUS_ICONS`.
fn status_icon(status: &str) -> &'static str {
    match status {
        "sent" => "send",
        "completed" => "circle_check",
        "opened" => "mail_opened",
        "declined" => "x_circle",
        _ => "clock",
    }
}

/// `Submitter#status`.
fn status(submitter: &ListedSubmitter) -> &'static str {
    if submitter.declined_at.is_some() {
        "declined"
    } else if submitter.completed_at.is_some() {
        "completed"
    } else if submitter.opened_at.is_some() {
        "opened"
    } else if submitter.sent_at.is_some() {
        "sent"
    } else {
        "awaiting"
    }
}

/// `full_name.presence || email.sub(/\+\w+@/, '@')`.
pub(crate) fn display_name(first: Option<&str>, last: Option<&str>, email: &str) -> String {
    let full = [first, last]
        .into_iter()
        .flatten()
        .filter(|n| !n.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if full.is_empty() {
        TAGGED_EMAIL.replace(email, "@").into_owned()
    } else {
        full
    }
}

/// `submission.expired?`.
pub(crate) fn expired(submission: &ListedSubmission) -> bool {
    submission
        .expire_at
        .is_some_and(|at| at <= chrono::Utc::now().naive_utc())
}

/// The `uuid`s of `template_submitters` (or the template's `submitters`).
fn party_uuids(submission: &ListedSubmission) -> Vec<String> {
    let text = submission
        .template_submitters
        .as_deref()
        .or(submission.template_submitters_json.as_deref())
        .unwrap_or("[]");
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item.get("uuid")
                .map(crate::api::create::values::ruby_to_s)
                .unwrap_or_default()
        })
        .collect()
}

/// Whether every card can be rendered as Rails renders it.
pub(crate) fn unsupported_cards(
    rows: &[ListedSubmission],
    submitters: &[ListedSubmitter],
) -> Option<&'static str> {
    for row in rows {
        let parties = party_uuids(row);
        let matched: Vec<&ListedSubmitter> = parties
            .iter()
            .filter_map(|uuid| {
                submitters
                    .iter()
                    .find(|s| s.submission_id == row.id && &s.uuid == uuid)
            })
            .collect();
        if row.template_id.is_some() && row.template_name.is_none() {
            return Some("Listing a submission whose template is missing is not supported yet");
        }
        if row.template_name.is_none() && row.template_submitters.is_none() {
            return Some(
                "Listing a submission without a template or recipients is not supported yet",
            );
        }
        if matched.len() != 1
            && row.completed_at.is_some()
            && matched.iter().all(|s| s.completed_at.is_none())
        {
            return Some(
                "Listing a completed submission without completed recipients is not supported yet",
            );
        }
        if row.created_by_email.is_none() && row.template_author_email.is_none() {
            return Some("Listing a submission without an author is not supported yet");
        }
    }
    None
}

/// The locals of each `templates/_submission` card.
pub(crate) fn cards(
    state: &AppState,
    auth: &Auth,
    rows: &[ListedSubmission],
    submitters: &[ListedSubmitter],
) -> Vec<Value> {
    let time = |at| {
        crate::l10n::time(
            state,
            &auth.account.locale,
            at,
            &auth.account.timezone,
            "short",
        )
    };
    let origin = state.default_url();
    rows.iter()
        .map(|row| {
            let is_expired = expired(row);
            let completed = row.completed_at.is_some();
            let matched: Vec<&ListedSubmitter> = party_uuids(row)
                .iter()
                .filter_map(|uuid| {
                    submitters
                        .iter()
                        .find(|s| s.submission_id == row.id && &s.uuid == uuid)
                })
                .collect();
            let list: Vec<Value> = matched
                .iter()
                .map(|s| {
                    let st = status(s);
                    json!({
                        "id": s.id,
                        "slug": s.slug,
                        "label": s.name.clone().or_else(|| s.email.clone()).or_else(|| s.phone.clone()),
                        "status": st,
                        "badge": badge(st),
                        "icon": status_icon(st),
                        "status_at": time(s.declined_at.or(s.completed_at).or(s.opened_at).or(s.sent_at).unwrap_or(s.created_at)),
                        "completed": s.completed_at.is_some(),
                        "declined": s.declined_at.is_some(),
                        "editable": s.completed_at.is_none() && !completed && !s.started
                            && row.archived_at.is_none() && !is_expired && s.declined_at.is_none(),
                        "is_me": s.email.as_deref() == Some(auth.user.email.as_str()),
                        "form_url": format!("{origin}/s/{}", s.slug),
                    })
                })
                .collect();
            let latest = matched
                .iter()
                .filter(|s| s.completed_at.is_some())
                .fold(None::<&&ListedSubmitter>, |best, s| match best {
                    Some(b) if b.completed_at >= s.completed_at => Some(b),
                    _ => Some(s),
                })
                .map(|s| {
                    let st = status(s);
                    json!({
                        "status": st,
                        "badge": badge(st),
                        "status_at": time(s.declined_at.or(s.completed_at).or(s.opened_at).or(s.sent_at).unwrap_or(s.created_at)),
                    })
                });
            let sign_now = matched.iter().find(|s| {
                s.completed_at.is_none()
                    && s.declined_at.is_none()
                    && s.email.as_deref() == Some(auth.user.email.as_str())
            });
            let author_name = match &row.created_by_email {
                Some(email) => display_name(
                    row.created_by_first_name.as_deref(),
                    row.created_by_last_name.as_deref(),
                    email,
                ),
                None => display_name(
                    row.template_author_first_name.as_deref(),
                    row.template_author_last_name.as_deref(),
                    row.template_author_email.as_deref().unwrap_or_default(),
                ),
            };
            let title = row.name.clone().or_else(|| row.template_name.clone()).unwrap_or_default();
            json!({
                "id": row.id,
                "template": row.template_id.zip(row.template_name.as_ref()).map(|(id, name)| json!({ "id": id, "name": name })),
                "name_parts": name_parts(&title),
                "author_name": author_name,
                "created_at": time(row.created_at),
                "completed": completed,
                "expired": is_expired,
                "expire_at": row.expire_at.map(time),
                "archived": row.archived_at.is_some(),
                "template_archived": row.template_archived_at.is_some(),
                "submitters": list,
                "latest": latest,
                "sign_now_slug": sign_now.map(|s| s.slug.clone()),
            })
        })
        .collect()
}

/// The 422 for the branches this port does not render.
pub(crate) fn unsupported_request(headers: &HeaderMap) -> Option<Response> {
    if headers.contains_key("x-turbo-infinite-scroll") {
        return Some(crate::api::unprocessable(
            "Turbo infinite scroll of the dashboard lists is not supported yet",
        ));
    }
    if crate::templates::folders::hotwire_native(headers) {
        return Some(crate::api::unprocessable(
            "The dashboard in the Hotwire Native apps is not supported yet",
        ));
    }
    None
}

/// A page of submissions with their total, and the card locals.
pub(crate) async fn load_page(
    state: &AppState,
    filter: &SubmissionListFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ListedSubmission>, Vec<ListedSubmitter>), AppError> {
    let rows = dashboard::list_submissions(&state.db, filter, Some(limit), offset).await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let submitters = if ids.is_empty() {
        Vec::new()
    } else {
        dashboard::listed_submitters(&state.db, &ids).await?
    };
    Ok((rows, submitters))
}

/// `GET /submissions`; `path` is `url_for` of the page (`/` through the dashboard).
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    render(
        &state,
        &auth,
        &session,
        &headers,
        &params,
        "/submissions",
        "/submissions",
    )
    .await
}

pub(crate) async fn render(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    params: &Params,
    path: &str,
    request_path: &str,
) -> Result<Response, AppError> {
    if let Some(response) = unsupported_request(headers)
        .or_else(|| filters::unsupported_params(params))
        .or_else(|| filters::dates_supported(params))
    {
        return Ok(response);
    }
    let q = query_param(params);
    let mut store = FilterStore::default();
    let filter = match filters::list_filter(state, auth, params, q.as_deref(), &mut store).await? {
        Ok(filter) => filter,
        Err(response) => return Ok(response),
    };
    let count = dashboard::count_submissions(&state.db, &filter).await?;
    let pager = Pager::new(params, DEFAULT_LIMIT, count)?;
    let (rows, submitters) = if pager.in_range {
        load_page(state, &filter, pager.limit, pager.offset).await?
    } else {
        (Vec::new(), Vec::new())
    };
    if let Some(message) = unsupported_cards(&rows, &submitters) {
        return Ok(crate::api::unprocessable(message));
    }
    let filter_present = !filters::filter_params(params).is_empty();
    let status_present = params
        .get("status")
        .is_some_and(|v| !crate::api::templates::blank(v));
    let applied = filters::applied(
        state,
        auth,
        params,
        AppliedOptions {
            path,
            with_status: true,
            with_archived: false,
            template_name: None,
        },
    )
    .await?;
    let view_archived = dashboard::archived_submissions_exist(&state.db, auth.account.id).await?;
    let locale = locale::app_locale(state, Some(auth), None);
    let view_archived_html = state.views.render(
        "submissions_dashboard/_view_archived.html",
        json!({ "locale": locale, "view_archived": view_archived }),
    )?;
    Page::new(state, session, locale)
        .auth(Some(auth))
        .with(json!({
            "robots_noindex": request_path != "/",
            "q": q,
            "filter_present": filter_present,
            "status": params.str("status"),
            "show_tabs": count >= 5 || status_present || filter_present,
            "search": search_json(path, params),
            "filters": applied,
            "submissions": cards(state, auth, &rows, &submitters),
            "pagy": pager.json(path, params),
            "view_archived_html": view_archived_html,
            "dropzone_form_id": uuid::Uuid::new_v4().to_string(),
            "upload_form_id": uuid::Uuid::new_v4().to_string(),
        }))
        .render("submissions_dashboard/index.html")
}
