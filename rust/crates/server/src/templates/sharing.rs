//! Sharing a template: `TemplatesShareLinkController` (`/templates/:template_id/share_link`),
//! `TemplatesShareLinkQrController` (the printable QR code of the share link) and
//! `TemplateSharingsTestingController` (sharing with the test-mode account).

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};
use chrono::Utc;
use loco_db::{templates, users};
use loco_domain::ability::Action;
use serde_json::{Map, Value, json};

use super::{
    builder::head_ok,
    folders::{hotwire_native, turbo_frame_request},
    uploads::authorized_template,
};
use crate::{
    api::{self, Params, templates::blank},
    auth::RequireAuth,
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    signing::actions::{redirect_to, request_origin},
    state::AppState,
};

/// The `px` values the QR page converts with `page_cqw`.
const QR_PAGE_PX: &[u32] = &[8, 10, 11, 20, 22, 24, 32, 36, 48, 50, 72, 80, 480];

/// Ruby truthiness.
fn truthy(value: Option<&Value>) -> bool {
    !matches!(value, None | Some(Value::Null | Value::Bool(false)))
}

/// `ActiveModel::Type::Boolean#cast`: `None` for blank values.
fn cast_boolean(value: &Value) -> Option<bool> {
    const FALSE_VALUES: &[&str] = &["0", "f", "F", "false", "FALSE", "off", "OFF"];
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(!FALSE_VALUES.contains(&s.as_str())),
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        _ => Some(true),
    }
}

fn start_form_url(state: &AppState, slug: &str) -> String {
    format!("{}/d/{slug}", state.default_url())
}

/// `GET /templates/:template_id/share_link`: the share link modal (`plain` layout).
pub async fn show(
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
    if hotwire_native(&headers) {
        return Ok(api::unprocessable(
            "The share link modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let preferences = &template.preferences.0;
    let submitters: Vec<Value> = template.submitters.as_array().cloned().unwrap_or_default();
    let undefined = crate::signing::start_form::undefined_submitters(&submitters).len();
    let link_form_fields = match preferences.get("link_form_fields") {
        None => json!(["email"]),
        Some(Value::Array(fields)) => Value::Array(fields.clone()),
        // `nil.include?` raises.
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'include?' for link_form_fields"
            )));
        }
    };
    let can_update = api::templates::can(&state, &auth, &template, Action::Update).await?;
    let recipients = super::settings::recipients(&state, &auth, &locale, &template).await?;
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "frame": turbo_frame_request(&headers),
            "template": {
                "id": template.id,
                "start_form_url": start_form_url(&state, &template.slug),
                "shared_link": template.shared_link,
                "variables_schema": template.variables_schema.as_ref().is_some_and(|v| !blank(&v.0)),
                "require_2fa": truthy(preferences.get("require_email_2fa"))
                    || truthy(preferences.get("require_phone_2fa")),
                "require_2fa_true": preferences.get("require_email_2fa") == Some(&Value::Bool(true))
                    || preferences.get("require_phone_2fa") == Some(&Value::Bool(true)),
                "link_form_fields": link_form_fields,
                "shared_link_2fa": preferences.get("shared_link_2fa") == Some(&Value::Bool(true)),
            },
            "can_update": can_update,
            "can_email": crate::mail::can_send_emails(&state).await?,
            "multiple_submitters": submitters.len() > 1,
            "enough_defined_submitters": undefined < 2,
            "recipients": recipients,
        }))
        .render("templates_share_link/show.html")
}

/// `redirect_to params[:redir]`: a path on this host, or a URL on it
/// (`raise_on_open_redirects` rejects other hosts).
fn redirect_to_redir(
    state: &AppState,
    headers: &HeaderMap,
    redir: &str,
) -> Result<Response, AppError> {
    if redir.starts_with('/') && !redir.starts_with("//") {
        return Ok(redirect_to(state, headers, redir));
    }
    let origin = request_origin(state, headers);
    let host = |url: &str| {
        url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    };
    if host(redir).is_some() && host(redir) == host(&origin) {
        return Ok(crate::request::found(redir));
    }
    Err(AppError::Internal(anyhow::anyhow!(
        "ActionController::Redirecting::UnsafeRedirectError: Unsafe redirect to {redir:?}"
    )))
}

/// `POST /templates/:template_id/share_link`: turns the share link on or off, then
/// `head :ok` or a redirect to `redir`.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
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
    // `params.require(:template).permit(:shared_link)`.
    let attrs = match params.get("template") {
        Some(value) if !blank(value) => value,
        _ => return Err(AppError::Status(StatusCode::BAD_REQUEST)),
    };
    let Some(attrs) = attrs.as_object() else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of String"
        )));
    };
    match attrs.get("shared_link") {
        None | Some(Value::Array(_) | Value::Object(_)) => {}
        Some(value) => {
            let Some(shared_link) = cast_boolean(value) else {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "PG::NotNullViolation: null value in column \"shared_link\""
                )));
            };
            templates::set_shared_link(&state.db, template.id, shared_link).await?;
        }
    }
    match params.get("redir").filter(|v| !blank(v)) {
        Some(redir) => redirect_to_redir(
            &state,
            &headers,
            &crate::api::create::values::ruby_to_s(redir),
        ),
        None => Ok(head_ok()),
    }
}

/// `page_cqw.call(px)` for each `px` the page uses.
fn page_cqw(page_width_css: f64) -> Map<String, Value> {
    QR_PAGE_PX
        .iter()
        .map(|px| {
            (
                px.to_string(),
                Value::String(format!("{:.6}cqw", f64::from(*px) / page_width_css * 100.0)),
            )
        })
        .collect()
}

