//! `TemplatesController#new`, `#edit`, `#update` and `#destroy`: the template builder page
//! and its saves, and `TemplatesRecipientsController#create`.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{Duration, Utc};
use loco_db::{JsonText, templates};
use loco_domain::ability::Action;
use serde_json::{Map, Value, json};

use super::uploads::authorized_template;
use crate::{
    api::{
        self, Params,
        permit::{Rule, permit},
        templates::blank,
    },
    auth::RequireAuth,
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::{
        actions::{redirect_to, request_origin},
        start_form::cgi_escape,
    },
    state::AppState,
    template_preview::builder_json,
    webhooks::{self, EventRecord},
};

/// `UserConfig::SHOW_APP_TOUR`.
const SHOW_APP_TOUR: &str = "show_app_tour";

/// `Templates::CreateAttachments.document_extensions` outside multitenant mode
/// (`WORD_EXTENSIONS`).
const DOCUMENT_EXTENSIONS: &str = ".docx, .doc, .odt, .rtf";

/// `turbo_native_app?`.
pub(crate) fn turbo_native_app(headers: &HeaderMap) -> bool {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.contains("Turbo Native") || ua.contains("Hotwire Native"))
}

/// `redirect_back(fallback_location:)`: to the `Referer` when it is on this host (or a
/// path), as `_url_host_allowed?` checks with `raise_on_open_redirects`; else the
/// fallback.
pub(crate) fn redirect_back(state: &AppState, headers: &HeaderMap, fallback: &str) -> Response {
    let referer = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h.rsplit_once(':').map_or(h, |(host, _)| host))
        .unwrap_or_default();
    if let Some(rest) = referer
        .strip_prefix("http://")
        .or_else(|| referer.strip_prefix("https://"))
    {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let referer_host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, h)| h)
            .rsplit_once(':')
            .map_or(authority, |(h, _)| h);
        if referer_host.eq_ignore_ascii_case(host) {
            return found_url(referer);
        }
    } else if referer.starts_with('/') && !referer.starts_with("//") {
        return redirect_to(state, headers, referer);
    }
    redirect_to(state, headers, fallback)
}

fn found_url(url: &str) -> Response {
    crate::request::found(url)
}

/// `head :ok`.
pub(crate) fn head_ok() -> Response {
    let mut response = StatusCode::OK.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    response
}

/// `GET /templates/new`: the new template modal in the `plain` layout. `template[name]`
/// fills in the name, as `CanCanCan` builds the template from `template_params`.
pub async fn new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if turbo_native_app(&headers) {
        return Ok(api::unprocessable(
            "The new template modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let name = params
        .get("template")
        .and_then(Value::as_object)
        .and_then(|t| t.get("name"))
        .filter(|v| !v.is_array() && !v.is_object())
        .and_then(api::templates::cast_string);
    let folder_name = params
        .str("folder_name")
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| "Default".to_owned());
    let locale = locale::app_locale(&state, Some(&auth), params.str("lang").as_deref());
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "name": name,
            "folder_name": folder_name,
        }))
        .render("templates/new.html")
}

