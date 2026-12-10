//! Account and personal settings: `SettingsController` (`/settings`), `AccountsController`,
//! `PersonalizationSettingsController`, `NotificationsSettingsController`,
//! `EsignSettingsController`, `AccountConfigsController`, `AccountCustomFieldsController`,
//! `UserConfigsController`, `UserSignaturesController`, `UserInitialsController`,
//! `EncryptedUserConfigsController`, the users (`UsersController`,
//! `UsersSendResetPasswordController`), the profile (`ProfileController`,
//! `MfaSetupController`), test mode (`TestingAccountsController`) and the SSO and SMS
//! placeholders, and the MCP tokens (`McpSettingsController`).

pub mod account;
pub mod api_tokens;
pub mod configs;
pub mod esign;
pub mod integrations;
pub mod mcp;
pub mod notifications;
pub mod personalization;
pub mod profile;
pub mod signatures;
pub mod users;
pub mod webhooks;

use axum::{
    Router,
    extract::State,
    http::HeaderMap,
    response::Response,
    routing::{delete, get, post},
};
use serde_json::{Value, json};

use crate::{
    api,
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    state::AppState,
    templates::folders::hotwire_native,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings", get(index))
        .route(
            "/settings/account",
            get(account::show)
                .put(account::update)
                .patch(account::update)
                .delete(account::destroy),
        )
        .route(
            "/settings/personalization",
            get(personalization::show).post(personalization::create),
        )
        .route(
            "/settings/notifications",
            get(notifications::index).post(notifications::create),
        )
        .route(
            "/settings/esign",
            get(esign::show)
                .post(esign::create)
                .put(esign::update)
                .patch(esign::update)
                .delete(esign::destroy),
        )
        .route("/settings/esign/new", get(esign::new))
        .route("/account_configs", post(configs::account_config_create))
        .route(
            "/account_configs/{id}",
            delete(configs::account_config_destroy),
        )
        .route(
            "/account_custom_fields",
            post(configs::account_custom_fields_create),
        )
        .route("/user_configs", post(configs::user_config_create))
        .route(
            "/encrypted_user_configs/{id}",
            delete(configs::encrypted_user_config_destroy),
        )
        .route(
            "/user_signature",
            axum::routing::put(signatures::signature_update)
                .patch(signatures::signature_update)
                .delete(signatures::signature_destroy),
        )
        .route("/user_signature/edit", get(signatures::signature_edit))
        .route(
            "/user_initials",
            axum::routing::put(signatures::initials_update)
                .patch(signatures::initials_update)
                .delete(signatures::initials_destroy),
        )
        .route("/user_initials/edit", get(signatures::initials_edit))
        .route("/settings/users", get(users::index))
        .route("/settings/users.csv", get(users::index))
        .route("/settings/users.json", get(users::index))
        .route("/settings/users.html", get(users::index))
        .route("/settings/users/{status}", get(users::index_status))
        .route("/users", post(users::create))
        .route("/users/new", get(users::new))
        .route(
            "/users/{id}",
            axum::routing::put(users::update)
                .patch(users::update)
                .delete(users::destroy),
        )
        .route("/users/{id}/edit", get(users::edit))
        .route(
            "/users/{id}/send_reset_password",
            axum::routing::put(users::send_reset_password).patch(users::send_reset_password),
        )
        .route("/settings/profile", get(profile::index))
        .route(
            "/settings/profile/update_contact",
            axum::routing::patch(profile::update_contact),
        )
        .route(
            "/settings/profile/update_password",
            axum::routing::patch(profile::update_password),
        )
        .route(
            "/mfa_setup",
            get(profile::mfa_show)
                .post(profile::mfa_create)
                .delete(profile::mfa_destroy),
        )
        .route("/mfa_setup/new", get(profile::mfa_new))
        .route("/mfa_setup/edit", get(profile::mfa_edit))
        .route(
            "/testing_account",
            post(profile::testing_create).delete(profile::testing_destroy),
        )
        .route("/settings/sso", get(profile::sso))
        .route("/settings/sms", get(profile::sms))
        .route(
            "/settings/api",
            get(api_tokens::index).post(api_tokens::create),
        )
        .route(
            "/settings/reveal_access_token",
            get(api_tokens::reveal_show).post(api_tokens::reveal_create),
        )
        .route("/testing_api_settings", get(api_tokens::testing))
        .route(
            "/settings/webhooks",
            get(webhooks::index).post(webhooks::create),
        )
        .route("/settings/webhooks/new", get(webhooks::new))
        .route(
            "/settings/webhooks/{id}",
            get(webhooks::show)
                .put(webhooks::update)
                .patch(webhooks::update)
                .delete(webhooks::destroy),
        )
        .route("/settings/webhooks/{id}/resend", post(webhooks::resend))
        .route(
            "/settings/webhooks/{webhook_id}/events/{uuid}",
            get(webhooks::event_show),
        )
        .route(
            "/settings/webhooks/{webhook_id}/events/{uuid}/resend",
            post(webhooks::event_resend),
        )
        .route(
            "/settings/webhooks/{webhook_id}/events/{uuid}/refresh",
            post(webhooks::event_refresh),
        )
        .route(
            "/webhook_secret/{id}",
            get(webhooks::secret_show)
                .put(webhooks::secret_update)
                .patch(webhooks::secret_update),
        )
        .route("/webhook_hmac/{id}", get(webhooks::hmac_show))
        .route(
            "/webhook_preferences/{id}",
            axum::routing::put(webhooks::preferences_update).patch(webhooks::preferences_update),
        )
        .route(
            "/settings/email",
            get(integrations::email_index).post(integrations::email_create),
        )
        .route("/settings/email/{id}", delete(integrations::email_destroy))
        .route(
            "/settings/storage",
            get(integrations::storage_index).post(integrations::storage_create),
        )
        .route(
            "/settings/search_entries_reindex",
            post(integrations::reindex),
        )
        .route("/timestamp_server", post(integrations::timestamp_create))
        .route("/verify_pdf_signature", post(integrations::verify))
        .route("/settings/mcp", get(mcp::index).post(mcp::create))
        .route("/settings/mcp/new", get(mcp::new))
        .route("/settings/mcp/{id}", delete(mcp::destroy))
}