/// `GET /templates/:template_id/share_link_qr`: the printable QR code of the share link
/// (without a layout), or the "disabled" page in the `plain` layout.
pub async fn qr(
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
    let locale = locale::app_locale(&state, Some(&auth), None);
    if !template.shared_link {
        let can_update = api::templates::can(&state, &auth, &template, Action::Update).await?;
        return Page::new(&state, &session, locale)
            .auth(Some(&auth))
            .with(json!({
                "robots_noindex": true,
                "template_id": template.id,
                "can_update": can_update,
            }))
            .render("templates_share_link_qr/disabled.html");
    }
    let letter = crate::l10n::uses_us_letter(&auth.account.timezone);
    let (page_size, page_width, width_css, height_css) = if letter {
        ("Letter", "8.5in", 8.5 * 96.0, 11.0 * 96.0)
    } else {
        ("A4", "210mm", 210.0 * 96.0 / 25.4, 297.0 * 96.0 / 25.4)
    };
    let html = state.views.render(
        "templates_share_link_qr/show.html",
        json!({
            "locale": locale,
            "product_name": crate::page::PRODUCT_NAME,
            "template_name": template.name,
            "page_size": page_size,
            "page_width": page_width,
            "aspect_ratio": format!("{width_css:.6} / {height_css:.6}"),
            "cqw": page_cqw(width_css),
            "qr_svg": crate::qr::svg_level_m(&start_form_url(&state, &template.slug)),
            "native": hotwire_native(&headers),
            "csp_nonce": crate::signing::pages::csp_nonce(),
        }),
    )?;
    Ok(Html(html).into_response())
}

/// `Accounts.generate_unique_test_email`.
async fn unique_test_email(state: &AppState, original: &str) -> Result<String, AppError> {
    let with = |suffix: &str| original.replacen('@', &format!("+test{suffix}@"), 1);
    let base = with("");
    if !users::email_exists(&state.db, &base).await? {
        return Ok(base);
    }
    for i in 1..=3 {
        let email = with(&i.to_string());
        if !users::email_exists(&state.db, &email).await? {
            return Ok(email);
        }
    }
    Ok(with(&Utc::now().timestamp().to_string()))
}

/// `Accounts.find_or_create_testing_user(account).account`: the account's testing
/// account, created with its admin user when missing.
async fn testing_account_id(state: &AppState, account_id: i64) -> Result<i64, AppError> {
    if let Some(id) = users::testing_admin_account_id(&state.db, account_id).await? {
        return Ok(id);
    }
    Ok(create_testing_user(state, account_id).await?.0)
}

/// `Accounts.find_or_create_testing_user(account)`: the uuid of the testing user.
pub(crate) async fn testing_user_uuid(
    state: &AppState,
    account_id: i64,
) -> Result<String, AppError> {
    if let Some(uuid) = users::testing_admin_uuid(&state.db, account_id).await? {
        return Ok(uuid);
    }
    Ok(create_testing_user(state, account_id).await?.1)
}

/// Creates the testing account (a copy of the account) with its admin user. Returns the
/// account's id and the user's uuid.
async fn create_testing_user(state: &AppState, account_id: i64) -> Result<(i64, String), AppError> {
    let Some(original_email) = users::first_user_email(&state.db, account_id).await? else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'email' for nil"
        )));
    };
    let email = unique_test_email(state, &original_email).await?;
    let password = crate::routes::hash_password(hex::encode(rand::random::<[u8; 16]>())).await?;
    let mut tx = state.db.begin().await?;
    let id = users::insert_testing_account(&mut tx, account_id).await?;
    let user = users::insert(
        &mut *tx,
        users::NewUser {
            account_id: id,
            first_name: "Testing",
            last_name: "Environment",
            email: &email,
            encrypted_password: &password,
        },
    )
    .await?;
    tx.commit().await?;
    Ok((id, user.uuid))
}

/// `POST /template_sharings_testing`: shares the template with the test-mode account
/// (`value=1`) or stops sharing it, then `head :ok`.
pub async fn testing(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    // `load_and_authorize_resource :template, parent: true` reads `params[:template_id]`.
    // Without it the template is `nil`, and `TemplateSharing.new(template: nil)` is denied.
    let Some(template_id) = params
        .get("template_id")
        .filter(|v| !v.is_null())
        .map(crate::api::create::values::ruby_to_s)
    else {
        return Ok(access_denied(&state, &session, &headers));
    };
    let template =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if !auth.ability().can_template_sharing(template.account_id) {
        return Ok(access_denied(&state, &session, &headers));
    }
    // `can?(:manage, :tenants_test)` is false in this edition: the true user's account.
    let testing_id = testing_account_id(&state, auth.true_user.account_id).await?;
    if params.str("value").as_deref() == Some("1") {
        templates::insert_sharing(&state.db, template.id, testing_id, "manage").await?;
    } else {
        templates::delete_sharing(&state.db, template.id, testing_id).await?;
    }
    Ok(head_ok())
}

fn access_denied(state: &AppState, session: &Session, headers: &HeaderMap) -> Response {
    session.flash_alert("You are not authorized to access this page.");
    redirect_to(state, headers, "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casts_booleans_like_active_model() {
        assert_eq!(cast_boolean(&json!("true")), Some(true));
        assert_eq!(cast_boolean(&json!("false")), Some(false));
        assert_eq!(cast_boolean(&json!("0")), Some(false));
        assert_eq!(cast_boolean(&json!("yes")), Some(true));
        assert_eq!(cast_boolean(&json!("")), None);
        assert_eq!(cast_boolean(&json!(0)), Some(false));
    }

    #[test]
    fn formats_page_widths_like_ruby() {
        let cqw = page_cqw(210.0 * 96.0 / 25.4);
        assert_eq!(cqw["72"], "9.071429cqw");
        assert_eq!(cqw["480"], "60.476190cqw");
    }
}