/// `POST /templates` (the new template modal): an empty template in the given folder,
/// then the builder. Enqueues `template.created` and the search entry.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    headers: HeaderMap,
    mut params: Params,
) -> Result<Response, AppError> {
    // CanCanCan builds the template from `template_params` before the action, so a
    // missing `template` is `ParameterMissing` (400) before the folder is created.
    wrap_template(&mut params, &headers);
    let attrs = match require_template(&params) {
        Some(nested @ Value::Object(_)) => permit(nested, TEMPLATE_RULES),
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'permit' for an instance of String"
            )));
        }
        None => return Err(AppError::Status(StatusCode::BAD_REQUEST)),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    // The folder is created before the template is saved.
    let folder_id = templates::find_or_create_folder_by_name(
        &state.db,
        auth.account.id,
        auth.user.id,
        &params.str("folder_name").unwrap_or_default(),
    )
    .await?;
    let Some(name) = attrs.get("name").and_then(api::templates::cast_string) else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PG::NotNullViolation: null value in column \"name\""
        )));
    };
    for key in ["schema", "fields", "submitters"] {
        if attrs.get(key) == Some(&Value::Null) {
            return Err(AppError::Internal(anyhow::anyhow!(
                "PG::NotNullViolation: null value in column \"{key}\""
            )));
        }
    }
    let submitters = attrs.get("submitters").cloned().unwrap_or_else(|| {
        json!([{
            "name": state.views.t(&locale, "first_party", &[]),
            "uuid": uuid::Uuid::new_v4().to_string(),
        }])
    });
    let template = templates::insert(
        &state.db,
        &templates::NewTemplate {
            name,
            slug: loco_rails_compat::base58(14),
            schema: JsonText(attrs.get("schema").cloned().unwrap_or_else(|| json!([]))),
            fields: JsonText(attrs.get("fields").cloned().unwrap_or_else(|| json!([]))),
            submitters: JsonText(submitters),
            author_id: auth.user.id,
            account_id: auth.account.id,
            source: "native".into(),
            folder_id,
            external_id: None,
            preferences: JsonText(json!({})),
            shared_link: false,
            variables_schema: attrs.get("variables_schema").cloned().map(JsonText),
        },
    )
    .await?;
    crate::search::reindex_later(&state, "Template", &[template.id]).await;
    webhooks::enqueue(
        &state,
        "template.created",
        &[EventRecord {
            id: template.id,
            account_id: template.account_id,
        }],
    )
    .await;
    Ok(redirect_to(
        &state,
        &headers,
        &format!("/templates/{}/edit", template.id),
    ))
}

/// `GET /templates/:id/edit`: the template builder in the `plain` layout, with the app
/// tour for new users.
pub async fn edit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &id, &[Action::Update]).await?
        {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if turbo_native_app(&headers) {
        return Ok(api::unprocessable(
            "The template builder in the Hotwire Native apps is not supported yet",
        ));
    }

    let tour_param = params.get("tour");
    let tour_true = tour_param.and_then(Value::as_str) == Some("true");
    let mut show_tour_start_form = Value::Null;
    let mut tour = Value::Null;
    if auth.user.created_at > (Utc::now() - Duration::weeks(2)).naive_utc() || tour_true {
        let config = loco_db::signing::user_config(&state.db, auth.user.id, SHOW_APP_TOUR).await?;
        let new_record = config.is_none();
        let value = config.unwrap_or(Value::Null);
        show_tour_start_form = Value::Bool(new_record && tour_param.is_none());
        if new_record || truthy(&value) || tour_true {
            let locale = locale::app_locale(&state, Some(&auth), None);
            let i18n: Map<String, Value> = state
                .views
                .i18n()
                .section(&locale, "app_tour")
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, Value::String(v)))
                .collect();
            // `template_path(@template, params.permit(:tour))`.
            let next_page_path = match tour_param {
                Some(Value::Array(_) | Value::Object(_)) | None => {
                    format!("/templates/{}", template.id)
                }
                Some(value) => format!(
                    "/templates/{}?tour={}",
                    template.id,
                    cgi_escape(&ruby_to_s(value))
                ),
            };
            tour = json!({
                "show_tour": if tour_true { "true".to_owned() } else { ruby_to_s(&value) },
                "next_page_path": next_page_path,
                "i18n": api::rails_json(&Value::Object(i18n)),
            });
        }
    }

    let configs = loco_db::signing::account_configs(
        &state.db,
        auth.account.id,
        &[
            "template_custom_fields",
            "template_date_formats",
            "template_builder_autosave",
        ],
    )
    .await?;
    let config = |key: &str| configs.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let or_empty = |value: Option<&Value>| match value {
        None | Some(Value::Null | Value::Bool(false)) => Value::Array(Vec::new()),
        Some(value) => value.clone(),
    };
    let custom_fields = or_empty(config("template_custom_fields"));
    let date_formats = or_empty(config("template_date_formats"));
    let autosave = config("template_builder_autosave") != Some(&Value::Bool(false));

    let origin = request_origin(&state, &headers);
    let data = builder_json(&state, &origin, &template).await?;
    let archived = template.archived_at.is_some();
    let with_revisions_menu = templates::has_versions(&state.db, template.id).await?;
    let locale = locale::app_locale(&state, Some(&auth), params.str("lang").as_deref());
    Page::new(&state, &session, locale.clone())
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "tour": tour,
            "show_tour_start_form": ruby_to_s(&show_tour_start_form),
            "document_extensions": DOCUMENT_EXTENSIONS,
            "template_data": api::rails_json(&data),
            "custom_fields": api::rails_json(&custom_fields),
            "date_formats": api::rails_json(&date_formats),
            "autosave": autosave.to_string(),
            // `can?(:create, @template.submissions.new(account: current_account))` holds
            // for the user's own account.
            "with_sign_yourself_button": (!archived).to_string(),
            "with_send_button": (!archived).to_string(),
            "with_revisions_menu": with_revisions_menu.to_string(),
        }))
        .render("templates/edit.html")
}

