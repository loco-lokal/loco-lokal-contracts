//! `Submissions::Filter` and `Submissions.search` for the submission lists,
//! `SubmissionsFiltersController` (the filter modals), and the locals of
//! `submissions_filters/_applied_filters` and `_filter_button`.
//!
//! Not supported yet (422): filter values that are not plain strings, dates other than
//! `YYYY-MM-DD`, `DD.MM.YYYY` and `YYYY/MM/DD` (Rails parses more, and fails with a 500 on
//! values `Date.parse` rejects), and a modal `path` that is not one of the dashboard lists.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};
use chrono::{Datelike as _, Duration, NaiveDate, TimeZone as _, Utc, Weekday};
use loco_db::dashboard::SubmissionListFilter;
use serde_json::{Map, Value, json};

use crate::{
    api::{
        self, Params,
        templates::blank,
        time::{account_zone, end_of_day, parse_in_zone},
    },
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    state::AppState,
    templates::listings::{FILTER_PARAMS, url_for},
};

/// `Submissions::Filter::DATE_PARAMS`.
const DATE_PARAMS: &[&str] = &[
    "completed_at_from",
    "completed_at_to",
    "created_at_from",
    "created_at_to",
];

/// `SubmissionsFiltersController::ALLOWED_NAMES`.
const ALLOWED_NAMES: &[&str] = &["author", "folder", "completed_at", "status", "created_at"];

/// The filtered list, or the 422 of an unsupported filter value.
pub(crate) type Parsed<T> = Result<T, Response>;

/// A request parameter as a string, `None` when missing; `Err` for arrays and hashes.
fn scalar(params: &Params, key: &str) -> Result<Option<String>, ()> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Number(n)) => Ok(Some(n.to_string())),
        Some(Value::Bool(b)) => Ok(Some(b.to_string())),
        Some(_) => Err(()),
    }
}

/// A present (non-blank) string parameter.
fn present(params: &Params, key: &str) -> Option<String> {
    scalar(params, key)
        .ok()
        .flatten()
        .filter(|v| !v.trim().is_empty())
}

/// `params.permit(*Submissions::Filter::ALLOWED_PARAMS).compact_blank`, in that order.
pub(crate) fn filter_params(params: &Params) -> Vec<(&'static str, String)> {
    FILTER_PARAMS
        .iter()
        .filter_map(|key| present(params, key).map(|v| (*key, v)))
        .collect()
}

/// The checks shared by every list: filter values must be strings.
pub(crate) fn unsupported_params(params: &Params) -> Option<Response> {
    let keys = FILTER_PARAMS
        .iter()
        .chain(&["q", "scope", "archived", "page"]);
    for key in keys {
        if scalar(params, key).is_err() {
            return Some(api::unprocessable(format!(
                "Filtering by a non-string `{key}` parameter is not supported yet"
            )));
        }
    }
    None
}

/// `ActiveModel::Type::Integer`'s cast of a string: `to_i` when it starts with a number,
/// else `nil`.
pub(crate) fn ruby_integer(value: &str) -> Option<i64> {
    let trimmed = value.trim_start();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    digits
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| api::params::to_i(value))
}

/// The formats `Date.parse` and `TimeZone#parse` both read alike.
const DATE_FORMATS: &[&str] = &["%Y-%m-%d", "%d.%m.%Y", "%Y/%m/%d"];

/// `Date.parse(value)` for the formats this port reads.
fn parse_plain_date(value: &str) -> Option<NaiveDate> {
    DATE_FORMATS
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(value.trim(), f).ok())
}

/// `tz.parse(value)` for the date filters.
fn parse_date(value: &str, tz: chrono_tz::Tz) -> Option<chrono::DateTime<Utc>> {
    parse_in_zone(value, tz)
}

