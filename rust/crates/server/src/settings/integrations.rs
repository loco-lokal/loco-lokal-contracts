//! `EmailSmtpSettingsController` (`/settings/email`, with `SettingsMailer`),
//! `StorageSettingsController` (`/settings/storage`), `SearchEntriesReindexController`
//! (with `ReindexAllSearchEntriesJob`), `TimestampServerController` (`/timestamp_server`)
//! and `VerifyPdfSignatureController` (`/verify_pdf_signature`).

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::settings::{self as db, ConfigRow};
use loco_jobs::EnqueueOptions;
use loco_mailer::Email;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use super::{configs::require_hash, native_unsupported, render};
use crate::{
    api::{
        self, Params,
        create::values::ruby_to_s,
        params::{FormParams, UploadedFile},
        permit::{Rule, permit_map},
        templates::blank,
        tools::{SigningTime, Verified, trusted_keys, verify_pdf},
    },
    auth::{Auth, RequireAuth},
    errors::AppError,
    l10n, locale,
    session::Session,
    signing::actions::redirect_to,
    state::{AppState, EMAIL_SMTP_KEY, FILES_STORAGE_KEY},
    templates::{builder::redirect_back, settings::turbo_stream_replace},
};

/// `EncryptedConfig::TIMESTAMP_SERVER_URL_KEY`.
const TIMESTAMP_SERVER_URL_KEY: &str = "timestamp_server_url";

const VALUE_RULES: &[(&str, Rule)] = &[("value", Rule::AnyHash)];

fn t(state: &AppState, auth: &Auth, key: &str) -> String {
    let locale = locale::app_locale(state, Some(auth), None);
    state.views.t(&locale, key, &[])
}

fn decrypt(state: &AppState, row: &ConfigRow) -> Result<Value, AppError> {
    Ok(serde_json::from_str(&state.secrets.encryptor.decrypt(&row.value)?).unwrap_or(Value::Null))
}

/// `@encrypted_config.update(value:)`: inserts the row, or writes it when the value changes.
async fn save(
    state: &AppState,
    account_id: i64,
    row: Option<&ConfigRow>,
    key: &str,
    value: &Value,
) -> Result<(), AppError> {
    let encrypted = state.secrets.encryptor.encrypt(&api::rails_json(value));
    match row {
        None => {
            db::insert_encrypted_config(&state.db, account_id, key, &encrypted).await?;
        }
        Some(row) => {
            if decrypt(state, row)? != *value {
                db::update_encrypted_config(&state.db, row.id, &encrypted).await?;
            }
        }
    }
    Ok(())
}

/// `Hash#compact_blank!`.
fn compact_blank(map: &mut Map<String, Value>) {
    map.retain(|_, v| !blank(v));
}

/// `params.require(:encrypted_config).permit(value: {})` and `e[:value].compact_blank!`,
/// as the Ruby error a failure raises.
fn permitted_value(params: &Params) -> Result<Map<String, Value>, String> {
    let attrs = match params.get("encrypted_config") {
        Some(Value::Object(map)) if !map.is_empty() => permit_map(map, VALUE_RULES),
        Some(value) if !blank(value) => {
            return Err(format!(
                "undefined method 'permit' for an instance of {}",
                if value.is_array() { "Array" } else { "String" }
            ));
        }
        _ => {
            return Err(
                "param is missing or the value is empty or invalid: encrypted_config".to_owned(),
            );
        }
    };
    match attrs.get("value") {
        Some(Value::Object(map)) => {
            let mut map = map.clone();
            compact_blank(&mut map);
            Ok(map)
        }
        _ => Err("undefined method 'compact_blank!' for nil".to_owned()),
    }
}

// -- email ----------------------------------------------------------------------------------

async fn render_email(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    status: StatusCode,
) -> Result<Response, AppError> {
    let row = db::find_encrypted_config(&state.db, auth.account.id, EMAIL_SMTP_KEY).await?;
    let value = match &row {
        Some(row) => decrypt(state, row)?,
        None => Value::Null,
    };
    let get = |key: &str| value.get(key).filter(|v| !v.is_null()).map(ruby_to_s);
    let authentication = value
        .get("authentication")
        .map_or_else(|| "plain".to_owned(), ruby_to_s);
    render(
        state,
        session,
        auth,
        status,
        "email_smtp_settings/index.html",
        json!({
            "config_id": row.as_ref().map(|r| r.id),
            "host": get("host"),
            "port": get("port"),
            "username": get("username"),
            "password_present": value.get("password").is_some_and(|v| !blank(v)),
            "domain": get("domain"),
            "authentication": authentication,
            "security": get("security").filter(|s| !s.trim().is_empty()),
            "from_email": get("from_email"),
        }),
    )
}