fn env_present(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| !v.trim().is_empty())
}

/// `Docuseal.version`: `.version` in the app root, else the first line of
/// `public/version`.
pub(crate) fn version(state: &AppState) -> Option<String> {
    let root = &state.config.app_root;
    if let Ok(text) = std::fs::read_to_string(root.join(".version")) {
        return Some(text.trim().to_owned());
    }
    std::fs::read_to_string(root.join("public/version"))
        .ok()
        .map(|text| text.lines().next().unwrap_or_default().trim().to_owned())
}

/// The links of `shared/_settings_nav` for the signed-in user (outside multitenant and
/// demo mode, where every ability check on the account's records passes).
pub(crate) fn nav(state: &AppState, auth: &Auth) -> Value {
    let true_user = !auth.impersonating();
    let testing = auth.account.testing;
    let version = version(state).filter(|v| !v.is_empty());
    json!({
        "email": true_user && !env_present("SMTP_ADDRESS"),
        "storage": true_user
            && !env_present("S3_ATTACHMENTS_BUCKET")
            && !env_present("GCS_BUCKET")
            && !env_present("AZURE_CONTAINER"),
        "sms": true_user,
        "admin": true_user || testing,
        "sso": true_user,
        "test_mode": true_user || testing,
        "version": version,
    })
}

/// The Hotwire Native apps get other markup (`native_title`, `turbo_action`, the
/// `native-modal` of `shared/_turbo_modal`), which is not ported.
pub(crate) fn native_unsupported(headers: &HeaderMap, what: &str) -> Option<Response> {
    hotwire_native(headers).then(|| {
        api::unprocessable(format!(
            "{what} in the Hotwire Native apps is not supported yet"
        ))
    })
}

/// Renders a settings page in the application layout with the nav's locals.
pub(crate) fn render(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    status: axum::http::StatusCode,
    template: &str,
    vars: Value,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    Page::new(state, session, locale)
        .auth(Some(auth))
        .status(status)
        .with(json!({ "settings_nav": nav(state, auth), "robots_noindex": true }))
        .with(vars)
        .render(template)
}

/// `GET /settings`: the settings menu (`settings/index`).
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The settings menu") {
        return Ok(response);
    }
    render(
        &state,
        &session,
        &auth,
        axum::http::StatusCode::OK,
        "settings/index.html",
        json!({}),
    )
}

/// `shared/_app_tour` (`UserConfig::SHOW_APP_TOUR`): `None` when the tour is not rendered.
pub(crate) async fn app_tour(
    state: &AppState,
    auth: &Auth,
    params: &api::Params,
    kind: &str,
) -> Result<Option<Value>, AppError> {
    let tour_true = params.get("tour").and_then(Value::as_str) == Some("true");
    if auth.user.created_at <= (chrono::Utc::now() - chrono::Duration::weeks(2)).naive_utc()
        && !tour_true
    {
        return Ok(None);
    }
    let config = loco_db::signing::user_config(&state.db, auth.user.id, "show_app_tour").await?;
    let new_record = config.is_none();
    let value = config.unwrap_or(Value::Null);
    let truthy = !matches!(value, Value::Null | Value::Bool(false));
    if !(new_record || truthy || tour_true) {
        return Ok(None);
    }
    let locale = locale::app_locale(state, Some(auth), None);
    let i18n: serde_json::Map<String, Value> = state
        .views
        .i18n()
        .section(&locale, "app_tour")
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    Ok(Some(json!({
        "show_tour": if tour_true {
            "true".to_owned()
        } else {
            api::create::values::ruby_to_s(&value)
        },
        "type": kind,
        "i18n": api::rails_json(&Value::Object(i18n)),
    })))
}