/// The `Submissions::Filter` conditions of the request, plus `Submissions.search` with
/// `search_template: true` for `q`.
pub(crate) async fn list_filter<'a>(
    state: &AppState,
    auth: &Auth,
    params: &Params,
    q: Option<&str>,
    store: &'a mut FilterStore,
) -> Result<Parsed<SubmissionListFilter<'a>>, AppError> {
    let tz = account_zone(&auth.account.timezone);
    let mut dates = [None; 4];
    for (i, key) in DATE_PARAMS.iter().enumerate() {
        if let Some(value) = present(params, key) {
            match parse_date(&value, tz) {
                Some(time) => dates[i] = Some(time),
                None => {
                    return Ok(Err(api::unprocessable(format!(
                        "Filtering by the date {value:?} in `{key}` is not supported yet"
                    ))));
                }
            }
        }
    }
    // Active Model's integer cast: a value without a leading number matches nothing.
    let template_id = present(params, "template_id").map(|id| ruby_integer(&id).unwrap_or(-1));
    let created_by_user_id = match present(params, "author") {
        Some(email) => Some(
            loco_db::users::find_id_in_account_by_email(&state.db, auth.account.id, &email)
                .await?
                .unwrap_or(-1),
        ),
        None => None,
    };
    if let Some(folder) = present(params, "folder") {
        let mut ids =
            loco_db::templates::filter_folders_by_full_name(&state.db, auth.account.id, &folder)
                .await?;
        if !ids.is_empty() {
            ids.extend(loco_db::templates::subfolder_ids(&state.db, &ids).await?);
        }
        store.folder_ids = Some(ids);
    }
    if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
        if loco_db::search::enabled(&state.db).await? {
            store.ids = Some(
                loco_db::search::matching_submission_ids(&state.db, auth.account.id, q).await?,
            );
            let mut accounts = vec![auth.account.id];
            accounts.extend(
                loco_db::users::linked_parent_account_id(&state.db, auth.account.id).await?,
            );
            store.template_ids = Some(
                loco_db::search::matching_ids(&state.db, "Template", &accounts, q, false).await?,
            );
        } else {
            store.like = Some(api::like_pattern(q));
        }
    }
    store.status = present(params, "status");
    let completed = dates[0].is_some() || dates[1].is_some();
    Ok(Ok(SubmissionListFilter {
        account_id: auth.account.id,
        archived: false,
        ids: store.ids.as_deref(),
        template_ids: store.template_ids.as_deref(),
        like: store.like.as_deref(),
        created_by_user_id,
        template_id,
        folder_ids: store.folder_ids.as_deref(),
        status: store.status.as_deref(),
        created_at_from: dates[2].map(|t| t.naive_utc()),
        created_at_to: dates[3].map(|t| end_of_day(t, tz).naive_utc()),
        completed_at_from: dates[0].map(|t| t.naive_utc()),
        completed_at_to: dates[1].map(|t| end_of_day(t, tz).naive_utc()),
        order_completed: store.status.as_deref() == Some("completed") || completed,
        search_template: true,
    }))
}

/// Owned values a [`SubmissionListFilter`] borrows.
#[derive(Default)]
pub(crate) struct FilterStore {
    ids: Option<Vec<i64>>,
    template_ids: Option<Vec<i64>>,
    like: Option<String>,
    folder_ids: Option<Vec<i64>>,
    status: Option<String>,
}

/// `request.query_parameters` as an ordered map.
pub(crate) fn query_map(params: &Params) -> Map<String, Value> {
    params.0.as_object().cloned().unwrap_or_default()
}

/// `params.permit(:q, :scope, :archived).merge(filter_params)`.
fn query_params(params: &Params) -> Map<String, Value> {
    let mut map = Map::new();
    for key in ["q", "scope", "archived"] {
        if let Ok(Some(value)) = scalar(params, key) {
            map.insert(key.into(), Value::String(value));
        }
    }
    for (key, value) in filter_params(params) {
        map.insert(key.into(), Value::String(value));
    }
    map
}

/// `submissions_filter_path(name, query)`.
fn filter_path(name: &str, query: &Map<String, Value>) -> String {
    url_for(&format!("/submissions_filters/{name}"), query)
}

/// `url_for(params: request.query_parameters.except(*keys))`.
fn without(path: &str, query: &Map<String, Value>, keys: &[&str]) -> String {
    let mut query = query.clone();
    for key in keys {
        query.shift_remove(*key);
    }
    url_for(path, &query)
}

/// `url_for(params: request.query_parameters.merge(key => value))`.
pub(crate) fn merged(path: &str, query: &Map<String, Value>, key: &str, value: &str) -> String {
    let mut query = query.clone();
    query.insert(key.into(), Value::String(value.into()));
    url_for(path, &query)
}

/// The chip of a date range: `l(Date.parse(value))`, `∞` and `t('today')`.
fn date_chip(
    state: &AppState,
    auth: &Auth,
    params: &Params,
    name: &str,
    path: &str,
    modal: &Map<String, Value>,
    query: &Map<String, Value>,
) -> Value {
    let from = present(params, &format!("{name}_from"));
    let to = present(params, &format!("{name}_to"));
    if from.is_none() && to.is_none() {
        return Value::Null;
    }
    let locale = &auth.account.locale;
    let l = |value: &str| {
        parse_plain_date(value).map_or_else(
            || value.to_owned(),
            |date| crate::l10n::date(state, locale, date, "default"),
        )
    };
    let mut remove = modal.clone();
    remove.insert("with_remove".into(), Value::Bool(true));
    json!({
        "same": from == to,
        "from": from.as_deref().map_or_else(|| "∞".to_owned(), l),
        "to": to.as_deref().map_or_else(|| state.views.t(locale, "today", &[]), l),
        "modal_url": filter_path(name, &remove),
        "remove_url": without(path, query, &[&format!("{name}_from"), &format!("{name}_to")]),
    })
}