/// Ruby truthiness.
fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false))
}

/// `to_s` of a JSON value as ERB prints it (`nil` is empty).
fn ruby_to_s(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

const CONDITION_RULES: &[(&str, Rule)] = &[
    ("field_uuid", Rule::Scalar),
    ("value", Rule::Scalar),
    ("action", Rule::Scalar),
    ("operation", Rule::Scalar),
];

const SCHEMA_RULES: &[(&str, Rule)] = &[
    ("attachment_uuid", Rule::Scalar),
    ("google_drive_file_id", Rule::Scalar),
    ("name", Rule::Scalar),
    ("dynamic", Rule::Scalar),
    ("conditions", Rule::EachElement(CONDITION_RULES)),
];

const SUBMITTER_RULES: &[(&str, Rule)] = &[
    ("name", Rule::Scalar),
    ("uuid", Rule::Scalar),
    ("is_requester", Rule::Scalar),
    ("linked_to_uuid", Rule::Scalar),
    ("invite_via_field_uuid", Rule::Scalar),
    ("invite_by_uuid", Rule::Scalar),
    ("optional_invite_by_uuid", Rule::Scalar),
    ("email", Rule::Scalar),
    ("order", Rule::Scalar),
];

const AREA_RULES: &[(&str, Rule)] = &[
    ("uuid", Rule::Scalar),
    ("x", Rule::Scalar),
    ("y", Rule::Scalar),
    ("w", Rule::Scalar),
    ("h", Rule::Scalar),
    ("cell_w", Rule::Scalar),
    ("attachment_uuid", Rule::Scalar),
    ("option_uuid", Rule::Scalar),
    ("page", Rule::Scalar),
];

/// `fields: [[...]]` of `TemplatesController#template_params`. `default_value` is
/// listed both as a scalar and as `default_value: []`.
const FIELD_RULES: &[(&str, Rule)] = &[
    ("uuid", Rule::Scalar),
    ("submitter_uuid", Rule::Scalar),
    ("name", Rule::Scalar),
    ("type", Rule::Scalar),
    ("required", Rule::Scalar),
    ("readonly", Rule::Scalar),
    ("default_value", Rule::Scalar),
    ("title", Rule::Scalar),
    ("description", Rule::Scalar),
    ("prefillable", Rule::Scalar),
    // The hash filter comes after the scalars and takes its keys in its own order, so an
    // array `default_value` follows `preferences`.
    ("preferences", Rule::AnyHash),
    ("default_value", Rule::Scalars),
    ("conditions", Rule::EachElement(CONDITION_RULES)),
    (
        "options",
        Rule::EachElement(&[("value", Rule::Scalar), ("uuid", Rule::Scalar)]),
    ),
    (
        "validation",
        Rule::Object(&[
            ("message", Rule::Scalar),
            ("pattern", Rule::Scalar),
            ("min", Rule::Scalar),
            ("max", Rule::Scalar),
            ("step", Rule::Scalar),
        ]),
    ),
    ("areas", Rule::EachElement(AREA_RULES)),
];

const TEMPLATE_RULES: &[(&str, Rule)] = &[
    ("name", Rule::Scalar),
    ("schema", Rule::EachElement(SCHEMA_RULES)),
    ("submitters", Rule::EachElement(SUBMITTER_RULES)),
    ("variables_schema", Rule::AnyHash),
    ("fields", Rule::EachElement(FIELD_RULES)),
];

/// `Template.attribute_names`, the keys `wrap_parameters` nests under `template`.
const TEMPLATE_ATTRIBUTES: &[&str] = &[
    "id",
    "slug",
    "name",
    "schema",
    "fields",
    "submitters",
    "author_id",
    "account_id",
    "archived_at",
    "created_at",
    "updated_at",
    "source",
    "folder_id",
    "external_id",
    "preferences",
    "shared_link",
    "variables_schema",
];

/// `wrap_parameters format: [:json]`: a JSON body without `template` has its template
/// attributes copied into `params[:template]`. JSON params are deep-munged first.
fn wrap_template(params: &mut Params, headers: &HeaderMap) {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| v == "application/json" || v.ends_with("+json"));
    if json {
        deep_munge(&mut params.0);
    }
    let Value::Object(map) = &mut params.0 else {
        return;
    };
    if !json || map.contains_key("template") {
        return;
    }
    let wrapped: Map<String, Value> = map
        .iter()
        .filter(|(k, _)| TEMPLATE_ATTRIBUTES.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    map.insert("template".into(), Value::Object(wrapped));
}

/// `ActionDispatch::Request::Utils.perform_deep_munge`: JSON params lose the `null`s of
/// their arrays.
fn deep_munge(value: &mut Value) {
    match value {
        Value::Array(items) => {
            items.retain(|item| !item.is_null());
            items.iter_mut().for_each(deep_munge);
        }
        Value::Object(map) => map.values_mut().for_each(deep_munge),
        _ => {}
    }
}

/// `params.require(:template)`: `None` for a missing or blank value
/// (`ActionController::ParameterMissing`).
fn require_template(params: &Params) -> Option<&Value> {
    params.get("template").filter(|v| !blank(v))
}

/// `PUT /templates/:id`: the builder's save. Answers `head :ok`, enqueues
/// `template.updated`, and reindexes the search entry when the name changed.
pub async fn update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    mut params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &id, &[Action::Update]).await?
        {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    wrap_template(&mut params, &headers);
    let Some(nested) = require_template(&params) else {
        return Err(AppError::Status(StatusCode::BAD_REQUEST));
    };
    if !nested.is_object() {
        // `permit` on a String: `NoMethodError`.
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of String"
        )));
    }
    let attrs = permit(nested, TEMPLATE_RULES);

    let mut changes = templates::BuilderUpdate::default();
    for key in ["name", "schema", "fields", "submitters"] {
        // `null` for a `NOT NULL` column: `ActiveRecord::NotNullViolation`.
        if attrs.get(key) == Some(&Value::Null) {
            return Err(AppError::Internal(anyhow::anyhow!(
                "PG::NotNullViolation: null value in column \"{key}\""
            )));
        }
    }
    if let Some(name) = attrs.get("name") {
        changes.name = api::templates::cast_string(name);
    }
    changes.schema = attrs.get("schema").map(api::rails_json);
    changes.fields = attrs.get("fields").map(api::rails_json);
    changes.submitters = attrs.get("submitters").map(api::rails_json);
    changes.variables_schema = attrs.get("variables_schema").map(api::rails_json);

    let name_changed = changes
        .name
        .as_ref()
        .is_some_and(|name| *name != template.name);
    templates::update_builder(&state.db, template.id, &changes).await?;
    if name_changed {
        crate::search::reindex_later(&state, "Template", &[template.id]).await;
    }
    webhooks::enqueue(
        &state,
        "template.updated",
        &[EventRecord {
            id: template.id,
            account_id: template.account_id,
        }],
    )
    .await;
    Ok(head_ok())
}