/// `GET /settings/email`.
pub async fn email_index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The email settings page") {
        return Ok(response);
    }
    render_email(&state, &session, &auth, StatusCode::OK).await
}

/// `POST /settings/email`: saves the SMTP settings and sends `SettingsMailer
/// #smtp_successful_setup` through them.
pub async fn email_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let value = match permitted_value(&params) {
        Ok(value) => value,
        Err(message) => {
            // `flash[:alert] = e.message` and `render :index`: on this page and the next.
            session.flash_alert(message.clone());
            session.flash_now_alert(message);
            return render_email(&state, &session, &auth, StatusCode::UNPROCESSABLE_ENTITY).await;
        }
    };
    let row = db::find_encrypted_config(&state.db, auth.account.id, EMAIL_SMTP_KEY).await?;
    let value = Value::Object(value);
    save(
        &state,
        auth.account.id,
        row.as_ref(),
        EMAIL_SMTP_KEY,
        &value,
    )
    .await?;
    state.reload_mailer().await?;

    let to = value
        .get("from_email")
        .map_or_else(|| auth.user.email.clone(), ruby_to_s);
    let locale = locale::app_locale(&state, Some(&auth), None);
    let html = crate::mail::apply_direction(state.views.render(
        "settings_mailer/smtp_successful_setup.html",
        json!({ "locale": locale, "product_name": crate::page::PRODUCT_NAME }),
    )?);
    let email = Email {
        from: Some(to.clone()),
        to: vec![to],
        subject: "SMTP has been configured".to_owned(),
        html,
        headers: vec![(
            "X-Message-Uuid".to_owned(),
            uuid::Uuid::new_v4().to_string(),
        )],
        ..Email::default()
    };
    if let Err(err) = state.mailer.deliver(&email).await {
        tracing::warn!(%err, "SMTP settings email failed");
        return Ok(api::unprocessable(
            "Showing SMTP delivery errors is not supported yet",
        ));
    }
    session.flash_notice(t(&state, &auth, "changes_have_been_saved"));
    Ok(redirect_to(&state, &headers, "/settings/email"))
}

/// `DELETE /settings/email/:id`: removes the account's SMTP settings.
pub async fn email_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(row) = db::find_encrypted_config(&state.db, auth.account.id, EMAIL_SMTP_KEY).await?
    {
        db::delete_encrypted_config(&state.db, row.id).await?;
        state.reload_mailer().await?;
    }
    session.flash_notice(t(&state, &auth, "smtp_settings_have_been_reset"));
    Ok(redirect_to(&state, &headers, "/settings/email"))
}

// -- storage --------------------------------------------------------------------------------

/// `GET /settings/storage`.
pub async fn storage_index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The storage settings page") {
        return Ok(response);
    }
    let row = db::find_encrypted_config(&state.db, auth.account.id, FILES_STORAGE_KEY).await?;
    let value = match &row {
        Some(row) => decrypt(&state, row)?,
        None => json!({ "service": "disk" }),
    };
    let service = value.get("service").map(ruby_to_s);
    let configs = value.get("configs").cloned().unwrap_or(Value::Null);
    let get = |key: &str| configs.get(key).filter(|v| !v.is_null()).map(ruby_to_s);
    let present = |key: &str| configs.get(key).is_some_and(|v| !blank(v));
    render(
        &state,
        &session,
        &auth,
        StatusCode::OK,
        "storage_settings/index.html",
        json!({
            "config_id": row.as_ref().map(|r| r.id),
            "service": service,
            "configs": {
                "access_key_id": get("access_key_id"),
                "secret_access_key": present("secret_access_key"),
                "region": get("region"),
                "bucket": get("bucket"),
                "endpoint": get("endpoint"),
                "project": get("project"),
                "credentials": present("credentials"),
                "storage_account_name": get("storage_account_name"),
                "container": get("container"),
                "storage_access_key": present("storage_access_key"),
            },
        }),
    )
}

