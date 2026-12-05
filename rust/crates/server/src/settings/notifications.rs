//! `NotificationsSettingsController` (`/settings/notifications`): the completed-email
//! toggle, the BCC address and the reminder durations.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::settings as db;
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
    auth::RequireAuth,
    errors::AppError,
    session::Session,
    state::AppState,
    templates::builder::redirect_back,
};

/// `AccountConfigs::REMINDER_DURATIONS` (their keys, which are also the labels' keys).
const REMINDER_DURATIONS: &[&str] = &[
    "one_hour",
    "two_hours",
    "four_hours",
    "eight_hours",
    "twelve_hours",
    "twenty_four_hours",
    "two_days",
    "three_days",
    "four_days",
    "five_days",
    "six_days",
    "seven_days",
    "eight_days",
    "fifteen_days",
    "twenty_one_days",
    "thirty_days",
];

const RULES: &[(&str, Rule)] = &[
    ("key", Rule::Scalar),
    ("value", Rule::Scalar),
    ("value", Rule::AnyHash),
    ("value", Rule::Scalars),
];

/// A tag attribute value: arrays are joined with spaces.
fn attribute(value: &Value) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::Array(items) => {
            Value::String(items.iter().map(ruby_to_s).collect::<Vec<_>>().join(" "))
        }
        other => Value::String(ruby_to_s(other)),
    }
}

/// `GET /settings/notifications`.
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The notifications settings page") {
        return Ok(response);
    }
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    let completed =
        db::find_user_config(&state.db, auth.user.id, "receive_completed_email").await?;
    let bcc = db::find_account_config(&state.db, auth.account.id, "bcc_emails").await?;
    let reminders =
        db::find_account_config(&state.db, auth.account.id, "submitter_reminders").await?;
    let reminders_value = reminders.as_ref().map_or(Value::Null, stored);
    let selected = match &reminders_value {
        Value::Null | Value::Bool(false) => Map::new(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(ruby_to_s(v))))
            .collect(),
        _ => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'values_at' for the submitter_reminders value"
            )));
        }
    };
    let durations: Vec<(String, &str)> = REMINDER_DURATIONS
        .iter()
        .map(|key| (state.views.t(&locale, key, &[]), *key))
        .collect();
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "notifications_settings/index.html",
        json!({
            "completed_email": {
                "id": completed.as_ref().map(|r| r.id),
                "checked": completed.as_ref().map(stored) != Some(Value::Bool(false)),
            },
            "bcc": {
                "id": bcc.as_ref().map(|r| r.id),
                "value": attribute(&bcc.as_ref().map_or(Value::Null, stored)),
            },
            "reminders": {
                "id": reminders.as_ref().map(|r| r.id),
                "durations": durations,
                "selected": selected,
            },
        }),
    )
}

/// `POST /settings/notifications`: saves the BCC address or the reminders, or removes the
/// config when the value is blank, then back.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permit_map(require_hash(&params, "account_config")?, RULES);
    let key = attrs
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| *k == "bcc_emails" || *k == "submitter_reminders");
    let row = match key {
        Some(key) => db::find_account_config(&state.db, auth.account.id, key).await?,
        // `find_or_initialize_by(key: nil)`.
        None => None,
    };
    let value = match attrs.get("value") {
        Some(value) => value.clone(),
        None => row.as_ref().map_or(Value::Null, stored),
    };
    if blank(&value) {
        // `delete`, a no-op on a new record.
        if let Some(row) = &row {
            db::delete_account_config(&state.db, row.id).await?;
        }
    } else {
        let Some(key) = key else {
            return Err(AppError::Internal(anyhow::anyhow!(
                "PG::NotNullViolation: null value in column \"key\" of relation \"account_configs\""
            )));
        };
        save_account_config(&state, auth.account.id, row.as_ref(), key, &value).await?;
    }
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "changes_have_been_saved", &[]));
    Ok(redirect_back(&state, &headers, "/settings/notifications"))
}
