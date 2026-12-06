//! `ProfileController` (`/settings/profile`: contact details and password),
//! `MfaSetupController` (`/mfa_setup`), `TestingAccountsController`
//! (`/testing_account`) and the SSO and SMS placeholders (`SsoSettingsController`,
//! `SmsSettingsController`).

use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::users::{self, User, UserAttributes};
use loco_rails_compat::devise::Totp;
use loco_storage::Attachment;
use serde_json::{Map, Value, json};

use super::{
    configs::require_hash,
    native_unsupported, render,
    users::{
        input_tag, normalize_email, strip_attribute, validate_email, validate_password_length,
    },
};
use crate::{
    api::{self, Params, create::values::ruby_to_s},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::PRODUCT_NAME,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::{
        builder::redirect_back,
        settings::{turbo_stream_replace, turbo_stream_replace_exact},
    },
    validation::Errors,
};

/// `settings_profile_index_path`.
const PROFILE_PATH: &str = "/settings/profile";
/// `RateLimit.call("mfa-setup-otp-#{id}", limit: 5, ttl: 5.minutes, enabled: true)`.
const MFA_LIMIT: u32 = 5;
const MFA_TTL: Duration = Duration::from_mins(5);
/// `ROTP::OTP::DEFAULT_INTERVAL`.
const OTP_INTERVAL: i64 = 30;

/// `params.require(:user).permit(*keys)`: the permitted scalars, `nil` kept.
fn permitted(params: &Params, keys: &[&str]) -> Result<Map<String, Value>, AppError> {
    let hash = require_hash(params, "user")?;
    let mut out = Map::new();
    for (key, value) in hash {
        if keys.contains(&key.as_str()) {
            match value {
                Value::Array(_) | Value::Object(_) => {}
                Value::Null => {
                    out.insert(key.clone(), Value::Null);
                }
                other => {
                    out.insert(key.clone(), Value::String(ruby_to_s(other)));
                }
            }
        }
    }
    Ok(out)
}

fn blank_str(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

// -- the profile page -------------------------------------------------------------------

/// `UserConfigs.load_signature` / `load_initials`: the URL of the saved image.
async fn saved_image_url(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, AppError> {
    let Some(uuid) = loco_db::signing::user_config(&state.db, user_id, key)
        .await?
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|v| !v.trim().is_empty())
    else {
        return Ok(None);
    };
    let attachments =
        Attachment::with_blobs_for_records(&state.db, "User", &[user_id], key).await?;
    let Some((_, blob)) = attachments.into_iter().find(|(a, _)| a.uuid == uuid) else {
        return Ok(None);
    };
    let origin = crate::signing::actions::request_origin(state, headers);
    Ok(Some(crate::disk::blob_url(state, &origin, &blob)))
}

/// `profile/index` with the values of `user` (the current user, possibly with unsaved
/// changes), the shown `email` (`None` when blank) and its errors.
#[allow(clippy::too_many_arguments)]
async fn render_index(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    headers: &HeaderMap,
    user: &User,
    email: Option<&str>,
    errors: &Errors,
    status: StatusCode,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    let error = |attr: &str| errors.field_message(&state.views, &locale, attr);
    let contact = json!({
        "first_name_html": input_tag(&[
            ("required", Some("required")),
            ("class", Some("base-input")),
            ("dir", Some("auto")),
            ("type", Some("text")),
            ("value", user.first_name.as_deref()),
            ("name", Some("user[first_name]")),
            ("id", Some("user_first_name")),
        ], error("first_name").as_deref()),
        "last_name_html": input_tag(&[
            ("class", Some("base-input")),
            ("dir", Some("auto")),
            ("type", Some("text")),
            ("value", user.last_name.as_deref()),
            ("name", Some("user[last_name]")),
            ("id", Some("user_last_name")),
        ], error("last_name").as_deref()),
        "email_html": input_tag(&[
            ("autocomplete", Some("off")),
            ("class", Some("base-input")),
            ("type", Some("email")),
            ("value", email),
            ("name", Some("user[email]")),
            ("id", Some("user_email")),
        ], error("email").as_deref()),
    });
    let password = json!({
        "password_html": input_tag(&[
            ("autocomplete", Some("off")),
            ("class", Some("base-input peer w-full")),
            ("required", Some("required")),
            ("type", Some("password")),
            ("name", Some("user[password]")),
            ("id", Some("user_password")),
        ], error("password").as_deref()),
        "confirmation_html": input_tag(&[
            ("autocomplete", Some("off")),
            ("class", Some("base-input")),
            ("type", Some("password")),
            ("name", Some("user[password_confirmation]")),
            ("id", Some("user_password_confirmation")),
        ], error("password_confirmation").as_deref()),
        "current_html": input_tag(&[
            ("autocomplete", Some("current-password")),
            ("class", Some("base-input")),
            ("type", Some("password")),
            ("name", Some("user[current_password]")),
            ("id", Some("user_current_password")),
        ], error("current_password").as_deref()),
    });
    // The layout shows the current user as assigned, unsaved changes included.
    let mut shown = auth.clone();
    shown.user = user.clone();
    render(
        state,
        session,
        &shown,
        status,
        "profile/index.html",
        json!({
            "user_id": auth.user.id,
            "contact": contact,
            "password": password,
            "has_errors": !errors.is_empty(),
            "signature_url": saved_image_url(state, headers, auth.user.id, "signature").await?,
            "initials_url": saved_image_url(state, headers, auth.user.id, "initials").await?,
            "show_password": !auth.impersonating() && !auth.account.testing,
            "can_send_emails": crate::mail::can_send_emails(state).await?,
            "otp_required_for_login": auth.user.otp_required_for_login,
        }),
    )
}

/// `GET /settings/profile`.
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The profile page") {
        return Ok(response);
    }
    let user = auth.user.clone();
    render_index(
        &state,
        &session,
        &auth,
        &headers,
        &user,
        Some(&user.email),
        &Errors::new("user"),
        StatusCode::OK,
    )
    .await
}

