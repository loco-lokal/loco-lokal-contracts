//! `ApiSettingsController` (`/settings/api`), `RevealAccessTokenController`
//! (`/settings/reveal_access_token`) and `TestingApiSettingsController`
//! (`/testing_api_settings`).

use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::{users, webhooks as db};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::{configs::access_denied, native_unsupported, render};
use crate::{
    api::{Params, create::values::ruby_to_s},
    auth::{Auth, RequireAuth},
    errors::AppError,
    highlight, locale,
    session::Session,
    state::AppState,
    templates::{builder::redirect_back, folders::render_modal, settings::turbo_stream_replace},
};

/// `AccessToken::TOKEN_LENGTH`.
const TOKEN_LENGTH: usize = 43;

/// `user.access_token`: the user's token, created (`build_access_token.tap(&:save!)`)
/// when there is none. Returns the row id and the plain token.
pub(crate) async fn access_token(
    state: &AppState,
    user_id: i64,
) -> Result<(i64, String), AppError> {
    if let Some(row) = users::find_access_token(&state.db, user_id).await? {
        let token = state.secrets.encryptor.decrypt(&row.token)?;
        return Ok((row.id, token));
    }
    let token = loco_rails_compat::base58(TOKEN_LENGTH);
    let id = users::insert_access_token(
        &state.db,
        user_id,
        &state.secrets.encryptor.encrypt(&token),
        &hex::encode(Sha256::digest(token.as_bytes())),
    )
    .await?;
    Ok((id, token))
}

/// `token.sub(token[5..], '*' * token[5..].size)`.
fn obscure(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 5 {
        return token.to_owned();
    }
    let rest: String = chars[5..].iter().collect();
    token.replacen(&rest, &"*".repeat(chars.len() - 5), 1)
}

/// ERB's `<%= %>` escaping inside `capture`.
fn h(text: &str) -> String {
    loco_views::assets::escape_attr(text)
}

/// The three request samples of the page, with `HighlightCode.call(text, 'Shell')`.
async fn samples(state: &AppState, auth: &Auth, locale: &str) -> Result<Value, AppError> {
    let base = state.default_url();
    let template = db::last_template(&state.db, auth.account.id).await?;
    let template_id = template.as_ref().map_or(1, |(id, _)| *id);
    let role = match &template {
        None => "First Party".to_owned(),
        Some((_, submitters)) => {
            let submitters: Value = serde_json::from_str(submitters).unwrap_or(Value::Null);
            match submitters.get(0) {
                // `nil['name']`.
                None => {
                    return Err(AppError::Internal(anyhow::anyhow!(
                        "undefined method '[]' for nil (template without parties)"
                    )));
                }
                Some(party) => ruby_to_s(party.get("name").unwrap_or(&Value::Null)),
            }
        }
    };
    let email = &auth.user.email;
    let test = h(&email.replacen('@', "+test@", 1));
    let test2 = h(&email.replacen('@', "+test2@", 1));
    let role = h(&role);
    let multiple = format!(
        "curl --location '{base}/api/submissions' \\
       --header 'X-Auth-Token: API_TOKEN' \\
       --data-raw '{{
         \"template_id\": {template_id},
         \"submitters\": [
           {{
             \"name\": \"John Doe\",
             \"role\": \"{role}\",
             \"email\": \"{test}\",
             \"values\": {{
               \"Form Text Field Name\": \"Default Value\"
             }}
           }},
           {{ \"role\": \"Second Submitter\", \"email\": \"{test2}\" }}
         ]
       }}'"
    );
    let single = format!(
        "curl --location '{base}/api/submissions/emails' \\
       --header 'X-Auth-Token: API_TOKEN' \\
       --data-raw '{{
           \"template_id\": {template_id},
           \"emails\":  \"{test}, {test2}\"
       }}'"
    );
    let details = format!(
        "curl '{base}/api/templates/{template_id}' \\
       --header 'X-Auth-Token: API_TOKEN'"
    );
    let t = |key: &str| state.views.t(locale, key, &[]);
    Ok(json!([
        {
            "title": t("request_signature_multiple_submitters_with_default_values"),
            "method": "POST", "badge": "badge-warning", "path": "/api/submissions",
            "html": highlight::shell(&multiple), "text": multiple,
        },
        {
            "title": t("request_signature_single_submitter"),
            "method": "POST", "badge": "badge-warning", "path": "/api/submissions/emails",
            "html": highlight::shell(&single), "text": single,
        },
        {
            "title": t("template_details"),
            "method": "GET", "badge": "badge-info", "path": "/api/templates/:id",
            "html": highlight::shell(&details), "text": details,
        },
    ]))
}

