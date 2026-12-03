//! The template lists outside the dashboard: `TemplateFoldersController#show` (`/folders/:id`),
//! `TemplatesArchivedController` (`/templates/archived`), `TemplatesSharedController`
//! (`/templates/shared`), with the `templates/_template` cards, `shared/_pagination` and
//! `shared/_search_input`.
//!
//! Not supported yet (422): a search that finds no templates (Rails then lists the matching
//! submissions with `templates/_submission`), Turbo infinite scroll (the Hotwire Native
//! apps), these pages in the Hotwire Native apps, and `TemplatesArchivedSubmissionsController`
//! (`/templates/:id/archived`, a variant of the template page, `TemplatesController#show`).

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::templates::{self, Folder, ListFilter, ListedTemplate};
use loco_domain::ability::{Action, TemplateSharing};
use serde_json::{Map, Value, json};

use super::{folders::hotwire_native, uploads::authorized_template};
use crate::{
    api::{self, Params, templates::blank},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
};

/// `TemplateFoldersController::TEMPLATES_PER_PAGE` and the other lists' limit.
pub(crate) const TEMPLATES_PER_PAGE: i64 = 12;
/// `TemplateFoldersController::FOLDERS_PER_PAGE`.
pub(crate) const FOLDERS_PER_PAGE: i64 = 18;
/// `Pagy::OPTIONS[:max_limit]`: clients may ask for up to this many items (`?limit=`).
const MAX_LIMIT: i64 = 200;
/// `Submissions::Filter::ALLOWED_PARAMS`, kept in the search form.
pub(crate) const FILTER_PARAMS: &[&str] = &[
    "author",
    "status",
    "template_id",
    "folder",
    "completed_at_from",
    "completed_at_to",
    "created_at_from",
    "created_at_to",
];

const RELATED_SUBMISSIONS_UNSUPPORTED: &str =
    "Listing the submissions that match a search without matching templates is not supported yet";

/// `email.sub(/\+\w+@/, '@')`.
pub(crate) static TAGGED_EMAIL: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"\+\w+@").expect("valid regex"));

/// `String#to_i` of a parameter (`nil.to_s.to_i` is 0).
pub(crate) fn param_to_i(value: Option<&Value>) -> i64 {
    match value {
        None | Some(Value::Null) => 0,
        Some(Value::String(s)) => api::params::to_i(s),
        Some(other) => api::params::to_i(&crate::api::create::values::ruby_to_s(other)),
    }
}

/// `Pagy::Offset` for a page of `limit` items out of `count`.
pub(crate) struct Pager {
    pub(crate) page: i64,
    pub(crate) limit: i64,
    pub(crate) count: i64,
    pub(crate) last: i64,
    pub(crate) offset: i64,
    pub(crate) in_range: bool,
}

impl Pager {
    /// `pagy(collection, limit:)`: the `page` and `limit` parameters (`max_limit` 200).
    pub(crate) fn new(params: &Params, default_limit: i64, count: i64) -> Result<Self, AppError> {
        let page = param_to_i(params.get("page")).max(1);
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
        let last = ((count + limit - 1) / limit).max(1);
        Ok(Self {
            page,
            limit,
            count,
            last,
            offset: limit * (page - 1),
            in_range: page <= last,
        })
    }

    /// `pagy(collection, count:, page:, limit:)` with an explicit page; `?limit=` still
    /// overrides the limit.
    pub(crate) fn at(
        params: &Params,
        page: i64,
        default_limit: i64,
        count: i64,
    ) -> Result<Self, AppError> {
        let mut pager = Self::new(params, default_limit, count)?;
        pager.page = page.max(1);
        pager.offset = pager.limit * (pager.page - 1);
        pager.in_range = pager.page <= pager.last;
        Ok(pager)
    }

    /// The pagination locals, with links built like `url_for(params:
    /// request.query_parameters.merge('page' => n))`.
    pub(crate) fn json(&self, path: &str, params: &Params) -> Value {
        let (from, to, previous, next) = if self.in_range {
            (
                (self.offset + 1).min(self.count),
                (self.offset + self.limit).min(self.count),
                (self.page != 1).then(|| self.page - 1),
                (self.page != self.last).then(|| self.page + 1),
            )
        } else {
            (0, 0, Some(self.last), None)
        };
        let url = |page: i64| {
            let mut query = params.0.as_object().cloned().unwrap_or_default();
            query.insert("page".into(), Value::String(page.to_string()));
            url_for(path, &query)
        };
        json!({
            "page": self.page,
            "pages": self.last,
            "count": self.count,
            "from": from,
            "to": to,
            "previous_url": previous.map(url),
            "next_url": next.map(url),
        })
    }
}

