//! `SearchController#index` (`/search`): folders, templates and submissions matching a
//! query, with the submission filters, the archive and a template filter.
//!
//! Not supported yet (422): Turbo infinite scroll (the next pages of each section) and the
//! Hotwire Native apps.

use axum::{extract::State, http::HeaderMap, response::Response};
use loco_db::dashboard::{self, SearchFolder, SearchTemplate};
use serde_json::{Map, Value, json};

use super::{
    filters::{self, AppliedOptions, FilterStore},
    submissions::{self, display_name, expired},
};
use crate::{
    api::{self, Params},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::listings::{FILTER_PARAMS, param_to_i, search_filter, search_json, url_for},
};

/// `SearchController::FOLDERS_LIMIT`.
const FOLDERS_LIMIT: i64 = 4;
/// `SearchController::LIMIT`.
const LIMIT: i64 = 12;
/// `Pagy::OPTIONS[:max_limit]`.
const MAX_LIMIT: i64 = 200;

/// `pagy(:countless, collection, limit:)`: the page, the limit, and whether a next page
/// exists (known from fetching one more record).
#[derive(Clone, Copy)]
struct Countless {
    page: i64,
    limit: i64,
    next: bool,
}

impl Countless {
    fn new(params: &Params, default_limit: i64) -> Result<Self, AppError> {
        let page = match params.get("page") {
            None | Some(Value::Null) => 1,
            value => param_to_i(value),
        };
        if page < 1 {
            return Err(AppError::Internal(anyhow::anyhow!(
                "Pagy::OptionError: expected :page >= 1; got {page}"
            )));
        }
        let requested = param_to_i(params.get("limit"));
        let limit = if requested == 0 {
            default_limit
        } else {
            requested.min(MAX_LIMIT)
        };
        if limit < 1 {
            return Err(AppError::Internal(anyhow::anyhow!(
                "Pagy::OptionError: expected :limit >= 1; got {limit}"
            )));
        }
        Ok(Self {
            page,
            limit,
            next: false,
        })
    }

    fn offset(&self) -> i64 {
        self.limit * (self.page - 1)
    }

    /// Keeps `limit` of the `limit + 1` fetched records.
    fn take<T>(&mut self, mut records: Vec<T>) -> Vec<T> {
        let limit = usize::try_from(self.limit).unwrap_or(usize::MAX);
        self.next = records.len() > limit;
        records.truncate(limit);
        records
    }

    /// `shared/_infinite_scroll`'s locals: `None` when it renders nothing.
    fn scroll(&self, path: &str, query: &Map<String, Value>, extra: Option<(&str, &str)>) -> Value {
        if !self.next && self.page <= 1 {
            return Value::Null;
        }
        let src = self.next.then(|| {
            let mut query = query.clone();
            if let Some((key, value)) = extra {
                query.insert(key.into(), Value::String(value.into()));
            }
            query.insert("page".into(), Value::String((self.page + 1).to_string()));
            url_for(path, &query)
        });
        json!({
            "limit": (self.page > 1).then_some(self.page * self.limit),
            "src": src,
        })
    }
}

fn folder_row(folder: &SearchFolder) -> Value {
    json!({
        "href": format!("/folders/{}", folder.id),
        "icon": "folder",
        "title": folder.name,
        "subtitle": folder.parent_name.as_deref().filter(|s| !s.trim().is_empty()),
    })
}

fn template_row(
    state: &AppState,
    auth: &Auth,
    template: &SearchTemplate,
    folder_filter: bool,
) -> Value {
    let author = display_name(
        template.author_first_name.as_deref(),
        template.author_last_name.as_deref(),
        &template.author_email,
    );
    let subtitle =
        if template.folder_name == loco_db::templates::DEFAULT_FOLDER_NAME || folder_filter {
            author
        } else {
            match &template.folder_parent_name {
                Some(parent) => format!("{parent} / {}", template.folder_name),
                None => template.folder_name.clone(),
            }
        };
    json!({
        "href": format!("/templates/{}", template.id),
        "icon": "layout_grid",
        "title": template.name,
        "subtitle": Some(subtitle).filter(|s| !s.trim().is_empty()),
        "date": local_date(state, auth, template.created_at),
    })
}

fn local_date(state: &AppState, auth: &Auth, at: chrono::NaiveDateTime) -> String {
    crate::l10n::local_date(
        state,
        &auth.account.locale,
        at,
        &auth.account.timezone,
        "short",
    )
}

