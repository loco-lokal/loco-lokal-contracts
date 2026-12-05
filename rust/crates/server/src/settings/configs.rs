//! `AccountConfigsController`, `AccountCustomFieldsController`, `UserConfigsController` and
//! `EncryptedUserConfigsController`: the toggles and values the settings pages, the
//! builder and the app tour save.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::settings::{self as db, ConfigRow};
use serde_json::{Map, Value};

use crate::{
    api::{
        self, Params,
        permit::{Rule, permit_map},
        templates::blank,
    },
    auth::RequireAuth,
    errors::AppError,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::builder::{head_ok, redirect_back},
};

/// `AccountConfigsController::ALLOWED_KEYS` (also the keys it may destroy).
const ACCOUNT_CONFIG_KEYS: &[&str] = &[
    "allow_typed_signature",
    "force_mfa",
    "allow_to_resubmit",
    "allow_to_decline",
    "allow_to_delegate",
    "form_prefill_signature",
    "esigning_preference",
    "form_with_confetti",
    "download_links_auth",
    "download_links_expire",
    "force_sso_auth",
    "flatten_result_pdf",
    "enforce_signing_order",
    "with_file_links",
    "with_signature_id",
    "combine_pdf_result_key",
    "require_signing_reason",
    "document_filename_format",
    "enable_mcp",
];

/// `UserConfigsController::ALLOWED_KEYS`.
const USER_CONFIG_KEYS: &[&str] = &["receive_completed_email", "show_app_tour"];

/// `CanCan::AccessDenied`'s default message.
pub(crate) const ACCESS_DENIED: &str = "You are not authorized to access this page.";

/// `permit(:key, :value, { value: {} }, { value: [] })`.
const CONFIG_RULES: &[(&str, Rule)] = &[
    ("key", Rule::Scalar),
    ("value", Rule::Scalar),
    ("value", Rule::AnyHash),
    ("value", Rule::Scalars),
];

/// `AccountCustomFieldsController#account_config_params`, in the order strong parameters
/// writes the keys (scalars first, then the hash filters).
const FIELD_RULES: &[(&str, Rule)] = &[
    ("uuid", Rule::Scalar),
    ("name", Rule::Scalar),
    ("type", Rule::Scalar),
    ("required", Rule::Scalar),
    ("readonly", Rule::Scalar),
    ("default_value", Rule::Scalar),
    ("title", Rule::Scalar),
    ("description", Rule::Scalar),
    ("preferences", Rule::AnyHash),
    ("default_value", Rule::Scalars),
    (
        "options",
        Rule::EachElement(&[("value", Rule::Scalar), ("uuid", Rule::Scalar)]),
    ),
    (
        "validation",
        Rule::EachElement(&[
            ("message", Rule::Scalar),
            ("pattern", Rule::Scalar),
            ("min", Rule::Scalar),
            ("max", Rule::Scalar),
            ("step", Rule::Scalar),
        ]),
    ),
    (
        "areas",
        Rule::EachElement(&[
            ("x", Rule::Scalar),
            ("y", Rule::Scalar),
            ("w", Rule::Scalar),
            ("h", Rule::Scalar),
            ("cell_w", Rule::Scalar),
            ("option_uuid", Rule::Scalar),
        ]),
    ),
];

const CUSTOM_FIELDS_RULES: &[(&str, Rule)] = &[("value", Rule::EachElement(FIELD_RULES))];

/// `params.require(key)`: 400 when missing or blank; a hash, else `permit` raises.
pub(crate) fn require_hash<'a>(
    params: &'a Params,
    key: &str,
) -> Result<&'a Map<String, Value>, AppError> {
    match params.get(key) {
        Some(Value::Object(map)) if !map.is_empty() => Ok(map),
        Some(value) if !blank(value) => Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of {}",
            if value.is_array() { "Array" } else { "String" }
        ))),
        _ => Err(AppError::Status(StatusCode::BAD_REQUEST)),
    }
}

/// The JSON text Rails stores for a serialized value (`ActiveSupport::JSON.encode`).
pub(crate) fn serialize(value: &Value) -> String {
    api::rails_json(value)
}

/// The stored JSON value of a row.
pub(crate) fn stored(row: &ConfigRow) -> Value {
    serde_json::from_str(&row.value).unwrap_or(Value::Null)
}

/// `record.update!(attrs)` / `save!` on an account config found or initialized for `key`:
/// inserts it, updates it when the value changed, or leaves it (no `UPDATE`).
pub(crate) async fn save_account_config(
    state: &AppState,
    account_id: i64,
    row: Option<&ConfigRow>,
    key: &str,
    value: &Value,
) -> Result<(), AppError> {
    if value.is_null() {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PG::NotNullViolation: null value in column \"value\" of relation \"account_configs\""
        )));
    }
    match row {
        None => {
            db::insert_account_config(&state.db, account_id, key, &serialize(value)).await?;
        }
        Some(row) if row.key != key || stored(row) != *value => {
            db::update_account_config(&state.db, row.id, key, &serialize(value)).await?;
        }
        Some(_) => {}
    }
    Ok(())
}