/// `CGI.escape`.
pub(crate) fn cgi_escape(text: &str) -> String {
    crate::signing::start_form::cgi_escape(text)
}

/// `Object#to_query(prefix)`: hashes by sorted key, arrays as `prefix[]`.
pub(crate) fn to_query(value: &Value, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                let name = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}[{key}]")
                };
                to_query(&map[key], &name, out);
            }
        }
        Value::Array(items) if items.is_empty() => {
            out.push(format!("{}=", cgi_escape(&format!("{prefix}[]"))));
        }
        Value::Array(items) => {
            for item in items {
                to_query(item, &format!("{prefix}[]"), out);
            }
        }
        other => out.push(format!(
            "{}={}",
            cgi_escape(prefix),
            cgi_escape(&crate::api::create::values::ruby_to_s(other))
        )),
    }
}

/// `url_for(params:)` on the current page.
pub(crate) fn url_for(path: &str, query: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    to_query(&Value::Object(query.clone()), "", &mut parts);
    if parts.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", parts.join("&"))
    }
}

/// `params[:q]` as `shared/_search_input` shows it.
pub(crate) fn query_param(params: &Params) -> Option<String> {
    params
        .get("q")
        .filter(|v| !blank(v))
        .map(crate::api::create::values::ruby_to_s)
}

/// The `shared/_search_input` locals.
pub(crate) fn search_json(path: &str, params: &Params) -> Value {
    let present = |key: &str| params.get(key).filter(|v| !blank(v));
    let mut hidden: Vec<Value> = FILTER_PARAMS
        .iter()
        .filter_map(|key| {
            present(key).map(|v| json!([key, crate::api::create::values::ruby_to_s(v)]))
        })
        .collect();
    if let Some(archived) = present("archived") {
        hidden.push(json!([
            "archived",
            crate::api::create::values::ruby_to_s(archived)
        ]));
    }
    let mut without_q = params.0.as_object().cloned().unwrap_or_default();
    without_q.shift_remove("q");
    json!({
        "action": path,
        "q": query_param(params),
        "value": params.get("q").map(crate::api::create::values::ruby_to_s).unwrap_or_default(),
        "hidden": hidden,
        "clear_url": url_for(path, &without_q),
    })
}

/// `cookies.permanent[:dashboard_templates_order].presence || 'created_at'`.
pub(crate) fn selected_order(headers: &HeaderMap) -> String {
    crate::cookies::raw(headers, "dashboard_templates_order")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "created_at".to_owned())
}

/// The search filter of `Templates.search` (or `search_shared` with `shared`): the
/// matching ids with full-text search, else a name pattern.
pub(crate) async fn search_filter(
    state: &AppState,
    auth: &Auth,
    q: Option<&str>,
    shared: bool,
) -> Result<(Option<String>, Option<Vec<i64>>), AppError> {
    let Some(q) = q.filter(|q| !q.trim().is_empty()) else {
        return Ok((None, None));
    };
    if loco_db::search::enabled(&state.db).await? {
        let accounts: Vec<i64> = if shared {
            loco_db::users::linked_parent_account_id(&state.db, auth.account.id)
                .await?
                .into_iter()
                .collect()
        } else {
            vec![auth.account.id]
        };
        let ids = loco_db::search::matching_ids(&state.db, "Template", &accounts, q, false).await?;
        return Ok((None, Some(ids)));
    }
    Ok((Some(api::like_pattern(q)), None))
}