/// The `search/_submission` rows.
fn submission_rows(
    state: &AppState,
    auth: &Auth,
    rows: &[dashboard::ListedSubmission],
    submitters: &[dashboard::ListedSubmitter],
    params: &Params,
) -> Vec<Value> {
    let locale = &auth.account.locale;
    let completed_status = params.str("status").as_deref() == Some("completed");
    let template_filter = params
        .get("template_id")
        .is_some_and(|v| !api::templates::blank(v));
    rows.iter()
        .map(|row| {
            let status = if row.completed_at.is_some() {
                "completed"
            } else if expired(row) {
                "expired"
            } else {
                "pending"
            };
            let name = row
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| row.template_name.clone());
            let people: Vec<String> = submitters
                .iter()
                .filter(|s| s.submission_id == row.id)
                .filter_map(|s| {
                    [&s.name, &s.email, &s.phone]
                        .into_iter()
                        .find_map(|v| v.clone().filter(|v| !v.trim().is_empty()))
                })
                .collect();
            let date = if completed_status {
                row.completed_at.unwrap_or(row.created_at)
            } else {
                row.created_at
            };
            let badge_class = match status {
                "completed" => "badge-success",
                "expired" => "badge-error",
                _ => "badge-info",
            };
            json!({
                "href": format!("/submissions/{}", row.id),
                "icon": "file_text",
                "title": people.join(", "),
                "native_title": name,
                "subtitle": if template_filter { None } else { name.filter(|n| !n.trim().is_empty()) },
                "date": local_date(state, auth, date),
                "badge": state.views.t(locale, status, &[]),
                "badge_class": badge_class,
            })
        })
        .collect()
}

/// `filter_folder_ids`: the folders of a full name and their subfolders.
async fn folder_ids(state: &AppState, auth: &Auth, name: &str) -> Result<Vec<i64>, AppError> {
    let ids =
        loco_db::templates::filter_folders_by_full_name(&state.db, auth.account.id, name).await?;
    let mut all = Vec::new();
    for id in ids {
        all.push(id);
        all.extend(loco_db::templates::subfolder_ids(&state.db, &[id]).await?);
    }
    Ok(all)
}

