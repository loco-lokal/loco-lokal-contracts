//! `TemplatesDashboardController#index` (`/templates`, and `/` by default): the top-level
//! folders (with the default and shared folders pinned when they do not fit inline), the
//! default folder's templates (or the shared ones), the search over all templates with the
//! matching submissions when no template matches, the app tour and the upload dropzone.
//!
//! Not supported yet (422): Turbo infinite scroll and the Hotwire Native apps.

use axum::{extract::State, http::HeaderMap, response::Response};
use chrono::{Duration, Utc};
use loco_db::{
    dashboard,
    templates::{self, ListFilter},
};
use serde_json::{Map, Value, json};

use super::{filters::FilterStore, submissions};
use crate::{
    api::{self, Params},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::listings::{
        FOLDERS_PER_PAGE, Pager, TEMPLATES_PER_PAGE, cards, folder_json, param_to_i, query_param,
        search_filter, search_json, selected_order, shared_account_ids, url_for,
    },
};

/// `SHOW_TEMPLATES_FOLDERS_THRESHOLD`.
const SHOW_TEMPLATES_FOLDERS_THRESHOLD: i64 = 9;
/// `UserConfig::SHOW_APP_TOUR`.
const SHOW_APP_TOUR: &str = "show_app_tour";

/// `GET /templates`.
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
        "/templates",
        "/templates",
    )
    .await
}

fn count_of(len: usize) -> i64 {
    i64::try_from(len).unwrap_or(i64::MAX)
}

fn slice<T: Clone>(items: &[T], offset: i64, limit: i64) -> Vec<T> {
    items
        .iter()
        .skip(usize::try_from(offset.max(0)).unwrap_or(usize::MAX))
        .take(usize::try_from(limit.max(0)).unwrap_or(usize::MAX))
        .cloned()
        .collect()
}