/// `_applied_filters`' `filter_names`: `request.query_parameters.keys` map to the first
/// one they start with.
const NAMES: &[&str] = &[
    "status",
    "archived",
    "template",
    "folder",
    "author",
    "completed_at",
    "created_at",
];

/// Options of the applied filters.
pub(crate) struct AppliedOptions<'a> {
    /// `url_for` of the list.
    pub path: &'a str,
    pub with_status: bool,
    pub with_archived: bool,
    /// `@filter_template`'s name.
    pub template_name: Option<String>,
}

/// Whether the dates of the request parse as `Date.parse` does in the chips.
pub(crate) fn dates_supported(params: &Params) -> Option<Response> {
    for key in DATE_PARAMS {
        if let Some(value) = present(params, key)
            && parse_plain_date(&value).is_none()
        {
            return Some(api::unprocessable(format!(
                "Showing the date {value:?} of `{key}` is not supported yet"
            )));
        }
    }
    None
}

/// The locals of `submissions_filters/_applied_filters` and `_filter_button`.
pub(crate) async fn applied(
    state: &AppState,
    auth: &Auth,
    params: &Params,
    options: AppliedOptions<'_>,
) -> Result<Value, AppError> {
    let path = options.path;
    let query = query_map(params);
    let mut modal = query_params(params);
    modal.insert("path".into(), Value::String(path.to_owned()));
    let mut remove_modal = modal.clone();
    remove_modal.insert("with_remove".into(), Value::Bool(true));

    let mut ordered: Vec<&str> = Vec::new();
    for key in query.keys() {
        if let Some(name) = NAMES.iter().find(|n| key.starts_with(*n))
            && !ordered.contains(name)
        {
            ordered.push(name);
        }
    }
    let mut order = Map::new();
    for name in NAMES {
        let index = ordered
            .iter()
            .rev()
            .position(|n| n == name)
            .map_or(ordered.len() + 1, |i| i + 1);
        order.insert((*name).into(), json!(index));
    }

    let status = scalar(params, "status").ok().flatten();
    let status_icon = match status.as_deref() {
        Some("declined") => Some("x_circle"),
        Some("expired") => Some("clock_cancel"),
        Some("partially_completed") => Some("clock_edit"),
        Some("sent") => Some("send"),
        Some("opened") => Some("mail_opened"),
        _ => None,
    };
    let current_status = status
        .as_deref()
        .filter(|s| matches!(*s, "all" | "pending" | "completed"))
        .unwrap_or("all");
    let status_icon_of = |s: &str| match s {
        "pending" => "clock",
        "completed" => "circle_check",
        _ => "list",
    };

    let archived = options.with_archived && params.str("archived").as_deref() == Some("true");
    let folder = present(params, "folder");
    let author = present(params, "author");
    let author_name = match &author {
        Some(email) => Some(
            loco_db::dashboard::account_user_by_email(&state.db, auth.account.id, email)
                .await?
                .map_or_else(
                    || "NA".to_owned(),
                    |(first, last)| {
                        [first, last]
                            .into_iter()
                            .flatten()
                            .filter(|n| !n.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    },
                ),
        ),
        None => None,
    };
    let completed_at = date_chip(state, auth, params, "completed_at", path, &modal, &query);
    let created_at = date_chip(state, auth, params, "created_at", path, &modal, &query);
    let has_chips = archived
        || options.template_name.is_some()
        || folder.is_some()
        || author.is_some()
        || !completed_at.is_null()
        || !created_at.is_null();
    let with_status_button = options.with_status && status_icon.is_none();
    let advanced = filter_params(params)
        .iter()
        .any(|(key, value)| *key != "status" || !matches!(value.as_str(), "pending" | "completed"));

    let mut modal_urls = Map::new();
    let mut remove_modal_urls = Map::new();
    for name in ALLOWED_NAMES {
        modal_urls.insert((*name).into(), json!(filter_path(name, &modal)));
        remove_modal_urls.insert((*name).into(), json!(filter_path(name, &remove_modal)));
    }
    Ok(json!({
        "status": status,
        "status_icon": status_icon,
        "current_status": current_status,
        "current_status_icon": status_icon_of(current_status),
        "with_status_button": with_status_button,
        "with_status_dropdown": with_status_button && !has_chips,
        "has_chips": has_chips,
        "archived": archived,
        "template_name": options.template_name,
        "folder": folder,
        "author": author,
        "author_name": author_name,
        "completed_at": completed_at,
        "created_at": created_at,
        "order": order,
        "advanced": advanced,
        "modal_urls": modal_urls,
        "remove_modal_urls": remove_modal_urls,
        "status_urls": {
            "all": without(path, &query, &["status"]),
            "pending": merged(path, &query, "status", "pending"),
            "completed": merged(path, &query, "status", "completed"),
        },
        "without": {
            "status": without(path, &query, &["status"]),
            "archived": without(path, &query, &["archived"]),
            "template_id": without(path, &query, &["template_id"]),
            "folder": without(path, &query, &["folder"]),
            "author": without(path, &query, &["author"]),
        },
    }))
}

/// The list a filter modal submits to: `url_for(**recognize_path(URI(params[:path]).path))`.
fn modal_action(path: &str) -> Option<String> {
    let path = match url::Url::parse(path) {
        Ok(url) => url.path().to_owned(),
        Err(_) => path.split(['?', '#']).next().unwrap_or_default().to_owned(),
    };
    let trimmed = path.trim_end_matches('/');
    match trimmed {
        "" | "/dashboard" => Some("/".to_owned()),
        "/submissions" | "/templates" | "/search" | "/templates/archived" | "/templates/shared" => {
            Some(trimmed.to_owned())
        }
        _ => {
            let id = trimmed.strip_prefix("/folders/")?;
            (!id.is_empty() && !id.contains('/')).then(|| format!("/folders/{id}"))
        }
    }
}

/// `_date_buttons`: ranges around today in the account's zone.
fn date_buttons(auth: &Auth) -> Value {
    let tz = account_zone(&auth.account.timezone);
    let now = Utc::now();
    let today = tz.from_utc_datetime(&now.naive_utc()).date_naive();
    let us = [
        "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "HST", "HDT", "AKST", "AKDT",
    ]
    .contains(&crate::l10n::timezone_abbr(&auth.account.timezone, now.naive_utc()).as_str());
    let week_start = if us { Weekday::Sun } else { Weekday::Mon };
    let begin_week = |d: NaiveDate| {
        let back = (7 + d.weekday().num_days_from_monday() - week_start.num_days_from_monday()) % 7;
        d - Duration::days(i64::from(back))
    };
    let month_start = |d: NaiveDate| d.with_day(1).unwrap_or(d);
    let month_end = |d: NaiveDate| {
        let next = if d.month() == 12 {
            NaiveDate::from_ymd_opt(d.year() + 1, 1, 1)
        } else {
            NaiveDate::from_ymd_opt(d.year(), d.month() + 1, 1)
        };
        next.map_or(d, |n| n - Duration::days(1))
    };
    let this_week = begin_week(today);
    let last_week = begin_week(today - Duration::days(7));
    let last_month = month_start(today) - Duration::days(1);
    // `current_time - 1.month` keeps the day where it can; any day of last month gives
    // the same range.
    let range = |label: &str, from: NaiveDate, to: NaiveDate| json!({ "label": label, "from": from.to_string(), "to": to.to_string() });
    json!([
        range("today", today, today),
        range(
            "yesterday",
            today - Duration::days(1),
            today - Duration::days(1)
        ),
        range("this_week", this_week, this_week + Duration::days(6)),
        range("last_week", last_week, last_week + Duration::days(6)),
        range("this_month", month_start(today), month_end(today)),
        range("last_month", month_start(last_month), last_month),
        range(
            "this_year",
            NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap_or(today),
            NaiveDate::from_ymd_opt(today.year(), 12, 31).unwrap_or(today),
        ),
    ])
}

/// `GET /submissions_filters/:name`.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(name): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    if !ALLOWED_NAMES.contains(&name.as_str()) {
        // `head :not_found`.
        return Ok((
            StatusCode::NOT_FOUND,
            [(axum::http::header::CONTENT_TYPE, "text/html")],
        )
            .into_response());
    }
    if crate::templates::folders::hotwire_native(&headers) {
        return Ok(api::unprocessable(
            "Showing the submission filters in the Hotwire Native apps is not supported yet",
        ));
    }
    if let Some(response) = unsupported_params(&params) {
        return Ok(response);
    }
    let raw_path = scalar(&params, "path").ok().flatten().unwrap_or_default();
    let Some(action) = modal_action(&raw_path) else {
        return Ok(api::unprocessable(format!(
            "Filtering the page {raw_path:?} is not supported yet"
        )));
    };
    let locale = locale::app_locale(&state, Some(&auth), None);

    // `params.permit(*(ALLOWED_PARAMS - [the modal's own params]))`.
    let own: &[&str] = match name.as_str() {
        "completed_at" => &["completed_at_from", "completed_at_to"],
        "created_at" => &["created_at_from", "created_at_to"],
        "author" => &["author"],
        "folder" => &["folder"],
        _ => &["status"],
    };
    let default_params: Vec<(&str, Option<String>)> = FILTER_PARAMS
        .iter()
        .filter(|key| !own.contains(key))
        .filter_map(|key| {
            params
                .get(key)
                .map(|_| (*key, scalar(&params, key).ok().flatten()))
        })
        .collect();
    let mut hidden: Vec<Value> = Vec::new();
    for key in ["q", "scope", "archived"] {
        if let Some(value) = present(&params, key) {
            hidden.push(json!([key, value]));
        }
    }
    for (key, value) in &default_params {
        if let Some(value) = value.as_ref().filter(|v| !v.trim().is_empty()) {
            hidden.push(json!([key, value]));
        }
    }
    let remove_url = if params.get("with_remove").is_some_and(|v| !blank(v)) {
        let mut query = Map::new();
        for key in ["q", "scope", "archived"] {
            if let Some(value) = params.get(key) {
                query.insert(key.into(), value.clone());
            }
        }
        for (key, value) in &default_params {
            query.insert(
                (*key).into(),
                value.clone().map_or(Value::Null, Value::String),
            );
        }
        let mut parts = Vec::new();
        crate::templates::listings::to_query(&Value::Object(query), "", &mut parts);
        Some(format!("{action}?{}", parts.join("&")))
    } else {
        None
    };

    let mut modal = json!({
        "name": name,
        "title": state.views.t(&locale, &name, &[]),
        "action": action,
        "hidden": hidden,
        "remove_url": remove_url,
    });
    match name.as_str() {
        "author" => {
            let selected = present(&params, "author").unwrap_or_else(|| auth.user.email.clone());
            let options: Vec<Value> =
                loco_db::dashboard::author_options(&state.db, auth.account.id)
                    .await?
                    .into_iter()
                    .map(|(first, last, email)| {
                        let label = [first, last]
                            .into_iter()
                            .flatten()
                            .filter(|n| !n.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        json!({ "label": label, "email": email, "selected": email == selected })
                    })
                    .collect();
            modal["authors"] = json!(options);
        }
        "folder" => modal["folder"] = json!(scalar(&params, "folder").ok().flatten()),
        "status" => {
            let status = present(&params, "status");
            modal["statuses"] = json!(
                [
                    "",
                    "pending",
                    "completed",
                    "partially_completed",
                    "sent",
                    "opened",
                    "declined",
                    "expired"
                ]
                .iter()
                .map(|value| json!({
                    "value": value,
                    "checked": status.as_deref() == Some(*value) || (value.is_empty() && status.is_none()),
                }))
                .collect::<Vec<_>>()
            );
        }
        _ => {
            modal["from"] = json!(scalar(&params, &format!("{name}_from")).ok().flatten());
            modal["to"] = json!(scalar(&params, &format!("{name}_to")).ok().flatten());
            modal["date_buttons"] = date_buttons(&auth);
        }
    }

    if headers.contains_key("turbo-frame") {
        let html = state.views.render(
            "submissions_filters/show.html",
            json!({
                "locale": locale,
                "csrf_token": session.csrf_token(),
                "layout": "layouts/turbo_rails_frame.html",
                "modal": modal,
            }),
        )?;
        return Ok(Html(html).into_response());
    }
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(
            json!({ "layout": "layouts/application.html", "robots_noindex": true, "modal": modal }),
        )
        .render("submissions_filters/show.html")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_list_paths() {
        assert_eq!(modal_action("").as_deref(), Some("/"));
        assert_eq!(
            modal_action("/submissions/").as_deref(),
            Some("/submissions")
        );
        assert_eq!(
            modal_action("http://x/search?q=1").as_deref(),
            Some("/search")
        );
        assert_eq!(modal_action("/folders/12").as_deref(), Some("/folders/12"));
        assert_eq!(modal_action("/nope"), None);
    }

    #[test]
    fn casts_integers_like_active_model() {
        assert_eq!(ruby_integer("12"), Some(12));
        assert_eq!(ruby_integer(" 12abc"), Some(12));
        assert_eq!(ruby_integer("-3"), Some(-3));
        assert_eq!(ruby_integer("abc"), None);
        assert_eq!(ruby_integer(""), None);
    }
}
