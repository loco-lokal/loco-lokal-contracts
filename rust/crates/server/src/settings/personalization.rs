//! `PersonalizationSettingsController` (`/settings/personalization`): the account's email
//! templates, completed form message and button, policy links and confetti toggle.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::settings::{self as db, ConfigRow};
use serde_json::{Map, Value, json};

use super::{
    configs::{require_hash, save_account_config, stored},
    native_unsupported, render,
};
use crate::{
    api::{
        Params,
        create::values::ruby_to_s,
        permit::{Rule, permit_map},
        templates::blank,
    },
    auth::{Auth, RequireAuth},
    errors::AppError,
    session::Session,
    state::AppState,
    templates::builder::redirect_back,
};

/// `PersonalizationSettingsController::ALLOWED_KEYS` outside multitenant mode.
const ALLOWED_KEYS: &[&str] = &[
    "form_completed_button",
    "submitter_invitation_email",
    "submitter_invitation_reminder_email",
    "submitter_documents_copy_email",
    "submitter_completed_email",
    "form_completed_message",
    "policy_links",
];

const RULES: &[(&str, Rule)] = &[
    ("key", Rule::Scalar),
    ("value", Rule::Scalar),
    ("value", Rule::AnyHash),
    ("value", Rule::Scalars),
];

/// `AccountConfig::EMAIL_VARIABLES`.
fn email_variables(key: &str) -> &'static [&'static str] {
    match key {
        "submitter_completed_email" => {
            &["template.name", "submission.submitters", "submission.link"]
        }
        "submitter_documents_copy_email" => &["template.name", "documents.link", "account.name"],
        _ => &["template.name", "submitter.link", "account.name"],
    }
}

/// `AccountConfigs.find_or_initialize_for_key(current_account, key)`: the row (possibly the
/// first account's) and its value, or the default value of a new record.
async fn find_or_initialize_for_key(
    state: &AppState,
    auth: &Auth,
    locale: &str,
    key: &str,
) -> Result<(Option<ConfigRow>, Value), AppError> {
    let row = db::find_account_config_with_fallback(&state.db, auth.account.id, key).await?;
    let value = match &row {
        Some(row) => stored(row),
        None if key.ends_with("_email") => {
            crate::templates::settings::email_config(state, auth.account.id, locale, key).await?
        }
        None => Value::Null,
    };
    Ok((row, value))
}

/// A text field's value (`value_before_type_cast`): none for `nil`.
fn field(value: &Value, name: &str) -> Value {
    match value.get(name) {
        None | Some(Value::Null) => Value::Null,
        Some(v) => Value::String(ruby_to_s(v)),
    }
}

/// `f.object.value.values_at(...)` needs a hash; anything else raises.
fn hash_value<'a>(value: &'a Value, key: &str) -> Result<&'a Value, AppError> {
    if value.is_object() {
        Ok(value)
    } else {
        Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'values_at' for the {key} config value"
        )))
    }
}

/// `(f.object.value || {})`.
fn hash_or_empty(value: &Value, key: &str) -> Result<Value, AppError> {
    match value {
        Value::Null | Value::Bool(false) => Ok(json!({})),
        value => hash_value(value, key).cloned(),
    }
}

/// `GET /settings/personalization`.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The personalization settings page") {
        return Ok(response);
    }
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    let mut forms = Map::new();
    for (name, key) in [
        ("invitation", "submitter_invitation_email"),
        ("documents_copy", "submitter_documents_copy_email"),
        ("completed", "submitter_completed_email"),
    ] {
        let (row, value) = find_or_initialize_for_key(&state, &auth, &locale, key).await?;
        let value = hash_value(&value, key)?;
        let not_false = |field: &str| value.get(field) != Some(&Value::Bool(false));
        forms.insert(
            name.into(),
            json!({
                "id": row.map(|r| r.id),
                "subject": field(value, "subject"),
                "body": field(value, "body"),
                "variables": email_variables(key),
                "attach_documents": not_false("attach_documents"),
                "attach_audit_log": not_false("attach_audit_log"),
                "bcc_recipients": value.get("bcc_recipients") == Some(&Value::Bool(true)),
                "enabled": not_false("enabled"),
            }),
        );
    }
    for (name, key, fields) in [
        ("message", "form_completed_message", &["title", "body"]),
        ("button", "form_completed_button", &["title", "url"]),
    ] {
        let (row, value) = find_or_initialize_for_key(&state, &auth, &locale, key).await?;
        let value = hash_or_empty(&value, key)?;
        let mut form = Map::new();
        form.insert("id".into(), json!(row.map(|r| r.id)));
        for f in fields {
            form.insert((*f).into(), field(&value, f));
        }
        forms.insert(name.into(), Value::Object(form));
    }
    let (row, value) = find_or_initialize_for_key(&state, &auth, &locale, "policy_links").await?;
    let policy = match value {
        Value::Null => Value::Null,
        Value::String(s) => Value::String(s),
        _ => {
            return Err(AppError::Unsupported(
                "Policy links that are not text are not supported yet".into(),
            ));
        }
    };
    forms.insert(
        "policy".into(),
        json!({ "id": row.map(|r| r.id), "value": policy }),
    );
    let confetti =
        db::find_account_config(&state.db, auth.account.id, "form_with_confetti").await?;
    forms.insert(
        "confetti".into(),
        json!({
            "id": confetti.as_ref().map(|r| r.id),
            "checked": confetti.as_ref().map(stored) == Some(Value::Bool(true)),
        }),
    );
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "personalization_settings/show.html",
        Value::Object(forms),
    )
}

/// `POST /settings/personalization`: saves one of the allowed configs (blank hash values
/// dropped), or removes it when the value is blank, then back with a notice.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let mut attrs = permit_map(require_hash(&params, "account_config")?, RULES);
    match attrs.get_mut("value") {
        Some(Value::Object(map)) => {
            for value in map.values_mut() {
                if let Value::String(s) = value
                    && (s == "true" || s == "false")
                {
                    *value = Value::Bool(s == "true");
                }
            }
        }
        Some(Value::Array(_)) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'transform_values!' for an instance of Array"
            )));
        }
        _ => {}
    }
    let key = attrs.get("key").cloned().unwrap_or(Value::Null);
    let key_text = key.as_str().unwrap_or_default();
    let row = match &key {
        Value::Null => None,
        key => db::find_account_config(&state.db, auth.account.id, &ruby_to_s(key)).await?,
    };
    if !ALLOWED_KEYS.contains(&key_text) {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PersonalizationSettingsController::InvalidKey"
        )));
    }
    let mut value = match attrs.remove("value") {
        Some(value) => value,
        None => row.as_ref().map_or(Value::Null, stored),
    };
    if let Value::Object(map) = &mut value {
        map.retain(|_, v| !blank(v) || *v == Value::Bool(false));
    }
    if value != Value::Bool(false) && blank(&value) {
        if let Some(row) = &row {
            db::delete_account_config(&state.db, row.id).await?;
        }
    } else {
        save_account_config(&state, auth.account.id, row.as_ref(), key_text, &value).await?;
    }
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "settings_have_been_saved", &[]));
    Ok(redirect_back(&state, &headers, "/settings/personalization"))
}