/// `name.split(/(_)/)`: the parts and the underscores between them, without trailing
/// empty parts.
pub(crate) fn name_parts(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = name;
    while let Some(i) = rest.find('_') {
        parts.push(rest[..i].to_owned());
        parts.push("_".to_owned());
        rest = &rest[i + 1..];
    }
    parts.push(rest.to_owned());
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// The `templates/_template` locals of each card.
pub(crate) async fn cards(
    state: &AppState,
    auth: &Auth,
    templates: &[ListedTemplate],
) -> Result<Vec<Value>, AppError> {
    let foreign: Vec<i64> = templates
        .iter()
        .filter(|t| t.account_id != auth.account.id)
        .map(|t| t.id)
        .collect();
    let sharings = if foreign.is_empty() {
        Vec::new()
    } else {
        templates::sharings_of(&state.db, &foreign).await?
    };
    let ability = auth.ability();
    let mut list = Vec::new();
    for template in templates {
        let own: Vec<TemplateSharing> = sharings
            .iter()
            .filter(|(id, _, _)| *id == template.id)
            .map(|(_, account_id, ability)| TemplateSharing {
                account_id: *account_id,
                ability: ability.clone(),
            })
            .collect();
        let can = |action| ability.can_template(action, Some(template.account_id), &own);
        let full_name = [&template.author_first_name, &template.author_last_name]
            .into_iter()
            .filter_map(|n| n.as_deref().filter(|n| !n.trim().is_empty()))
            .collect::<Vec<_>>()
            .join(" ");
        let author_name = if full_name.trim().is_empty() {
            TAGGED_EMAIL
                .replace(&template.author_email, "@")
                .into_owned()
        } else {
            full_name
        };
        let created_at = crate::l10n::time(
            state,
            &auth.account.locale,
            template.created_at,
            &auth.account.timezone,
            "short",
        );
        list.push(json!({
            "id": template.id,
            "name": template.name,
            "name_parts": name_parts(&template.name),
            "has_accesses": template.has_accesses,
            "author_name": author_name,
            "shared": template.account_id != auth.account.id,
            "own_account": template.account_id == auth.account.id,
            "created_at": created_at,
            "folder_full_name": template.folder_full_name,
            "archived": template.archived_at.is_some(),
            "can_update": can(Action::Update),
            "can_create": can(Action::Create),
            "can_destroy": can(Action::Destroy),
            "form_uuid": uuid::Uuid::new_v4().to_string(),
        }));
    }
    Ok(list)
}

/// Whether Rails would list related submissions: a search without matching templates,
/// and the account's submissions of the page's templates (`candidates`) that match it.
async fn related_submissions(
    state: &AppState,
    auth: &Auth,
    q: &str,
    candidates: &ListFilter<'_>,
    active_only: bool,
) -> Result<bool, AppError> {
    let template_ids = templates::card_ids(&state.db, candidates).await?;
    if template_ids.is_empty() {
        return Ok(false);
    }
    let (ids, like) = if loco_db::search::enabled(&state.db).await? {
        (
            Some(loco_db::search::matching_submission_ids(&state.db, auth.account.id, q).await?),
            None,
        )
    } else {
        (None, Some(api::like_pattern(q)))
    };
    Ok(templates::related_submissions_exist(
        &state.db,
        auth.account.id,
        &template_ids,
        active_only,
        ids.as_deref(),
        like.as_deref(),
    )
    .await?)
}

/// The 422 for the branches this port does not render.
pub(crate) fn unsupported_request(headers: &HeaderMap) -> Option<Response> {
    if headers.contains_key("x-turbo-infinite-scroll") {
        return Some(api::unprocessable(
            "Turbo infinite scroll of template lists is not supported yet",
        ));
    }
    if hotwire_native(headers) {
        return Some(api::unprocessable(
            "Listing templates in the Hotwire Native apps is not supported yet",
        ));
    }
    None
}

pub(crate) fn folder_json(folder: &Folder) -> Value {
    json!({
        "id": folder.id,
        "name": folder.name,
        "full_name": folder.full_name,
        "default": folder.name == templates::DEFAULT_FOLDER_NAME,
        "is_long": folder.name.chars().count() > 32,
    })
}

/// `GET /folders/:id`: the folder's subfolders and templates.
pub async fn folder(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let Some(folder) = templates::find_folder(&state.db, api::params::to_i(&id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_account_record(folder.account_id) {
        session.flash_alert("You are not authorized to access this page.");
        return Ok(redirect_to(&state, &headers, "/"));
    }
    if let Some(response) = unsupported_request(&headers) {
        return Ok(response);
    }
    let q = query_param(&params);
    let order = selected_order(&headers);
    let path = format!("/folders/{}", folder.id);

    // `filter_folders` and `TemplateFolders.sort`.
    let folder_like = q
        .as_deref()
        .filter(|q| !q.trim().is_empty())
        .map(api::like_pattern);
    let subfolders = templates::listed_subfolders(
        &state.db,
        folder.id,
        auth.account.id,
        folder_like.as_deref(),
        &order,
    )
    .await?;

    // `where(folder: [@template_folder, *(params[:q].present? ? subfolders : [])])`.
    let mut folder_ids = vec![folder.id];
    if q.is_some() {
        folder_ids.extend(templates::subfolder_ids(&state.db, &[folder.id]).await?);
    }
    let base = ListFilter {
        account_id: Some(auth.account.id),
        folder_ids: Some(&folder_ids),
        order: &order,
        user_account_id: auth.account.id,
        ..ListFilter::default()
    };
    let has_templates = templates::count_cards(&state.db, &base).await? > 0;

    let (pager, cards_json, folders_json) = if has_templates {
        let (name_like, ids) = search_filter(&state, &auth, q.as_deref(), false).await?;
        let filter = ListFilter {
            name_like: name_like.as_deref(),
            ids: ids.as_deref(),
            ..base.clone()
        };
        let count = templates::count_cards(&state.db, &filter).await?;
        let limit = if subfolders.len() < 4 {
            TEMPLATES_PER_PAGE
        } else if subfolders.len() < 7 {
            9
        } else {
            6
        };
        let pager = Pager::new(&params, limit, count)?;
        if let Some(q) = q.as_deref().filter(|_| count == 0) {
            // `current_account.templates.active.where(folder: [folder, *subfolders])`.
            let mut all_folders = vec![folder.id];
            all_folders.extend(templates::subfolder_ids(&state.db, &[folder.id]).await?);
            let candidates = ListFilter {
                account_id: Some(auth.account.id),
                folder_ids: Some(&all_folders),
                order: "created_at",
                user_account_id: auth.account.id,
                ..ListFilter::default()
            };
            if related_submissions(&state, &auth, q, &candidates, true).await? {
                return Ok(api::unprocessable(RELATED_SUBMISSIONS_UNSUPPORTED));
            }
        }
        let rows = if pager.in_range {
            templates::list_cards(&state.db, &filter, pager.limit, pager.offset).await?
        } else {
            Vec::new()
        };
        let cards = cards(&state, &auth, &rows).await?;
        let folders: Vec<Value> = subfolders.iter().map(folder_json).collect();
        (pager, cards, folders)
    } else {
        let count = i64::try_from(subfolders.len()).unwrap_or(i64::MAX);
        let pager = Pager::new(&params, FOLDERS_PER_PAGE, count)?;
        let folders: Vec<Value> = if pager.in_range {
            subfolders
                .iter()
                .skip(usize::try_from(pager.offset).unwrap_or(usize::MAX))
                .take(usize::try_from(pager.limit).unwrap_or(usize::MAX))
                .map(folder_json)
                .collect()
        } else {
            Vec::new()
        };
        (pager, Vec::new(), folders)
    };

    let locale = locale::app_locale(&state, Some(&auth), None);
    let parent = match folder.parent_folder_id {
        Some(parent_id) => templates::find_folder(&state.db, parent_id).await?,
        None => None,
    };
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
    let mut new_template_query = Map::new();
    new_template_query.insert(
        "folder_name".into(),
        Value::String(folder.full_name.clone()),
    );
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "folder": {
                "id": folder.id,
                "name": folder.name,
                "full_name": folder.full_name,
                "parent_folder_id": folder.parent_folder_id,
            },
            "back_path": parent.as_ref().map_or_else(|| "/".to_owned(), |p| format!("/folders/{}", p.id)),
            "back_name": parent.as_ref().map(|p| p.name.clone()),
            "dropzone_form_id": uuid::Uuid::new_v4().to_string(),
            "upload_form_id": uuid::Uuid::new_v4().to_string(),
            "new_template_path": url_for("/templates/new", &new_template_query),
            "search": search_json(&path, &params),
            "folders": folders_json,
            "templates": cards_json,
            "pagy": pager.json(&path, &params),
            "order_select_html": order_select_html,
        }))
        .render("template_folders/show.html")
}