/// `PATCH /settings/profile/update_contact`: the names and the email.
pub async fn update_contact(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permitted(&params, &["first_name", "last_name", "email"])?;
    let mut user = auth.user.clone();
    let value = |key: &str| attrs.get(key).and_then(Value::as_str);
    // `strip_attributes` also applies to the values that are not assigned.
    user.first_name = strip_attribute(if attrs.contains_key("first_name") {
        value("first_name")
    } else {
        user.first_name.as_deref()
    });
    user.last_name = strip_attribute(if attrs.contains_key("last_name") {
        value("last_name")
    } else {
        user.last_name.as_deref()
    });
    let email = if attrs.contains_key("email") {
        normalize_email(value("email"))
    } else {
        Some(user.email.clone())
    };
    let email_changed = email.as_deref() != Some(auth.user.email.as_str());
    let mut errors = Errors::new("user");
    validate_email(
        &state,
        &mut errors,
        email.as_deref().unwrap_or_default(),
        email_changed,
    )
    .await?;
    if let Some(email) = &email {
        user.email.clone_from(email);
    }
    if !errors.is_empty() {
        if let Some(response) = native_unsupported(&headers, "The profile page") {
            return Ok(response);
        }
        return render_index(
            &state,
            &session,
            &auth,
            &headers,
            &user,
            email.as_deref(),
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    if user.first_name != auth.user.first_name
        || user.last_name != auth.user.last_name
        || email_changed
    {
        users::update_attributes(
            &state.db,
            user.id,
            &UserAttributes {
                first_name: user.first_name.as_deref(),
                last_name: user.last_name.as_deref(),
                email: &user.email,
                role: &user.role,
                archived_at: user.archived_at,
                otp_required_for_login: user.otp_required_for_login,
            },
        )
        .await?;
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(
        state
            .views
            .t(&locale, "contact_information_has_been_update", &[]),
    );
    Ok(redirect_to(&state, &headers, PROFILE_PATH))
}

/// `PATCH /settings/profile/update_password`: Devise's `update_with_password`, then
/// `bypass_sign_in` with the new password.
pub async fn update_password(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let mut attrs = permitted(
        &params,
        &["password", "password_confirmation", "current_password"],
    )?;
    if auth.impersonating() {
        return Ok(api::unprocessable(
            "Changing the password of an impersonated user is not supported yet",
        ));
    }
    let current_password = attrs
        .remove("current_password")
        .and_then(|v| v.as_str().map(str::to_owned));
    let text = |attrs: &Map<String, Value>, key: &str| {
        attrs.get(key).and_then(Value::as_str).map(str::to_owned)
    };
    if text(&attrs, "password").is_none_or(|p| blank_str(&p)) {
        attrs.remove("password");
        if text(&attrs, "password_confirmation").is_none_or(|p| blank_str(&p)) {
            attrs.remove("password_confirmation");
        }
    }
    let password = text(&attrs, "password");
    // `password_confirmation` is only compared when it is not `nil`.
    let confirmation = attrs
        .get("password_confirmation")
        .map(|v| v.as_str().map(str::to_owned));

    let valid_current = match current_password.as_deref().filter(|p| !p.is_empty()) {
        Some(current) => {
            crate::routes::verify_password(current.to_owned(), auth.user.encrypted_password.clone())
                .await?
        }
        None => false,
    };

    // Devise validatable: `password_required?` is true once a password or a confirmation
    // is assigned.
    let mut errors = Errors::new("user");
    let required = password.is_some() || confirmation.as_ref().is_some_and(Option::is_some);
    if required {
        if password.as_deref().is_none_or(blank_str) {
            errors.add("password", "blank");
        }
        if let Some(Some(confirmation)) = &confirmation
            && password.as_deref() != Some(confirmation.as_str())
        {
            errors.add_with(
                "password_confirmation",
                "confirmation",
                vec![(
                    "attribute",
                    state
                        .views
                        .i18n()
                        .translate(
                            &locale::app_locale(&state, Some(&auth), None),
                            "activerecord.attributes.user.password",
                            &[],
                        )
                        .unwrap_or_else(|| "Password".to_owned()),
                )],
            );
        }
    }
    if let Some(password) = &password {
        validate_password_length(&mut errors, password);
    }
    if !crate::validation::valid_email(&auth.user.email) {
        errors.add("email", "invalid");
    }
    if !valid_current {
        let key = if current_password.as_deref().is_none_or(blank_str) {
            "blank"
        } else {
            "invalid"
        };
        errors.add("current_password", key);
    }
    if !errors.is_empty() {
        if let Some(response) = native_unsupported(&headers, "The profile page") {
            return Ok(response);
        }
        let user = auth.user.clone();
        return render_index(
            &state,
            &session,
            &auth,
            &headers,
            &user,
            Some(&user.email),
            &errors,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    if let Some(password) = password {
        let encrypted = crate::routes::hash_password(password).await?;
        users::set_password(&state.db, auth.user.id, &encrypted).await?;
        // `bypass_sign_in`: the session keeps working with the new password.
        session.set_auth_salt(encrypted.get(..30).unwrap_or(&encrypted));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "password_has_been_changed", &[]));
    Ok(redirect_to(&state, &headers, PROFILE_PATH))
}

// -- two-factor setup -------------------------------------------------------------------

/// `otp_provisioning_uri(email, issuer: Docuseal.product_name)`.
fn provisioning_uri(secret: &str, email: &str) -> String {
    Totp::provisioning_uri(secret, email, PRODUCT_NAME)
}

/// `RQRCode::QRCode.new(url).as_svg(viewbox: true, svg_attributes: { class: ... })`
/// without the XML declaration.
fn qr_svg(url: &str) -> Result<String, AppError> {
    let code = crate::qr::QrCode::new(url, crate::qr::Level::H)
        .map_err(|_| AppError::Internal(anyhow::anyhow!("RQRCodeCore::QRCodeRunTimeError")))?;
    Ok(code.as_svg_viewbox_with_attributes(r#"class="md:w-80 md:h-80 my-4 mx-auto""#))
}

/// `set_provision_url`: back home when two-factor is already set up; else the secret
/// (generated and saved when missing) and its provisioning URI.
async fn provision(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
) -> Result<Result<String, Response>, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    if auth.user.otp_required_for_login {
        session.flash_alert(state.views.t(&locale, "2fa_has_been_set_up_already", &[]));
        return Ok(Err(redirect_to(state, headers, "/")));
    }
    let secret = if let Some(secret) = decrypted_secret(state, &auth.user)? {
        secret
    } else {
        let secret = Totp::generate_secret();
        let encrypted = state.secrets.encryptor.encrypt(&secret);
        users::set_otp_secret(&state.db, auth.user.id, &encrypted).await?;
        secret
    };
    Ok(Ok(provisioning_uri(&secret, &auth.user.email)))
}

fn decrypted_secret(state: &AppState, user: &User) -> Result<Option<String>, AppError> {
    match user.otp_secret.as_deref().filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(encrypted) => state
            .secrets
            .encryptor
            .decrypt(encrypted)
            .map(Some)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("decrypting otp_secret: {e}"))),
    }
}

fn mfa_form_vars(url: &str) -> Result<Value, AppError> {
    Ok(json!({ "qr_svg": qr_svg(url)?, "error_message": null }))
}

/// `GET /mfa_setup`: the setup page.
pub async fn mfa_show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let url = match provision(&state, &auth, &session, &headers).await? {
        Ok(url) => url,
        Err(response) => return Ok(response),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    crate::page::Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(mfa_form_vars(&url)?)
        .with(json!({ "robots_noindex": true }))
        .render("mfa_setup/show.html")
}

/// `GET /mfa_setup/new`: the setup modal.
pub async fn mfa_new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The two-factor setup modal") {
        return Ok(response);
    }
    let url = match provision(&state, &auth, &session, &headers).await? {
        Ok(url) => url,
        Err(response) => return Ok(response),
    };
    crate::templates::folders::render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "mfa_setup/new.html",
        mfa_form_vars(&url)?,
    )
}

