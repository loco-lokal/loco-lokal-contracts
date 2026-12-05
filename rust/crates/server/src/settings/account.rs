//! `AccountsController` (`/settings/account`): the account form with the account's
//! preferences, saving the name, time zone, locale and app URL, and scheduling the account
//! for deletion.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::settings::{self as db, ConfigRow};
use serde_json::{Value, json};

use super::{native_unsupported, render};
use crate::{
    api::{self, Params, create::values::ruby_to_s, templates::blank},
    auth::{Auth, RequireAuth},
    errors::AppError,
    session::Session,
    signing::actions::redirect_to,
    state::{APP_URL_KEY, AppState, decrypt_json},
};

/// `AccountsController::LOCALE_OPTIONS`.
pub const LOCALE_OPTIONS: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("fr-FR", "Français"),
    ("es-ES", "Español"),
    ("pt-PT", "Português"),
    ("de-DE", "Deutsch"),
    ("it-IT", "Italiano"),
    ("nl-NL", "Nederlands"),
];

/// The toggles of the preferences section, in page order: `(key, label, tooltip, how the
/// value checks the toggle)`.
const PREFERENCES: &[(&str, &str, Option<&str>, Checked)] = &[
    (
        "force_mfa",
        "force_2fa_with_authenticator_app",
        Some(
            "require_two_factor_authentication_2fa_with_an_authenticator_app_e_g_google_authenticator_authy_all_users_signing_documents_must_pass_the_second_factor_verification_using_a_secure_code_in_addition_to_their_password",
        ),
        Checked::True,
    ),
    (
        "with_signature_id",
        "add_signature_id_to_the_documents",
        Some(
            "add_a_unique_signature_id_and_timestamp_to_each_signature_for_audit_and_traceability_purposes_along_with_the_timestamp_part_of_docuseals_21_cfr_part_11_compliance_settings",
        ),
        Checked::True,
    ),
    (
        "require_signing_reason",
        "require_signing_reason",
        Some(
            "require_signer_to_provide_a_reason_for_signing_before_completing_their_signature_e_g_approvals_certifications_part_of_docuseals_21_cfr_part_11_compliance_settings",
        ),
        Checked::True,
    ),
    (
        "allow_typed_signature",
        "allow_typed_text_signatures",
        Some(
            "allow_signers_to_create_signatures_by_typing_their_name_instead_of_drawing_or_uploading_one",
        ),
        Checked::NotFalse,
    ),
    (
        "allow_to_resubmit",
        "allow_to_resubmit_completed_forms",
        Some(
            "allow_signers_to_resubmit_forms_after_completion_useful_when_corrections_or_multiple_submissions_are_needed",
        ),
        Checked::NotFalse,
    ),
    (
        "allow_to_decline",
        "allow_to_decline_documents",
        Some(
            "allow_recipients_to_decline_signing_a_document_the_decline_reason_notification_will_be_sent_to_the_signature_requester",
        ),
        Checked::NotFalse,
    ),
    (
        "allow_to_delegate",
        "allow_to_delegate_documents",
        Some("allow_recipients_to_delegate_documents"),
        Checked::True,
    ),
    (
        "form_prefill_signature",
        "remember_and_pre_fill_signatures",
        Some("save_a_users_signature_and_automatically_pre_fill_it_in_future_signing_sessions"),
        Checked::NotFalse,
    ),
    (
        "download_links_expire",
        "expirable_file_download_links",
        Some(
            "make_document_download_links_expire_after_40_minutes_to_prevent_long_term_access_and_enhance_security",
        ),
        Checked::NotFalse,
    ),
    (
        "download_links_auth",
        "require_authentication_for_file_download_links",
        Some(
            "require_authentication_with_user_login_or_api_key_to_access_the_document_download_links",
        ),
        Checked::True,
    ),
    (
        "combine_pdf_result_key",
        "combine_completed_documents_and_audit_log",
        Some(
            "combine_signed_documents_and_the_audit_log_into_a_single_pdf_file_for_easier_recordkeeping_and_compliance",
        ),
        Checked::True,
    ),
    (
        "enforce_signing_order",
        "always_enforce_signing_order",
        Some(
            "make_the_recipients_signing_order_always_enforced_so_that_the_second_signer_can_start_signing_their_part_only_after_the_first_signer_has_completed_signing",
        ),
        Checked::True,
    ),
    (
        "with_file_links",
        "use_direct_file_attachment_links_in_the_documents",
        None,
        Checked::True,
    ),
];