/// `DELETE /templates/:id`: archives the template (with `template.archived`), or deletes
/// it with `permanently=true`; then back to the referring page with a notice.
pub async fn destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &id, &[Action::Destroy])
            .await?
        {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let permanently = matches!(params.get("permanently"), Some(Value::Bool(true)))
        || params.get("permanently").and_then(Value::as_str) == Some("true");

    if permanently {
        let mut tx = state.db.begin().await?;
        let blobs = loco_db::destroy::template(&mut tx, template.id).await?;
        tx.commit().await?;
        crate::purge::purge_later(&state, blobs).await?;
        session.flash_notice(state.views.t(&locale, "template_has_been_removed", &[]));
        if turbo_native_app(&headers) {
            return Ok(redirect_to(&state, &headers, "/templates/archived"));
        }
    } else {
        templates::archive(&state.db, template.id).await?;
        webhooks::enqueue(
            &state,
            "template.archived",
            &[EventRecord {
                id: template.id,
                account_id: template.account_id,
            }],
        )
        .await;
        session.flash_notice(state.views.t(&locale, "template_has_been_archived", &[]));
    }
    Ok(redirect_back(&state, &headers, "/"))
}

/// `GET /templates/:template_id/form` (`TemplatesFormPreviewController#show`).
pub async fn form_preview(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template = match authorized_template(&state, &auth, &session, &headers, &id, &[]).await? {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    if turbo_native_app(&headers) {
        return Ok(api::unprocessable(
            "The template form preview in the Hotwire Native apps is not supported yet",
        ));
    }
    let uuid = params
        .get("uuid")
        .filter(|v| !v.is_null())
        .map(crate::api::create::values::ruby_to_s);
    crate::signing::pages::template_form_preview(
        &state,
        &auth,
        &session,
        &headers,
        template,
        uuid,
        params.str("lang").as_deref(),
    )
    .await
}

const RECIPIENT_RULES: &[(&str, Rule)] = &[
    ("name", Rule::Scalar),
    ("uuid", Rule::Scalar),
    ("is_requester", Rule::Scalar),
    ("optional_invite_by_uuid", Rule::Scalar),
    ("invite_by_uuid", Rule::Scalar),
    ("invite_via_field_uuid", Rule::Scalar),
    ("linked_to_uuid", Rule::Scalar),
    ("email", Rule::Scalar),
    ("option", Rule::Scalar),
    ("order", Rule::Scalar),
];

/// `value.blank?` for a permitted scalar.
fn blank_scalar(value: Option<&Value>) -> bool {
    value.is_none_or(blank)
}

/// `TemplatesRecipientsController#submitters_params` for one recipient; `None` without a
/// uuid.
fn recipient(item: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut s = crate::api::permit::permit_map(item, RECIPIENT_RULES);
    if blank_scalar(s.get("uuid")) {
        return None;
    }
    if s.get("is_requester").and_then(Value::as_str) == Some("1")
        && blank_scalar(s.get("invite_by_uuid"))
        && blank_scalar(s.get("optional_invite_by_uuid"))
    {
        s.insert("is_requester".into(), Value::Bool(true));
    } else {
        s.shift_remove("is_requester");
    }
    if let Some(order) = s.get("order").filter(|v| !blank(v)) {
        let order = match order {
            Value::String(text) => api::params::to_i(text),
            // `Float#to_i` (out-of-range floats saturate instead of becoming bignums).
            #[allow(clippy::cast_possible_truncation)]
            Value::Number(n) => n
                .as_i64()
                .unwrap_or_else(|| n.as_f64().map_or(0, |f| f.trunc() as i64)),
            _ => 0,
        };
        s.insert("order".into(), order.into());
    }
    for key in [
        "invite_by_uuid",
        "optional_invite_by_uuid",
        "invite_via_field_uuid",
    ] {
        if blank_scalar(s.get(key)) {
            s.shift_remove(key);
        }
    }

    // `normalize_option_value`.
    if let Some(option) = s.shift_remove("option").filter(|v| !blank(v)) {
        let option = match &option {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if option == "is_requester" {
            s.insert("is_requester".into(), Value::Bool(true));
        } else if option == "not_set" {
            for key in [
                "is_requester",
                "email",
                "linked_to_uuid",
                "invite_by_uuid",
                "invite_via_field_uuid",
                "optional_invite_by_uuid",
            ] {
                s.shift_remove(key);
            }
        } else if let Some(uuid) = whole_match(&option, "linked_to_") {
            s.insert("linked_to_uuid".into(), uuid.into());
        } else if let Some(uuid) = whole_match(&option, "optional_invite_by_") {
            s.insert("optional_invite_by_uuid".into(), uuid.into());
        } else if let Some(uuid) = whole_match(&option, "invite_by_") {
            s.insert("invite_by_uuid".into(), uuid.into());
        }
    }

    // `reject { |_, v| v.is_a?(String) && v.blank? }`.
    s.retain(|_, v| !matches!(v, Value::String(text) if blank(&Value::String(text.clone()))));
    Some(s)
}

/// `/\A#{prefix}(.*)\z/`: `.` stops at a newline, so a multi-line option does not match.
fn whole_match<'a>(option: &'a str, prefix: &str) -> Option<&'a str> {
    option
        .strip_prefix(prefix)
        .filter(|rest| !rest.contains('\n'))
}

