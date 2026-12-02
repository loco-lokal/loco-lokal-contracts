//! `TemplatesVersionsController` (`/templates/:template_id/versions`) and
//! `TemplateVersions`: the builder's revisions menu.
//!
//! Not supported yet (422): versions of templates with dynamic documents.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::templates::{self, Template, TemplateVersion};
use loco_domain::ability::Action;
use serde_json::{Map, Value, json};
use sha1::{Digest as _, Sha1};

use super::{builder::head_ok, uploads::authorized_template};
use crate::{
    api::{self, serialize},
    auth::RequireAuth,
    errors::AppError,
    session::Session,
    signing::actions::request_origin,
    state::AppState,
    template_preview::documents_json,
};

const DYNAMIC_UNSUPPORTED: &str =
    "Versions of templates with dynamic documents are not supported yet";

/// `version.as_json(TemplateVersions::SERIALIZE_PARAMS)`.
fn version_json(version: &TemplateVersion) -> Map<String, Value> {
    let full_name = [&version.author_first_name, &version.author_last_name]
        .into_iter()
        .filter_map(|n| n.as_deref().filter(|n| !n.trim().is_empty()))
        .collect::<Vec<_>>()
        .join(" ");
    let mut map = Map::new();
    map.insert("id".into(), version.id.into());
    map.insert("created_at".into(), serialize::time(version.created_at));
    map.insert(
        "author".into(),
        json!({ "email": version.author_email, "full_name": full_name }),
    );
    map
}

fn has_items(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

/// `GET /templates/:template_id/versions`.
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    let versions = templates::versions(&state.db, template.id).await?;
    let list: Vec<Value> = versions
        .iter()
        .map(|v| Value::Object(version_json(v)))
        .collect();
    Ok(api::render(StatusCode::OK, &Value::Array(list)))
}

/// `GET /templates/:template_id/versions/:id`: `TemplateVersions.serialize`.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path((template_id, id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    let Some(version) =
        templates::find_version(&state.db, template.id, api::params::to_i(&id)).await?
    else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    let mut data = match &version.data.0 {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    if has_items(data.get("dynamic_documents")) {
        return Ok(api::unprocessable(DYNAMIC_UNSUPPORTED));
    }
    // `data['schema'].to_a`: a version without schema has no documents.
    let schema = data.get("schema").cloned().unwrap_or(Value::Null);
    let documents = if has_items(Some(&schema)) {
        let origin = request_origin(&state, &headers);
        documents_json(&state, &origin, template.id, &schema).await?
    } else {
        Value::Array(Vec::new())
    };
    data.insert("documents".into(), documents);
    data.insert("dynamic_documents".into(), Value::Array(Vec::new()));
    let mut body = version_json(&version);
    body.insert("data".into(), Value::Object(data));
    Ok(api::render(StatusCode::OK, &Value::Object(body)))
}

/// `TemplateVersions.build_data`: `template.as_json(only: DATA_FIELDS)` (in the model's
/// attribute order) with `dynamic_documents`.
fn build_data(template: &Template) -> Value {
    json!({
        "name": template.name,
        "schema": template.schema.0,
        "submitters": template.submitters.0,
        "variables_schema": template.variables_schema.as_ref().map_or(Value::Null, |v| v.0.clone()),
        "fields": template.fields.0,
        "dynamic_documents": [],
    })
}

fn has_dynamic_documents(template: &Template) -> bool {
    template
        .schema
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| {
            !matches!(
                item.get("dynamic"),
                None | Some(Value::Null | Value::Bool(false))
            )
        })
}

/// `POST /templates/:template_id/versions`: `TemplateVersions.find_or_create_for`, then
/// `head :ok`.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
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
    if has_dynamic_documents(&template) {
        return Ok(api::unprocessable(DYNAMIC_UNSUPPORTED));
    }
    let data = api::rails_json(&build_data(&template));
    let sha1 = hex::encode(Sha1::digest(data.as_bytes()));
    templates::find_or_create_version(&state.db, template.id, auth.user.id, &data, &sha1).await?;
    Ok(head_ok())
}