#[derive(Clone, Copy)]
enum Checked {
    /// `checked: value` (`check_box` checks only for `true`).
    True,
    /// `checked: value != false`.
    NotFalse,
}

/// The JSON value of a config row (`serialize :value, coder: JSON`).
pub(crate) fn row_value(row: Option<&ConfigRow>) -> Value {
    row.and_then(|r| serde_json::from_str(&r.value).ok())
        .unwrap_or(Value::Null)
}

/// The app URL field: the stored value, or the one that failed validation.
struct AppUrlField {
    value: Value,
    error: Option<String>,
}

async fn show_page(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    params: &Params,
    status: StatusCode,
    app_url: Option<AppUrlField>,
) -> Result<Response, AppError> {
    let locale = crate::locale::app_locale(state, Some(auth), None);
    let Some(timezones) = loco_domain::timezones::select_options(&auth.account.timezone) else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "TZInfo::InvalidTimezoneIdentifier: Invalid identifier: {}",
            auth.account.timezone
        )));
    };
    let configs = db::account_configs(&state.db, auth.account.id).await?;
    let find = |key: &str| configs.iter().find(|r| r.key == key);
    let preferences: Vec<Value> = PREFERENCES
        .iter()
        .map(|(key, label, tip, checked)| {
            let row = find(key);
            let value = row_value(row);
            let checked = match checked {
                Checked::True => value == Value::Bool(true),
                Checked::NotFalse => value != Value::Bool(false),
            };
            json!({
                "key": key,
                "id": row.map(|r| r.id),
                "label": state.views.t(&locale, label, &[]),
                "tip": tip.map(|t| state.views.t(&locale, t, &[])),
                "checked": checked,
                // The last two forms sit in one more `if` (`personalization_advanced`).
                "indent": if matches!(*key, "enforce_signing_order" | "with_file_links") { 12 } else { 10 },
            })
        })
        .collect();
    let app_url = if !auth.account.testing && state.config.app_url.is_none() {
        let field = match app_url {
            Some(field) => field,
            None => AppUrlField {
                value: stored_app_url(state, auth.account.id).await?,
                error: None,
            },
        };
        Some(json!({ "value": ruby_to_s(&field.value), "error": field.error }))
    } else {
        None
    };
    let reindex = params.get("reindex").and_then(Value::as_str) == Some("true");
    let show_reindex = reindex || !db::fulltext_search(&state.db).await?;
    let tour = super::app_tour(state, auth, params, "account").await?;
    render(
        state,
        session,
        auth,
        status,
        "accounts/show.html",
        json!({
            "account": {
                "name": auth.account.name,
                "timezone": auth.account.timezone,
                "locale": auth.account.locale,
            },
            "timezones": timezones,
            "locales": LOCALE_OPTIONS,
            "app_url": app_url,
            "preferences": preferences,
            "reindex": show_reindex.then_some(reindex),
            "tour": tour,
        }),
    )
}

/// The account's stored `app_url` (`EncryptedConfig#value`).
async fn stored_app_url(state: &AppState, account_id: i64) -> Result<Value, AppError> {
    Ok(
        match db::find_encrypted_config(&state.db, account_id, APP_URL_KEY).await? {
            Some(row) => decrypt_json(&state.secrets, &row.value)?,
            None => Value::Null,
        },
    )
}

/// `GET /settings/account`.
pub async fn show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The account settings page") {
        return Ok(response);
    }
    show_page(&state, &session, &auth, &params, StatusCode::OK, None).await
}

/// `params.require(key).permit(*attrs)`: the permitted scalar attributes as strings
/// (`nil` for JSON null).
fn permitted(
    params: &Params,
    key: &str,
    attrs: &[&str],
) -> Result<Vec<(String, Option<String>)>, AppError> {
    let value = match params.get(key) {
        Some(value) if !blank(value) => value,
        _ => return Err(AppError::Status(StatusCode::BAD_REQUEST)),
    };
    let Some(object) = value.as_object() else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of {}",
            if value.is_array() { "Array" } else { "String" }
        )));
    };
    Ok(attrs
        .iter()
        .filter_map(|attr| match object.get(*attr) {
            None | Some(Value::Array(_) | Value::Object(_)) => None,
            Some(Value::Null) => Some(((*attr).to_owned(), None)),
            Some(value) => Some(((*attr).to_owned(), Some(ruby_to_s(value)))),
        })
        .collect())
}