/// `GET /search`.
#[allow(clippy::too_many_lines)]
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) =
        submissions::unsupported_request(&headers).or_else(|| filters::unsupported_params(&params))
    {
        return Ok(response);
    }

    // `@filter_template` (`load_and_authorize_resource ... id_param: :template_id`).
    let mut template_name = None;
    if let Some(id) = params.get("template_id").filter(|v| !v.is_null()) {
        let id = crate::api::create::values::ruby_to_s(id);
        let found = match filters::ruby_integer(&id) {
            Some(id) => loco_db::templates::find(&state.db, id).await?,
            None => None,
        };
        let Some(template) = found else {
            return Err(AppError::Status(axum::http::StatusCode::NOT_FOUND));
        };
        let sharings = loco_db::templates::sharings(&state.db, template.id).await?;
        if !auth.ability().can_template(
            loco_domain::ability::Action::Read,
            Some(template.account_id),
            &sharings,
        ) {
            session.flash_alert("You are not authorized to access this page.");
            return Ok(redirect_to(&state, &headers, "/"));
        }
        template_name = Some(template.name);
    }

    let query = params
        .str("q")
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let scope = params.str("scope");
    let archived = params.str("archived").as_deref() == Some("true");
    let template_filter = params
        .get("template_id")
        .is_some_and(|v| !api::templates::blank(v));
    let query_map = filters::query_map(&params);
    let path = "/search";

    let folder_param = params.str("folder").filter(|v| !v.trim().is_empty());
    let author_param = params.str("author").filter(|v| !v.trim().is_empty());
    let parent_ids = match &folder_param {
        Some(name) => Some(folder_ids(&state, &auth, name).await?),
        None => None,
    };
    let author_id = match &author_param {
        Some(email) => Some(
            loco_db::users::find_id_in_account_by_email(&state.db, auth.account.id, email)
                .await?
                .unwrap_or(-1),
        ),
        None => None,
    };
    let default_folder = loco_db::templates::default_folder(&state.db, auth.account.id).await?;
    let folder_like = api::like_pattern(&query);

    let mut folders: Vec<Value> = Vec::new();
    let mut templates: Vec<Value> = Vec::new();
    let mut submissions_rows: Vec<Value> = Vec::new();
    let mut folders_scroll = Value::Null;
    let mut templates_scroll = Value::Null;
    let mut submissions_scroll = Value::Null;

    // `filter_folders` with a limit and offset.
    let load_folders = |limit: i64, offset: i64| {
        let state = state.clone();
        let parent_ids = parent_ids.clone();
        let folder_like = folder_like.clone();
        async move {
            if archived {
                return Ok::<_, AppError>(Vec::new());
            }
            Ok(dashboard::search_folders(
                &state.db,
                auth.account.id,
                default_folder,
                parent_ids.as_deref(),
                author_id,
                Some(&folder_like),
                limit,
                offset,
            )
            .await?)
        }
    };

    if !query.is_empty() {
        if scope.as_deref() == Some("folders") {
            let mut pagy = Countless::new(&params, LIMIT)?;
            let rows = pagy.take(load_folders(pagy.limit + 1, pagy.offset()).await?);
            folders = rows.iter().map(folder_row).collect();
            folders_scroll = pagy.scroll(path, &query_map, Some(("scope", "folders")));
        } else {
            let (name_like, ids) = search_filter(&state, &auth, Some(&query), false).await?;
            let load_templates = |limit: i64, offset: i64| {
                let state = state.clone();
                let parent_ids = parent_ids.clone();
                let name_like = name_like.clone();
                let ids = ids.clone();
                async move {
                    Ok::<_, AppError>(
                        dashboard::search_templates(
                            &state.db,
                            auth.account.id,
                            archived,
                            parent_ids.as_deref(),
                            author_id,
                            ids.as_deref(),
                            name_like.as_deref(),
                            limit,
                            offset,
                        )
                        .await?,
                    )
                }
            };
            if let Some(response) = filters::dates_supported(&params) {
                return Ok(response);
            }
            let mut store = FilterStore::default();
            let filter =
                match filters::list_filter(&state, &auth, &params, Some(&query), &mut store).await?
                {
                    Ok(filter) => loco_db::dashboard::SubmissionListFilter { archived, ..filter },
                    Err(response) => return Ok(response),
                };
            let folder_filter = folder_param.is_some();
            let mut pagy = Countless::new(&params, LIMIT)?;
            let (folder_rows, template_rows, rows, submitters) = if scope.as_deref()
                == Some("submissions")
            {
                // `load_submissions_page`.
                let (rows, submitters) =
                    submissions::load_page(&state, &filter, pagy.limit + 1, pagy.offset()).await?;
                let rows = pagy.take(rows);
                if pagy.next || template_filter {
                    (Vec::new(), Vec::new(), rows, submitters)
                } else {
                    (
                        load_folders(FOLDERS_LIMIT, 0).await?,
                        load_templates(LIMIT, 0).await?,
                        rows,
                        submitters,
                    )
                }
            } else {
                // `load_templates_page`.
                let template_rows = pagy.take(load_templates(pagy.limit + 1, pagy.offset()).await?);
                let (rows, submitters) = if pagy.next {
                    (Vec::new(), Vec::new())
                } else {
                    submissions::load_page(&state, &filter, LIMIT, 0).await?
                };
                (
                    load_folders(FOLDERS_LIMIT, 0).await?,
                    template_rows,
                    rows,
                    submitters,
                )
            };
            folders = folder_rows.iter().map(folder_row).collect();
            templates = template_rows
                .iter()
                .map(|t| template_row(&state, &auth, t, folder_filter))
                .collect();
            submissions_rows = submission_rows(&state, &auth, &rows, &submitters, &params);
            if scope.as_deref() == Some("submissions") {
                submissions_scroll = pagy.scroll(path, &query_map, None);
            } else {
                templates_scroll = pagy.scroll(path, &query_map, None);
            }
            if templates.is_empty() && submissions_rows.is_empty() && !template_filter {
                let mut pagy = Countless::new(&params, LIMIT)?;
                let rows = pagy.take(load_folders(pagy.limit + 1, pagy.offset()).await?);
                folders = rows.iter().map(folder_row).collect();
                folders_scroll = pagy.scroll(path, &query_map, Some(("scope", "folders")));
            }
        }
    }

    let with_filters = scope.as_deref() == Some("submissions")
        || archived
        || FILTER_PARAMS
            .iter()
            .any(|key| params.get(key).is_some_and(|v| !api::templates::blank(v)));
    let applied = if with_filters {
        if let Some(response) = filters::dates_supported(&params) {
            return Ok(response);
        }
        filters::applied(
            &state,
            &auth,
            &params,
            AppliedOptions {
                path,
                with_status: true,
                with_archived: true,
                template_name,
            },
        )
        .await?
    } else {
        Value::Null
    };
    let mut native_query = query_map.clone();
    native_query.shift_remove("q");
    native_query.shift_remove("page");
    let locale = locale::app_locale(&state, Some(&auth), None);
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "query": query,
            "scope": scope,
            "with_filters": with_filters,
            "filters": applied,
            "search": search_json(path, &params),
            "native_src": url_for(path, &native_query),
            "folders": folders,
            "templates": templates,
            "submissions": submissions_rows,
            "folders_scroll": folders_scroll,
            "templates_scroll": templates_scroll,
            "submissions_scroll": submissions_scroll,
        }))
        .render("search/index.html")
}
