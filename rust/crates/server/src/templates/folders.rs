//! Folders: `TemplateFoldersController` (`/folders/:id`, rename), `TemplatesFoldersController`
//! (`/templates/:template_id/folder`, move a template) and
//! `TemplateFoldersAutocompleteController`.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use loco_db::templates::{self, DEFAULT_FOLDER_NAME, Folder};
use loco_domain::ability::Action;
use serde_json::{Value, json};

use super::{builder::redirect_back, uploads::authorized_template};
use crate::{
    api::{self, Params, serialize, templates::blank},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
};

/// `TemplateFoldersAutocompleteController::LIMIT`.
const AUTOCOMPLETE_LIMIT: i64 = 30;

/// Whether the request comes from a Turbo frame (`turbo_frame_request?`).
pub(crate) fn turbo_frame_request(headers: &HeaderMap) -> bool {
    headers.contains_key("turbo-frame")
}

/// `turbo_native_app?` (`Hotwire Native` in the user agent).
pub(crate) fn hotwire_native(headers: &HeaderMap) -> bool {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.contains("Hotwire Native"))
}

/// Renders a modal page in the application layout, or in turbo-rails' frame layout
/// (`turbo_rails/frame`) for `Turbo-Frame` requests.
pub(crate) fn render_modal(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    headers: &HeaderMap,
    template: &str,
    vars: Value,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    if turbo_frame_request(headers) {
        let mut ctx = json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "layout": "layouts/turbo_rails_frame.html",
        });
        if let (Value::Object(ctx), Value::Object(vars)) = (&mut ctx, vars) {
            ctx.extend(vars);
        }
        let html = state.views.render(template, ctx)?;
        return Ok(Html(html).into_response());
    }
    Page::new(state, session, locale)
        .auth(Some(auth))
        .with(vars)
        .with(json!({ "layout": "layouts/application.html", "robots_noindex": true }))
        .render(template)
}

/// `squish`.
fn squish(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `TemplateFolder.find(params[:id])` with `authorize!` on it (`can :manage,
/// TemplateFolder, account_id:`).
async fn authorized_folder(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    id: &str,
) -> Result<Result<Folder, Response>, AppError> {
    let Some(folder) = templates::find_folder(&state.db, api::params::to_i(id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_account_record(folder.account_id) {
        session.flash_alert("You are not authorized to access this page.");
        return Ok(Err(redirect_to(state, headers, "/")));
    }
    Ok(Ok(folder))
}

/// `GET /template_folders_autocomplete?q=` (or `parent_name=` and `q=`): the matching
/// folders as `{ name:, archived_at:, full_name: }`, the best matches first.
pub async fn autocomplete(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    params: Params,
) -> Result<Response, AppError> {
    let q = params.str("q");
    let parent_param = params.str("parent_name").filter(|p| !p.trim().is_empty());
    let (parent_name, name) = if let Some(parent) = parent_param {
        (Some(parent), q)
    } else {
        // `params[:q].to_s.split(' /', 2).map(&:squish)`.
        let q = q.unwrap_or_default();
        let mut parts = if q.is_empty() {
            Vec::new()
        } else {
            q.splitn(2, " /").map(squish).collect::<Vec<_>>()
        };
        let name = (parts.len() > 1).then(|| parts.remove(1));
        (parts.pop(), name)
    };
    let mut parent_folder_id = None;
    let name = if let Some(name) = name {
        if let Some(parent_name) = &parent_name {
            parent_folder_id =
                templates::find_root_folder_by_name(&state.db, auth.account.id, parent_name)
                    .await?;
        }
        name
    } else {
        parent_name.unwrap_or_default()
    };
    let name = name.to_lowercase();
    let like = (!name.trim().is_empty()).then(|| api::like_pattern(&name));
    let mut folders = templates::autocomplete_folders(
        &state.db,
        auth.account.id,
        parent_folder_id,
        like.as_deref(),
        AUTOCOMPLETE_LIMIT,
    )
    .await?;
    // `sort_by { |e| e.name.downcase.index(name) || Float::MAX }`, a musl `qsort_r` in the
    // Rails image, so equal keys end up where musl puts them.
    let key = |folder: &Folder| -> f64 {
        let lower = folder.name.to_lowercase();
        lower.find(&name).map_or(f64::MAX, |byte| {
            #[allow(clippy::cast_precision_loss)]
            let chars = lower[..byte].chars().count() as f64;
            chars
        })
    };
    loco_pdf::pages::ruby_sort(&mut folders, |a, b| {
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let list: Vec<Value> = folders
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "archived_at": serialize::opt_time(f.archived_at),
                "full_name": f.full_name,
            })
        })
        .collect();
    Ok(api::render(StatusCode::OK, &Value::Array(list)))
}

/// `GET /folders/:id/edit`: the rename modal.
pub async fn edit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let folder = match authorized_folder(&state, &auth, &session, &headers, &id).await? {
        Ok(folder) => folder,
        Err(response) => return Ok(response),
    };
    if hotwire_native(&headers) && !turbo_frame_request(&headers) {
        return Ok(api::unprocessable(
            "The rename folder modal in the Hotwire Native apps is not supported yet",
        ));
    }
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "template_folders/edit.html",
        json!({ "folder": { "id": folder.id, "name": folder.name } }),
    )
}