/// `URI.parse(value).class.in?([URI::HTTP, URI::HTTPS])`; `Err` where Ruby's RFC 3986
/// parser raises `URI::InvalidURIError`.
fn http_uri(value: &str) -> Result<bool, AppError> {
    let (before_fragment, fragment) = value.split_once('#').unwrap_or((value, ""));
    let (main, _query) = before_fragment
        .split_once('?')
        .unwrap_or((before_fragment, ""));
    let valid_char = |c: char| c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/%[]".contains(c);
    if !main.chars().all(valid_char)
        || !fragment.chars().all(|c| valid_char(c) || c == '?')
        || fragment.contains('#')
    {
        return Err(AppError::Internal(anyhow::anyhow!(
            "URI::InvalidURIError: bad URI (is not URI?): {value:?}"
        )));
    }
    let Some((scheme, rest)) = main.split_once(':') else {
        return Ok(false);
    };
    let scheme_ok = scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    if !scheme_ok || scheme.contains('/') {
        return Ok(false);
    }
    let http = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    if http && let Some(authority) = rest.strip_prefix("//") {
        let authority = authority.split('/').next().unwrap_or_default();
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        if host_port.contains('[') || host_port.contains(']') {
            return Err(unsupported_uri(value));
        }
        if let Some((_, port)) = host_port.rsplit_once(':')
            && !port.chars().all(|c| c.is_ascii_digit())
        {
            return Err(AppError::Internal(anyhow::anyhow!(
                "URI::InvalidURIError: bad URI (is not URI?): {value:?}"
            )));
        }
    }
    Ok(http)
}

fn unsupported_uri(value: &str) -> AppError {
    AppError::Unsupported(format!(
        "App URLs with IP literals ({value}) are not supported yet"
    ))
}

/// `PUT`/`PATCH /settings/account`.
pub async fn update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permitted(&params, "account", &["name", "timezone", "locale"])?;
    let mut account = auth.account.clone();
    for (attr, value) in attrs {
        let Some(value) = value else {
            return Err(AppError::Internal(anyhow::anyhow!(
                "PG::NotNullViolation: null value in column \"{attr}\" of relation \"accounts\""
            )));
        };
        match attr.as_str() {
            "name" => account.name = value,
            "timezone" => account.timezone = value,
            _ => account.locale = value,
        }
    }
    db::update_account(
        &state.db,
        account.id,
        &account.name,
        &account.timezone,
        &account.locale,
    )
    .await?;
    let auth = Auth { account, ..auth };

    // `can?(:manage, @encrypted_config)` holds for the account's own config.
    let row = db::find_encrypted_config(&state.db, auth.account.id, APP_URL_KEY).await?;
    let stored = match &row {
        Some(row) => decrypt_json(&state.secrets, &row.value)?,
        None => Value::Null,
    };
    let mut value = stored.clone();
    if params.get("encrypted_config").is_some_and(|v| !blank(v)) {
        for (_, new) in permitted(&params, "encrypted_config", &["value"])? {
            value = new.map_or(Value::Null, Value::String);
        }
    }
    if !http_uri(&ruby_to_s(&value))? {
        let locale = crate::locale::app_locale(&state, Some(&auth), None);
        let error = state.views.t(&locale, "should_be_a_valid_url", &[]);
        return show_page(
            &state,
            &session,
            &auth,
            &params,
            StatusCode::UNPROCESSABLE_ENTITY,
            Some(AppUrlField {
                value,
                error: Some(error),
            }),
        )
        .await;
    }
    let encrypted = || state.secrets.encryptor.encrypt(&api::rails_json(&value));
    match row {
        None => {
            db::insert_encrypted_config(&state.db, auth.account.id, APP_URL_KEY, &encrypted())
                .await?;
        }
        Some(row) if stored != value => {
            db::update_encrypted_config(&state.db, row.id, &encrypted()).await?;
        }
        Some(_) => {}
    }
    state.refresh_default_url().await?;
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(
        state
            .views
            .t(&locale, "account_information_has_been_updated", &[]),
    );
    Ok(redirect_to(&state, &headers, "/settings/account"))
}

/// `DELETE /settings/account`. Rails calls `true_user.skip_reconfirmation!` first, which
/// this edition's `User` (without Devise's `:confirmable`) does not have: the request
/// fails with 500 before anything changes.
pub async fn destroy(RequireAuth(_auth): RequireAuth) -> Result<Response, AppError> {
    Err(AppError::Internal(anyhow::anyhow!(
        "NoMethodError: undefined method 'skip_reconfirmation!' for an instance of User"
    )))
}