/// The dashboard with `path` as `url_for` (`/` through `DashboardController`).
#[allow(clippy::too_many_lines)]
pub(crate) async fn render(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    params: &Params,
    path: &str,
    request_path: &str,
) -> Result<Response, AppError> {
    if let Some(response) = submissions::unsupported_request(headers) {
        return Ok(response);
    }
    let q = query_param(params);
    let order = selected_order(headers);
    let default_folder = templates::default_folder(&state.db, auth.account.id).await?;

    // `TemplateFolders.filter_active_folders`, `.search` and `.sort` of the top level.
    let like = q.as_deref().map(api::like_pattern);
    let folders = dashboard::root_folders(
        &state.db,
        auth.account.id,
        q.is_none().then_some(default_folder),
        like.as_deref(),
        &order,
    )
    .await?;
    let shared_with = shared_account_ids(auth);

    // `load_folders`.
    let (pager, shown_folders, show_default_folder, show_shared_folder, show_shared_inline) = if q
        .is_some()
    {
        let count = count_of(folders.len());
        let page = if count > SHOW_TEMPLATES_FOLDERS_THRESHOLD {
            param_to_i(params.get("page"))
        } else {
            1
        };
        let pager = Pager::at(params, page, FOLDERS_PER_PAGE, count)?;
        let shown = if pager.in_range {
            slice(&folders, pager.offset, pager.limit)
        } else {
            Vec::new()
        };
        (pager, shown, false, false, false)
    } else {
        let folders_count = count_of(folders.len());
        let shared_exists = match shared_with.as_deref() {
            Some(ids) => {
                let filter = ListFilter {
                    shared_with: Some(ids),
                    order: "created_at",
                    user_account_id: auth.account.id,
                    ..ListFilter::default()
                };
                templates::count_cards(&state.db, &filter).await? > 0
            }
            None => false,
        };
        let default_ids = [default_folder];
        let default_has_templates = templates::count_cards(
            &state.db,
            &ListFilter {
                account_id: Some(auth.account.id),
                folder_ids: Some(&default_ids),
                order: "created_at",
                user_account_id: auth.account.id,
                ..ListFilter::default()
            },
        )
        .await?
            > 0;
        let show_inline_folders = folders_count + i64::from(shared_exists && default_has_templates)
            <= SHOW_TEMPLATES_FOLDERS_THRESHOLD;
        let show_shared_inline = shared_exists && !default_has_templates && show_inline_folders;
        let show_shared_in_grid = shared_exists && !show_shared_inline;
        let show_default_in_grid = !show_inline_folders && default_has_templates;
        let pinned = i64::from(show_default_in_grid) + i64::from(show_shared_in_grid);
        let page = if show_inline_folders {
            1
        } else {
            param_to_i(params.get("page")).max(1)
        };
        let pager = Pager::at(params, page, FOLDERS_PER_PAGE, folders_count + pinned)?;
        if !pager.in_range {
            // `raise_range_error: true`, rescued with `redirect_to request.path`.
            return Ok(redirect_to(state, headers, request_path));
        }
        let (offset, limit) = if pager.page == 1 {
            (0, pager.limit - pinned)
        } else {
            (pager.offset - pinned, pager.limit)
        };
        let first_page = pager.page == 1;
        (
            pager,
            slice(&folders, offset, limit),
            show_default_in_grid && first_page,
            show_shared_in_grid && first_page,
            show_shared_inline,
        )
    };

    let mut pager = pager;
    let mut cards_json: Vec<Value> = Vec::new();
    let mut first_template: Option<(i64, bool)> = None;
    let mut related: Option<(Vec<Value>, Value)> = None;
    if pager.count <= SHOW_TEMPLATES_FOLDERS_THRESHOLD {
        // `load_templates`.
        let (name_like, ids) = search_filter(state, auth, q.as_deref(), show_shared_inline).await?;
        let default_ids = [default_folder];
        let filter = if show_shared_inline {
            ListFilter {
                shared_with: shared_with.as_deref(),
                name_like: name_like.as_deref(),
                ids: ids.as_deref(),
                order: &order,
                user_account_id: auth.account.id,
                ..ListFilter::default()
            }
        } else {
            ListFilter {
                account_id: Some(auth.account.id),
                folder_ids: q.is_none().then_some(&default_ids[..]),
                name_like: name_like.as_deref(),
                ids: ids.as_deref(),
                order: &order,
                user_account_id: auth.account.id,
                ..ListFilter::default()
            }
        };
        let limit = if pager.count < 4 {
            TEMPLATES_PER_PAGE
        } else if pager.count < 7 {
            9
        } else {
            6
        };
        let count = templates::count_cards(&state.db, &filter).await?;
        pager = Pager::new(params, limit, count)?;
        let rows = if pager.in_range {
            templates::list_cards(&state.db, &filter, pager.limit, pager.offset).await?
        } else {
            Vec::new()
        };
        cards_json = cards(state, auth, &rows).await?;
        first_template = cards_json.first().map(|c| {
            (
                c["id"].as_i64().unwrap_or_default(),
                c["can_update"] == true,
            )
        });
        if let Some(q) = q.as_deref().filter(|_| rows.is_empty()) {
            match related_submissions(state, auth, params, q, path).await? {
                Ok(found) => related = found,
                Err(response) => return Ok(response),
            }
        }
    }

    let has_archived = dashboard::archived_templates_exist(&state.db, auth.account.id).await?;
    let folders_len = count_of(shown_folders.len());
    let templates_len = count_of(cards_json.len());
    let show_dropzone = q.is_none()
        && pager.last == 1
        && ((folders_len < 10 && templates_len == 0)
            || (folders_len < 7 && templates_len < 4)
            || (folders_len < 4 && templates_len < 7));
    let tour = app_tour(state, auth, params, show_dropzone, first_template).await?;

    let locale = locale::app_locale(state, Some(auth), None);
    let order_select_html = if q.is_none() && pager.last > 1 {
        state.views.render(
            "shared/_templates_order_select.html",
            json!({
                "locale": locale,
                "order_select": {
                    "action": path,
                    "selected": order,
                    "with_recently_used": pager.count < 1000,
                },
            }),
        )?
    } else {
        String::new()
    };
    let view_archived_html = state.views.render(
        "templates_dashboard/_view_archived.html",
        json!({ "locale": locale, "has_archived": has_archived }),
    )?;
    let mut folders_json: Vec<Value> = Vec::new();
    if show_default_folder {
        folders_json.push(json!({
            "id": default_folder,
            "name": templates::DEFAULT_FOLDER_NAME,
            "full_name": templates::DEFAULT_FOLDER_NAME,
            "default": true,
            "is_long": false,
        }));
    }
    let (related_cards, related_pagy) = match related {
        Some((cards, pagy)) => (cards, pagy),
        None => (Vec::new(), Value::Null),
    };
    Page::new(state, session, locale)
        .auth(Some(auth))
        .with(json!({
            "robots_noindex": request_path != "/",
            "q": q,
            "has_archived": has_archived,
            "show_dropzone": show_dropzone,
            "show_shared_folder": show_shared_folder,
            "pinned_folders": folders_json,
            "folders": shown_folders.iter().map(folder_json).collect::<Vec<_>>(),
            "templates": cards_json,
            "pagy": pager.json(path, params),
            "search": search_json(path, params),
            "order_select_html": order_select_html,
            "view_archived_html": view_archived_html,
            "related_submissions": related_cards,
            "related_pagy": related_pagy,
            "tour": tour,
            "dashboard_form_id": uuid::Uuid::new_v4().to_string(),
            "dropzone_form_id": uuid::Uuid::new_v4().to_string(),
            "upload_form_id": uuid::Uuid::new_v4().to_string(),
        }))
        .render("templates_dashboard/index.html")
}