/// `GET /templates/archived`: the account's archived templates.
pub async fn archived(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = unsupported_request(&headers) {
        return Ok(response);
    }
    let q = query_param(&params);
    let (name_like, ids) = search_filter(&state, &auth, q.as_deref(), false).await?;
    let filter = ListFilter {
        account_id: Some(auth.account.id),
        archived: true,
        name_like: name_like.as_deref(),
        ids: ids.as_deref(),
        order: "created_at",
        user_account_id: auth.account.id,
        ..ListFilter::default()
    };
    let count = templates::count_cards(&state.db, &filter).await?;
    let pager = Pager::new(&params, TEMPLATES_PER_PAGE, count)?;
    if let Some(q) = q.as_deref().filter(|_| count == 0) {
        let candidates = ListFilter {
            account_id: Some(auth.account.id),
            archived: true,
            order: "created_at",
            user_account_id: auth.account.id,
            ..ListFilter::default()
        };
        if related_submissions(&state, &auth, q, &candidates, false).await? {
            return Ok(api::unprocessable(RELATED_SUBMISSIONS_UNSUPPORTED));
        }
    }
    let rows = if pager.in_range {
        templates::list_cards(&state.db, &filter, pager.limit, pager.offset).await?
    } else {
        Vec::new()
    };
    let path = "/templates/archived";
    let locale = locale::app_locale(&state, Some(&auth), None);
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "search": search_json(path, &params),
            "templates": cards(&state, &auth, &rows).await?,
            "pagy": pager.json(path, &params),
        }))
        .render("templates_archived/index.html")
}

