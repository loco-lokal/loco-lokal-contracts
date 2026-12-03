//! `DashboardController` (`/`: the signed-out landing page, the forced two-factor setup
//! redirect, then the template or submission list), `TemplatesDashboardController`,
//! `SubmissionsDashboardController`, `SubmissionsFiltersController`, `SearchController`
//! and `PwaController` (`/manifest.json`).

pub mod filters;
pub mod search;
pub mod submissions;
pub mod templates;

use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue, Uri, header},
    response::{IntoResponse, Response},
};

use crate::{
    api::Params, auth::MaybeAuth, errors::AppError, locale, page::Page, session::Session,
    state::AppState,
};

/// `Docuseal.version`: `.version` in the app root, else the first line of
/// `public/version`.
fn version(state: &AppState) -> Option<String> {
    let root = &state.config.app_root;
    if let Ok(text) = std::fs::read_to_string(root.join(".version")) {
        return Some(text.trim().to_owned());
    }
    std::fs::read_to_string(root.join("public/version"))
        .ok()
        .map(|text| text.lines().next().unwrap_or_default().trim().to_owned())
}

/// `GET /` (and `/dashboard`).
pub async fn index(
    State(state): State<AppState>,
    session: Session,
    MaybeAuth(auth): MaybeAuth,
    headers: HeaderMap,
    uri: Uri,
    params: Params,
) -> Result<Response, AppError> {
    let Some(auth) = auth else {
        // `maybe_redirect_to_setup`, then `maybe_render_landing`.
        if !loco_db::users::any_exist(&state.db).await? {
            return Ok(crate::request::found("/setup"));
        }
        let signed_count = loco_db::dashboard::signed_submissions_count(&state.db).await?;
        return Page::new(&state, &session, locale::DEFAULT_LOCALE)
            .with(serde_json::json!({
                "robots_noindex": uri.path() != "/",
                "version": version(&state).filter(|v| !v.is_empty()),
                "signed_count": signed_count,
            }))
            .render("pages/landing.html");
    };

    // `maybe_redirect_mfa_setup`.
    if !auth.user.otp_required_for_login
        && loco_db::templates::account_config_has_value(
            &state.db,
            auth.account.id,
            "force_mfa",
            "true",
        )
        .await?
    {
        let locale = locale::app_locale(&state, Some(&auth), None);
        session.flash_notice(state.views.t(&locale, "setup_2fa_to_continue", &[]));
        return Ok(crate::signing::actions::redirect_to(
            &state,
            &headers,
            "/mfa_setup",
        ));
    }

    if crate::cookies::raw(&headers, "dashboard_view").as_deref() == Some("submissions") {
        submissions::render(&state, &auth, &session, &headers, &params, "/", uri.path()).await
    } else {
        templates::render(&state, &auth, &session, &headers, &params, "/", uri.path()).await
    }
}

/// `GET /manifest`: only `manifest.json.erb` exists, so requests that do not accept JSON
/// (no `Accept` header, or HTML) fail with Rails' failsafe 500.
pub async fn manifest(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let accepts_json = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|accept| {
            accept
                .split(',')
                .map(|item| item.split(';').next().unwrap_or_default().trim())
                .next()
                .is_some_and(|first| first == "*/*" || first == "application/json")
        });
    if !accepts_json {
        return Ok(crate::errors::failsafe());
    }
    manifest_json(State(state)).await
}

/// `GET /manifest.json` (`PwaController`, `pwa/manifest.json.erb`).
pub async fn manifest_json(State(state): State<AppState>) -> Result<Response, AppError> {
    let body = state.views.render(
        "pwa/manifest.json.html",
        serde_json::json!({ "locale": locale::DEFAULT_LOCALE }),
    )?;
    let mut response = format!("{body}\n").into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    Ok(response)
}