/// `GET /settings/api`.
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The API settings page") {
        return Ok(response);
    }
    let (_, token) = access_token(&state, auth.user.id).await?;
    let locale = locale::app_locale(&state, Some(&auth), None);
    let samples = samples(&state, &auth, &locale).await?;
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "api_settings/index.html",
        json!({
            "token": token,
            "obscured_token": obscure(&token),
            "samples": samples,
        }),
    )
}

/// `POST /settings/api`: a new token, then back.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (id, _) = access_token(&state, auth.user.id).await?;
    let token = loco_rails_compat::base58(TOKEN_LENGTH);
    users::update_access_token(
        &state.db,
        id,
        &state.secrets.encryptor.encrypt(&token),
        &hex::encode(Sha256::digest(token.as_bytes())),
    )
    .await?;
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "api_token_has_been_updated", &[]));
    Ok(redirect_back(&state, &headers, "/settings/api"))
}

/// `GET /settings/reveal_access_token`: the password modal.
pub async fn reveal_show(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The reveal API key modal") {
        return Ok(response);
    }
    access_token(&state, auth.user.id).await?;
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "reveal_access_token/show.html",
        json!({ "error_message": null }),
    )
}

/// `turbo_stream.replace(:modal, template: 'reveal_access_token/show', locals:)` with 422.
fn reveal_error(
    state: &AppState,
    session: &Session,
    locale: &str,
    message: &str,
) -> Result<Response, AppError> {
    let html = state.views.render(
        "reveal_access_token/show.html",
        json!({
            "layout": "layouts/bare.html",
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "error_message": message,
        }),
    )?;
    let mut response = turbo_stream_replace("modal", &format!("  {}", html.trim_start()));
    *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(response)
}

/// `POST /settings/reveal_access_token`: the token for the right password (at most four
/// tries a minute per user).
pub async fn reveal_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    params: Params,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(&state, Some(&auth), None);
    if state
        .rate_limit
        .call(
            &format!("rate-limit:reveal_access_token:{}", auth.user.id),
            4,
            Duration::from_secs(60),
        )
        .is_err()
    {
        let message = state.views.t(&locale, "too_many_attempts", &[]);
        return reveal_error(&state, &session, &locale, &message);
    }
    let (_, token) = access_token(&state, auth.user.id).await?;
    let password = match params.get("password") {
        Some(Value::String(password)) => Some(password.clone()),
        _ => None,
    };
    let valid = match password {
        Some(password) if !password.is_empty() => {
            crate::routes::verify_password(password, auth.user.encrypted_password.clone()).await?
        }
        _ => false,
    };
    if !valid {
        let message = state.views.t(&locale, "wrong_password", &[]);
        return reveal_error(&state, &session, &locale, &message);
    }
    let html = state.views.render(
        "reveal_access_token/_access_token.html",
        json!({ "locale": locale, "token": token }),
    )?;
    Ok(turbo_stream_replace("access_token_container", &html))
}

/// `GET /testing_api_settings`: the test mode modal with the token and the first webhook.
pub async fn testing(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if !auth.account.testing {
        return Ok(access_denied(&state, &session, &headers));
    }
    if let Some(response) = native_unsupported(&headers, "The test mode modal") {
        return Ok(response);
    }
    let (_, token) = access_token(&state, auth.user.id).await?;
    let webhook = match db::first_account_url(&state.db, auth.account.id).await? {
        Some(row) => json!({
            "id": row.id,
            "url": state.secrets.encryptor.decrypt(&row.url)?,
        }),
        None => json!({ "id": null }),
    };
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "testing_api_settings/index.html",
        json!({ "token": token, "webhook": webhook }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obscures_all_but_five_characters() {
        assert_eq!(obscure("abcdefgh"), "abcde***");
        assert_eq!(obscure("abc"), "abc");
    }
}