/// `POST /templates/:template_id/recipients`: the recipients form of the template
/// preferences. Answers `{ submitters: }`.
pub async fn recipients(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &id, &[Action::Update]).await?
        {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    let Some(nested) = require_template(&params) else {
        return Err(AppError::Status(StatusCode::BAD_REQUEST));
    };
    let Some(nested) = nested.as_object() else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of String"
        )));
    };
    // `permit(submitters: [[...]]).fetch(:submitters, {}).values`: a hash of recipients
    // (`fields_for` style); an array has no `values`.
    let items: Vec<&Map<String, Value>> = match nested.get("submitters") {
        None => Vec::new(),
        Some(Value::Object(map))
            if map
                .keys()
                .all(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_digit())) =>
        {
            map.values().filter_map(Value::as_object).collect()
        }
        Some(Value::Object(map)) => vec![map],
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'values'"
            )));
        }
    };
    let mut submitters: Vec<Map<String, Value>> = items.into_iter().filter_map(recipient).collect();
    let in_order = submitters
        .iter()
        .enumerate()
        .all(|(index, s)| s.get("order").and_then(Value::as_i64) == i64::try_from(index).ok());
    if in_order {
        for s in &mut submitters {
            s.shift_remove("order");
        }
    }
    let submitters = Value::Array(submitters.into_iter().map(Value::Object).collect());
    templates::write_submitters_json(&state.db, template.id, &api::rails_json(&submitters)).await?;
    Ok(api::render(
        StatusCode::OK,
        &json!({ "submitters": submitters }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipient_of(value: &Value) -> Option<Value> {
        recipient(value.as_object().unwrap()).map(Value::Object)
    }

    #[test]
    fn normalizes_recipients_like_rails() {
        assert_eq!(recipient_of(&json!({ "name": "A" })), None);
        assert_eq!(
            recipient_of(&json!({
                "uuid": "u1", "name": "", "is_requester": "1", "email": "a@example.com",
                "option": "linked_to_u2", "order": "1", "invite_by_uuid": "",
            })),
            Some(
                json!({ "uuid": "u1", "is_requester": true, "linked_to_uuid": "u2",
                         "email": "a@example.com", "order": 1 })
            )
        );
        assert_eq!(
            recipient_of(&json!({ "uuid": "u1", "option": "is_requester", "email": "x" })),
            Some(json!({ "uuid": "u1", "email": "x", "is_requester": true }))
        );
        assert_eq!(
            recipient_of(&json!({ "uuid": "u1", "option": "not_set", "email": "x",
                                 "invite_by_uuid": "u3", "name": "N" })),
            Some(json!({ "name": "N", "uuid": "u1" }))
        );
        assert_eq!(
            recipient_of(&json!({ "uuid": "u1", "option": "optional_invite_by_u4" })),
            Some(json!({ "uuid": "u1", "optional_invite_by_uuid": "u4" }))
        );
    }

    #[test]
    fn keeps_key_order_of_the_permit_list() {
        let value = recipient_of(&json!({ "email": "e", "uuid": "u", "name": "n" })).unwrap();
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["name", "uuid", "email"]);
    }
}