/// `account_config_params` of `AccountConfigsController`: `"1"`/`"0"` become booleans.
fn account_config_attrs(params: &Params) -> Result<Map<String, Value>, AppError> {
    let mut attrs = permit_map(require_hash(params, "account_config")?, CONFIG_RULES);
    if let Some(Value::String(v)) = attrs.get("value")
        && (v == "1" || v == "0")
    {
        let checked = v == "1";
        attrs.insert("value".into(), Value::Bool(checked));
    }
    Ok(attrs)
}

fn invalid_key(controller: &str) -> AppError {
    AppError::Internal(anyhow::anyhow!("{controller}::InvalidKey"))
}

/// `POST /account_configs`: saves one of the allowed account configs, then `head :ok`.
pub async fn account_config_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = account_config_attrs(&params)?;
    let key = attrs.get("key").and_then(Value::as_str).unwrap_or_default();
    if !ACCOUNT_CONFIG_KEYS.contains(&key) {
        return Err(invalid_key("AccountConfigsController"));
    }
    let row = db::find_account_config(&state.db, auth.account.id, key).await?;
    let value = match attrs.get("value") {
        Some(value) => value.clone(),
        None => row.as_ref().map_or(Value::Null, stored),
    };
    save_account_config(&state, auth.account.id, row.as_ref(), key, &value).await?;
    Ok(head_ok())
}

/// `CanCan::AccessDenied`: back to the root with the alert.
pub(crate) fn access_denied(state: &AppState, session: &Session, headers: &HeaderMap) -> Response {
    session.flash_alert(ACCESS_DENIED);
    redirect_to(state, headers, "/")
}

/// `DELETE /account_configs/:id`: removes an allowed account config, then back.
pub async fn account_config_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let Some(row) = db::find_account_config_by_id(&state.db, api::params::to_i(&id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_account_record(row.owner_id) {
        return Ok(access_denied(&state, &session, &headers));
    }
    if !ACCOUNT_CONFIG_KEYS.contains(&row.key.as_str()) {
        return Err(invalid_key("AccountConfigsController"));
    }
    db::delete_account_config(&state.db, row.id).await?;
    Ok(redirect_back(&state, &headers, "/"))
}

/// `POST /account_custom_fields`: replaces the builder's custom fields
/// (`template_custom_fields`) and answers with them.
pub async fn account_custom_fields_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    params: Params,
) -> Result<Response, AppError> {
    let key = "template_custom_fields";
    let row = db::find_account_config(&state.db, auth.account.id, key).await?;
    let attrs = permit_map(
        params.0.as_object().unwrap_or(&Map::new()),
        CUSTOM_FIELDS_RULES,
    );
    let value = match attrs.get("value") {
        Some(value) => value.clone(),
        None => row.as_ref().map_or(Value::Null, stored),
    };
    save_account_config(&state, auth.account.id, row.as_ref(), key, &value).await?;
    Ok(api::ok(&value))
}

/// `POST /user_configs`: saves the completed-email or app-tour setting, then `head :ok`.
pub async fn user_config_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    params: Params,
) -> Result<Response, AppError> {
    let mut attrs = permit_map(require_hash(&params, "user_config")?, CONFIG_RULES);
    if let Some(Value::String(v)) = attrs.get("value") {
        let cast = match v.as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        };
        if let Some(cast) = cast {
            attrs.insert("value".into(), Value::Bool(cast));
        }
    }
    let key = attrs.get("key").and_then(Value::as_str).unwrap_or_default();
    if !USER_CONFIG_KEYS.contains(&key) {
        return Err(invalid_key("UserConfigsController"));
    }
    let row = db::find_user_config(&state.db, auth.user.id, key).await?;
    let value = match attrs.get("value") {
        Some(value) => value.clone(),
        None => row.as_ref().map_or(Value::Null, stored),
    };
    save_user_config(&state, auth.user.id, row.as_ref(), key, &value).await?;
    Ok(head_ok())
}

/// `update!(value:)` on a user config found or initialized for `key`.
pub(crate) async fn save_user_config(
    state: &AppState,
    user_id: i64,
    row: Option<&ConfigRow>,
    key: &str,
    value: &Value,
) -> Result<(), AppError> {
    if value.is_null() {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PG::NotNullViolation: null value in column \"value\" of relation \"user_configs\""
        )));
    }
    match row {
        None => {
            db::insert_user_config(&state.db, user_id, key, &serialize(value)).await?;
        }
        Some(row) if stored(row) != *value => {
            db::update_user_config(&state.db, row.id, &serialize(value)).await?;
        }
        Some(_) => {}
    }
    Ok(())
}

/// `DELETE /encrypted_user_configs/:id`, then back.
pub async fn encrypted_user_config_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let Some(row) = db::find_encrypted_user_config(&state.db, api::params::to_i(&id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_user_record(row.owner_id) {
        return Ok(access_denied(&state, &session, &headers));
    }
    db::delete_encrypted_user_config(&state.db, row.id).await?;
    Ok(redirect_back(&state, &headers, "/"))
}