/// `Templates.shared(current_user)`'s account ids, `None` for `Template.none`.
pub(crate) fn shared_account_ids(auth: &Auth) -> Option<Vec<i64>> {
    if !auth.account.linked {
        return None;
    }
    let mut ids = vec![auth.account.id];
    if !auth.account.testing {
        ids.push(loco_domain::ability::SHARING_ALL_ID);
    }
    Some(ids)
}

/// `GET /templates/shared`: the templates shared with this account (a linked one).
pub async fn shared(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = unsupported_request(&headers) {
        return Ok(response);
    }
    let is_archived = params.str("archived").as_deref() == Some("true");
    let q = query_param(&params);
    let shared_with = shared_account_ids(&auth);
    let (name_like, ids) = if shared_with.is_some() {
        search_filter(&state, &auth, q.as_deref(), true).await?
    } else {
        (None, None)
    };
    let filter = shared_with.as_deref().map(|shared_with| ListFilter {
        shared_with: Some(shared_with),
        archived: is_archived,
        name_like: name_like.as_deref(),
        ids: ids.as_deref(),
        order: "created_at",
        user_account_id: auth.account.id,
        ..ListFilter::default()
    });
    let (count, has_archived) = match (&filter, shared_with.as_deref()) {
        (Some(filter), Some(shared_with)) => (
            templates::count_cards(&state.db, filter).await?,
            !is_archived && templates::shared_archived_exists(&state.db, shared_with).await?,
        ),
        _ => (0, false),
    };
    let pager = Pager::new(&params, TEMPLATES_PER_PAGE, count)?;
    if let (Some(q), Some(shared_with)) =
        (q.as_deref().filter(|_| count == 0), shared_with.as_deref())
    {
        let candidates = ListFilter {
            shared_with: Some(shared_with),
            archived: is_archived,
            order: "created_at",
            user_account_id: auth.account.id,
            ..ListFilter::default()
        };
        if related_submissions(&state, &auth, q, &candidates, !is_archived).await? {
            return Ok(api::unprocessable(RELATED_SUBMISSIONS_UNSUPPORTED));
        }
    }
    let listed = match &filter {
        Some(filter) if pager.in_range => {
            templates::list_cards(&state.db, filter, pager.limit, pager.offset).await?
        }
        _ => Vec::new(),
    };
    let path = "/templates/shared";
    let locale = locale::app_locale(&state, Some(&auth), None);
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "is_archived": is_archived,
            "has_archived": has_archived,
            "search": search_json(path, &params),
            "templates": cards(&state, &auth, &listed).await?,
            "pagy": pager.json(path, &params),
        }))
        .render("templates_shared/index.html")
}

/// `GET /templates/:template_id/archived` (`TemplatesArchivedSubmissionsController`): the
/// template page's archived submissions. The template page itself
/// (`TemplatesController#show`) is not ported, so this answers 422 once the template is
/// found and authorized.
pub async fn archived_submissions(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Response, AppError> {
    if let Err(response) =
        authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await?
    {
        return Ok(response);
    }
    Ok(api::unprocessable(
        "The archived submissions page of a template is not supported yet",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names_like_ruby() {
        assert_eq!(name_parts("a_b"), ["a", "_", "b"]);
        assert_eq!(name_parts("_a"), ["", "_", "a"]);
        assert_eq!(name_parts("a_"), ["a", "_"]);
        assert_eq!(name_parts("plain"), ["plain"]);
    }

    #[test]
    fn builds_queries_like_to_query() {
        let query =
            json!({ "q": "a b", "page": "2", "f": ["x", "y"], "h": { "z": "1", "a": "&" } });
        assert_eq!(
            url_for("/p", query.as_object().unwrap()),
            "/p?f%5B%5D=x&f%5B%5D=y&h%5Ba%5D=%26&h%5Bz%5D=1&page=2&q=a+b"
        );
        assert_eq!(url_for("/p", &Map::new()), "/p");
    }
}