/// `GET /mfa_setup/edit`: the removal modal.
pub async fn mfa_edit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The two-factor removal modal") {
        return Ok(response);
    }
    crate::templates::folders::render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "mfa_setup/edit.html",
        json!({ "error_message": null }),
    )
}

/// `rescue_from RateLimit::LimitApproached`: back with the alert.
fn too_many_requests(state: &AppState, session: &Session, headers: &HeaderMap) -> Response {
    session.flash_alert("Too many requests");
    redirect_back(state, headers, "/")
}

/// `validate_and_consume_otp!`: whether the code is valid for a timestep after the last
/// consumed one; then the current timestep is stored (`consume_otp!`).
async fn validate_and_consume_otp(
    state: &AppState,
    user: &User,
    code: Option<&str>,
) -> Result<bool, AppError> {
    let Some(code) = code.filter(|c| !blank_str(c)) else {
        return Ok(false);
    };
    let Some(secret) = decrypted_secret(state, user)? else {
        return Ok(false);
    };
    let Some(totp) = Totp::new(&secret) else {
        return Ok(false);
    };
    let now = chrono::Utc::now().timestamp();
    if totp
        .verify(code, now, user.consumed_timestep.map(i64::from))
        .is_none()
    {
        return Ok(false);
    }
    let current = i32::try_from(now / OTP_INTERVAL).unwrap_or(i32::MAX);
    if user.consumed_timestep == Some(current) {
        return Ok(false);
    }
    users::set_consumed_timestep(&state.db, user.id, current).await?;
    Ok(true)
}