/// `PUT`/`PATCH /folders/:id`: renames the folder (not the default one), then back to it.
pub async fn update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let folder = match authorized_folder(&state, &auth, &session, &headers, &id).await? {
        Ok(folder) => folder,
        Err(response) => return Ok(response),
    };
    // `params.require(:template_folder).permit(:name)`.
    let attrs = match params.get("template_folder") {
        Some(value) if !blank(value) => value,
        _ => return Err(AppError::Status(StatusCode::BAD_REQUEST)),
    };
    let Some(attrs) = attrs.as_object() else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of String"
        )));
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let default_id = templates::default_folder(&state.db, auth.account.id).await?;
    let name = match attrs.get("name") {
        // Arrays and hashes are not permitted scalars.
        None | Some(Value::Array(_) | Value::Object(_)) => None,
        // `strip_attributes`: blank names become `nil`.
        Some(value) => Some(crate::api::create::strip(Some(
            crate::api::create::values::ruby_to_s(value),
        ))),
    };
    let updated = folder.id != default_id
        && match name {
            None => true,
            // `name` is `NOT NULL`: `update` raises.
            Some(None) => {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "PG::NotNullViolation: null value in column \"name\""
                )));
            }
            Some(Some(name)) => {
                templates::rename_folder(&state.db, folder.id, &name).await?;
                true
            }
        };
    if updated {
        session.flash_notice(state.views.t(&locale, "folder_name_has_been_updated", &[]));
    } else {
        session.flash_alert(state.views.t(&locale, "unable_to_rename_folder", &[]));
    }
    Ok(redirect_to(
        &state,
        &headers,
        &format!("/folders/{}", folder.id),
    ))
}

/// `GET /templates/:template_id/folder/edit`: the move-into-folder modal.
pub async fn edit_template_folder(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if hotwire_native(&headers) && !turbo_frame_request(&headers) {
        return Ok(api::unprocessable(
            "The move into folder modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let Some(folder) = templates::find_folder(&state.db, template.folder_id).await? else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'name' for nil"
        )));
    };
    let parent_name = match folder.parent_folder_id {
        Some(parent_id) => templates::find_folder(&state.db, parent_id)
            .await?
            .map_or_else(|| folder.name.clone(), |p| p.name),
        None => folder.name.clone(),
    };
    let not_false = |key: &str| params.str(key).as_deref() != Some("false");
    let with_subfolder = folder.name != DEFAULT_FOLDER_NAME && not_false("subfolder");
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "templates_folders/edit.html",
        json!({
            "template_id": template.id,
            "with_subfolder": with_subfolder,
            "parent_name": parent_name,
            "autocomplete": not_false("autocomplete").to_string(),
        }),
    )
}

/// `PUT`/`PATCH /templates/:template_id/folder`: moves the template into the folder named
/// `parent_name / name` (created when missing), then back.
pub async fn update_template_folder(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template = match authorized_template(
        &state,
        &auth,
        &session,
        &headers,
        &template_id,
        &[Action::Update],
    )
    .await?
    {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    // `[params[:parent_name], params[:name]].compact_blank.join(' / ')`.
    let name = ["parent_name", "name"]
        .iter()
        .filter_map(|key| params.get(key))
        .filter(|v| !blank(v))
        .map(api::create::values::ruby_to_s)
        .collect::<Vec<_>>()
        .join(" / ");
    let folder_id =
        templates::find_or_create_folder_by_name(&state.db, auth.account.id, auth.user.id, &name)
            .await?;
    templates::move_to_folder(&state.db, template.id, folder_id).await?;
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(
        state
            .views
            .t(&locale, "document_template_has_been_moved", &[]),
    );
    Ok(redirect_back(
        &state,
        &headers,
        &format!("/templates/{}", template.id),
    ))
}