/// `POST /settings/storage`: saves the storage settings and loads them.
pub async fn storage_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permit_map(require_hash(&params, "encrypted_config")?, VALUE_RULES);
    let Some(Value::Object(value)) = attrs.get("value") else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'compact_blank!' for nil"
        )));
    };
    let mut value = value.clone();
    compact_blank(&mut value);
    match value.get_mut("configs") {
        None => {}
        Some(Value::Object(configs)) => compact_blank(configs),
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'compact_blank!' for an instance of String"
            )));
        }
    }
    let row = db::find_encrypted_config(&state.db, auth.account.id, FILES_STORAGE_KEY).await?;
    save(
        &state,
        auth.account.id,
        row.as_ref(),
        FILES_STORAGE_KEY,
        &Value::Object(value),
    )
    .await?;
    state.reload_storage().await?;
    session.flash_notice(t(&state, &auth, "changes_have_been_saved"));
    Ok(redirect_to(&state, &headers, "/settings/storage"))
}

// -- search index ---------------------------------------------------------------------------

/// `POST /settings/search_entries_reindex`: rebuilds the search index in the background and
/// turns full-text search on.
pub async fn reindex(
    State(state): State<AppState>,
    RequireAuth(_auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    loco_jobs::enqueue(
        &state.db,
        &crate::search::ReindexAllSearchEntries::default(),
        EnqueueOptions::default(),
    )
    .await?;
    let first = loco_db::settings::first_account_id(&state.db).await?;
    if let Some(first) = first {
        let row = db::find_account_config(&state.db, first, "fulltext_search").await?;
        match row {
            None => {
                db::insert_account_config(&state.db, first, "fulltext_search", "true").await?;
            }
            Some(row) if row.value != "true" => {
                db::update_account_config(&state.db, row.id, "fulltext_search", "true").await?;
            }
            Some(_) => {}
        }
    }
    session.flash_notice(format!(
        "Started building search index. Visit {}/jobs/busy to check progress.",
        state.default_url()
    ));
    Ok(redirect_back(&state, &headers, "/settings/account"))
}

// -- timestamp server -----------------------------------------------------------------------

/// The DER `TimeStampReq` of `OpenSSL::Timestamp::Request` with SHA-256 of `"test"`
/// (version 1, the message imprint, and `certReq`, which Ruby sets by default).
fn timestamp_request() -> Vec<u8> {
    let digest = Sha256::digest(b"test");
    let mut imprint = vec![
        0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00,
        0x04, 0x20,
    ];
    imprint.extend_from_slice(&digest);
    let mut body = vec![0x02, 0x01, 0x01, 0x30, 0x31];
    body.extend_from_slice(&imprint);
    // `certReq TRUE`.
    body.extend_from_slice(&[0x01, 0x01, 0xff]);
    let mut out = vec![0x30, u8::try_from(body.len()).unwrap_or(0)];
    out.extend_from_slice(&body);
    out
}

/// `test_timeserver_url`: `Ok(true)` when the server answers 200 with a body.
async fn test_timeserver(state: &AppState, url: &url::Url) -> Result<bool, AppError> {
    let mut endpoint = url.clone();
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    let _ = endpoint.set_username("");
    let _ = endpoint.set_password(None);
    let mut request = state
        .http
        .post(endpoint.as_str())
        .timeout(std::time::Duration::from_secs(60))
        .header("content-type", "application/timestamp-query")
        .body(timestamp_request());
    // Faraday's basic auth takes `uri.user` and `uri.password` as written in the URL.
    if let Some(password) = url.password().filter(|p| !p.is_empty()) {
        request = request.basic_auth(url.username(), Some(password));
    }
    let response = request
        .send()
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Faraday::ConnectionFailed: {e}")))?;
    let ok = response.status().as_u16() == 200;
    let body = response.bytes().await.unwrap_or_default();
    Ok(ok && !body.iter().all(u8::is_ascii_whitespace))
}

/// `POST /timestamp_server`: saves the timestamp server after a test request, or removes
/// it for a blank URL.
pub async fn timestamp_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = permit_map(
        require_hash(&params, "encrypted_config")?,
        &[("value", Rule::Scalar)],
    );
    let row =
        db::find_encrypted_config(&state.db, auth.account.id, TIMESTAMP_SERVER_URL_KEY).await?;
    let value = match attrs.get("value") {
        Some(value) => value.clone(),
        None => match &row {
            Some(row) => decrypt(&state, row)?,
            None => Value::Null,
        },
    };
    let fallback = "/settings/notifications";
    if blank(&value) {
        if let Some(row) = &row {
            db::delete_encrypted_config(&state.db, row.id).await?;
        }
        session.flash_notice(t(&state, &auth, "changes_have_been_saved"));
        return Ok(redirect_back(&state, &headers, fallback));
    }
    let text = ruby_to_s(&value);
    let Some(url) = url::Url::parse(text.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
    else {
        return Ok(api::unprocessable(
            "Timestamp server URLs other than http(s) URLs with a host are not supported yet",
        ));
    };
    if !test_timeserver(&state, &url).await? {
        session.flash_alert(t(&state, &auth, "invalid_timeserver"));
        return Ok(redirect_back(&state, &headers, fallback));
    }
    save(
        &state,
        auth.account.id,
        row.as_ref(),
        TIMESTAMP_SERVER_URL_KEY,
        &value,
    )
    .await?;
    session.flash_notice(t(&state, &auth, "changes_have_been_saved"));
    Ok(redirect_back(&state, &headers, fallback))
}

// -- signature verification -----------------------------------------------------------------

/// `POST /verify_pdf_signature`: the signatures of the uploaded PDFs, as a turbo stream
/// that replaces `#result`.
pub async fn verify(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    form: FormParams,
) -> Result<Response, AppError> {
    // `params[:files].map`: the uploads of `files[]`; text values fail on `open`.
    let files: Vec<&UploadedFile> = form
        .files
        .iter()
        .filter(|(name, _)| name == "files[]")
        .map(|(_, file)| file)
        .collect();
    if files.is_empty() || form.params.get("files").is_some_and(|v| !v.is_null()) {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method for params[:files]"
        )));
    }
    let keys = match trusted_keys(&state, auth.account.id).await? {
        Ok(keys) => keys,
        Err(err) => return Ok(api::unprocessable(err.to_string())),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let t = |key: &str| state.views.t(&locale, key, &[]);
    let mut results = Vec::new();
    for file in files {
        match verify_pdf(&file.data, &keys, &t).await? {
            Verified::Malformed => {
                return Ok(turbo_stream_replace_raw(
                    "result",
                    &format!("<div id=\"result\">{}</div>", t("invalid_pdf")),
                ));
            }
            Verified::Unsupported(err) => return Ok(api::unprocessable(err.to_string())),
            Verified::Signatures(signatures) => {
                let count = signatures.len();
                let signatures: Vec<Value> = signatures
                    .into_iter()
                    .map(|s| {
                        json!({
                            "messages": s.messages.iter().map(|(text, status)| json!({ "text": text, "status": status })).collect::<Vec<_>>(),
                            "reason": s.reason,
                            "time": s.signing_time.map(|time| l10n::time(
                                &state,
                                &auth.account.locale,
                                SigningTime::utc(time),
                                &auth.account.timezone,
                                "long",
                            )),
                            "common_name": s.common_name,
                            "type": s.sub_filter,
                        })
                    })
                    .collect();
                results.push(json!({
                    "filename": file.filename,
                    "count": count,
                    "signatures": signatures,
                }));
            }
        }
    }
    let html = state.views.render(
        "verify_pdf_signature/_result.html",
        json!({ "locale": locale, "files": results }),
    )?;
    Ok(turbo_stream_replace("result", &html))
}

/// `turbo_stream.replace(target, html:)`.
fn turbo_stream_replace_raw(target: &str, html: &str) -> Response {
    crate::templates::settings::turbo_stream_replace_exact(target, html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_timestamp_request() {
        let der = timestamp_request();
        assert_eq!(der.len(), 59);
        assert_eq!(&der[..7], &[0x30, 0x39, 0x02, 0x01, 0x01, 0x30, 0x31]);
        assert_eq!(&der[56..], &[0x01, 0x01, 0xff]);
    }
}