/// `POST /mfa_setup`: turns two-factor sign-in on with a valid code.
pub async fn mfa_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if state
        .rate_limit
        .call(
            &format!("mfa-setup-otp-{}", auth.user.id),
            MFA_LIMIT,
            MFA_TTL,
        )
        .is_err()
    {
        return Ok(too_many_requests(&state, &session, &headers));
    }
    let code = params.get("otp_attempt").map(ruby_to_s);
    let locale = locale::app_locale(&state, Some(&auth), None);
    if validate_and_consume_otp(&state, &auth.user, code.as_deref()).await? {
        users::set_otp_required(&state.db, auth.user.id, true).await?;
        session.flash_notice(state.views.t(&locale, "2fa_has_been_configured", &[]));
        return Ok(redirect_to(&state, &headers, PROFILE_PATH));
    }
    let Some(secret) = decrypted_secret(&state, &auth.user)? else {
        return Ok(api::unprocessable(
            "Confirming two-factor authentication before it was set up is not supported yet",
        ));
    };
    let url = provisioning_uri(&secret, &auth.user.email);
    let html = state.views.render(
        "mfa_setup/_form.html",
        json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "qr_svg": qr_svg(&url)?,
            "error_message": state.views.t(&locale, "code_is_invalid", &[]),
        }),
    )?;
    // The partial's `form_for` output, without the trailing newline.
    let mut response = turbo_stream_replace_exact("mfa_form", html.trim());
    *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(response)
}