/// `load_related_submissions`: up to five submissions matching the search, with the
/// pagination's `next_page_path` to the submission list.
async fn related_submissions(
    state: &AppState,
    auth: &Auth,
    params: &Params,
    q: &str,
    path: &str,
) -> Result<Result<Option<(Vec<Value>, Value)>, Response>, AppError> {
    let empty = Params(json!({}));
    let mut store = FilterStore::default();
    let filter = match super::filters::list_filter(state, auth, &empty, Some(q), &mut store).await?
    {
        Ok(filter) => filter,
        Err(response) => return Ok(Err(response)),
    };
    // `Submissions.search` without `search_template`, newest first.
    let filter = loco_db::dashboard::SubmissionListFilter {
        template_ids: None,
        search_template: false,
        order_completed: false,
        ..filter
    };
    let count = dashboard::count_submissions(&state.db, &filter).await?;
    let pager = Pager::new(params, 5, count)?;
    let (rows, submitters) = if pager.in_range {
        submissions::load_page(state, &filter, pager.limit, pager.offset).await?
    } else {
        (Vec::new(), Vec::new())
    };
    if rows.is_empty() {
        return Ok(Ok(None));
    }
    if let Some(message) = submissions::unsupported_cards(&rows, &submitters) {
        return Ok(Err(api::unprocessable(message)));
    }
    let mut pagy = pager.json(path, params);
    let mut next = Map::new();
    next.insert("q".into(), Value::String(q.to_owned()));
    pagy["next_url"] = json!(url_for("/submissions", &next));
    Ok(Ok(Some((
        submissions::cards(state, auth, &rows, &submitters),
        pagy,
    ))))
}

/// The dashboard's app tour: shown to users created in the last two weeks while the
/// dropzone shows, or with `?tour=true`.
async fn app_tour(
    state: &AppState,
    auth: &Auth,
    params: &Params,
    show_dropzone: bool,
    first_template: Option<(i64, bool)>,
) -> Result<Value, AppError> {
    let tour_param = params.get("tour");
    let tour_true = tour_param.and_then(Value::as_str) == Some("true");
    let recent = auth.user.created_at > (Utc::now() - Duration::weeks(2)).naive_utc();
    if !((show_dropzone && recent && !auth.impersonating()) || tour_true) {
        return Ok(Value::Null);
    }
    let config = loco_db::signing::user_config(&state.db, auth.user.id, SHOW_APP_TOUR).await?;
    let new_record = config.is_none();
    let value = config.unwrap_or(Value::Null);
    if !(new_record || !matches!(value, Value::Null | Value::Bool(false)) || tour_true) {
        return Ok(Value::Null);
    }
    let locale = locale::app_locale(state, Some(auth), None);
    let i18n: Map<String, Value> = state
        .views
        .i18n()
        .section(&locale, "app_tour")
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    let next_page_path = match first_template {
        Some((id, true)) => match tour_param {
            Some(Value::Array(_) | Value::Object(_)) | None => format!("/templates/{id}/edit"),
            Some(value) => format!(
                "/templates/{id}/edit?tour={}",
                crate::templates::listings::cgi_escape(&crate::api::create::values::ruby_to_s(
                    value
                ))
            ),
        },
        _ => "/settings/account".to_owned(),
    };
    let show_tour = if tour_true {
        "true".to_owned()
    } else {
        match &value {
            Value::Null => String::new(),
            other => crate::api::create::values::ruby_to_s(other),
        }
    };
    Ok(json!({
        "show_tour": show_tour,
        "next_page_path": next_page_path,
        "i18n": api::rails_json(&Value::Object(i18n)),
        "show_manager": new_record && tour_param.is_none(),
    }))
}