/// `DELETE /mfa_setup`: turns two-factor sign-in off with a valid code
/// (`valid_for_authentication?`, so a wrong code counts as a failed attempt).
pub async fn mfa_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if state
        .rate_limit
        .call(
            &format!("mfa-setup-otp-{}", auth.user.id),
            MFA_LIMIT,
            MFA_TTL,
        )
        .is_err()
    {
        return Ok(too_many_requests(&state, &session, &headers));
    }
    let code = params.get("otp_attempt").map(ruby_to_s);
    let locale = locale::app_locale(&state, Some(&auth), None);
    let mut user = auth.user.clone();
    if crate::auth::lock_expired(user.locked_at) {
        // `unlock_access!`.
        users::unlock(&state.db, user.id).await?;
        user.locked_at = None;
        user.failed_attempts = 0;
    }
    let valid = validate_and_consume_otp(&state, &user, code.as_deref()).await?;
    if valid && !crate::auth::access_locked(user.locked_at) {
        users::set_otp_required(&state.db, user.id, false).await?;
        session.flash_notice(state.views.t(&locale, "2fa_has_been_removed", &[]));
        return Ok(redirect_to(&state, &headers, PROFILE_PATH));
    }
    if user.locked_at.is_none() && user.failed_attempts + 1 >= crate::auth::MAXIMUM_ATTEMPTS {
        // Locking sends Devise's unlock email, which this app cannot build.
        return Ok(api::unprocessable(
            "Locking the account after failed two-factor codes is not supported yet",
        ));
    }
    users::record_failed_attempt(&state.db, user.id, crate::auth::MAXIMUM_ATTEMPTS).await?;
    let html = state.views.render(
        "mfa_setup/edit.html",
        json!({
            "layout": "layouts/bare.html",
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "error_message": state.views.t(&locale, "code_is_invalid", &[]),
        }),
    )?;
    let mut response = turbo_stream_replace("modal", &format!("  {}", html.trim_start()));
    *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(response)
}

// -- test mode --------------------------------------------------------------------------

/// `POST /testing_account`: switches to the account's testing user (creating the testing
/// account when needed), then back.
pub async fn testing_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let uuid =
        crate::templates::sharing::testing_user_uuid(&state, auth.true_user.account_id).await?;
    session.set_impersonated_user_uuid(Some(uuid));
    Ok(redirect_back(&state, &headers, "/"))
}

/// `DELETE /testing_account`: back to the true user.
pub async fn testing_destroy(
    State(state): State<AppState>,
    RequireAuth(_auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    session.set_impersonated_user_uuid(None);
    Ok(redirect_back(&state, &headers, "/"))
}

// -- SSO and SMS ------------------------------------------------------------------------

/// `GET /settings/sso`: the SAML placeholder of this edition.
pub async fn sso(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The SSO settings page") {
        return Ok(response);
    }
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "sso_settings/index.html",
        json!({}),
    )
}

/// `GET /settings/sms`: the SMS placeholder of this edition.
pub async fn sms(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The SMS settings page") {
        return Ok(response);
    }
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "sms_settings/index.html",
        json!({}),
    )
}
