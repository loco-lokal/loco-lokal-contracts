//! Route handlers, grouped like the Rails controllers they port.

pub mod passwords;
pub mod sessions;
pub mod setup;

use axum::{
    Router,
    routing::{get, post},
};

use crate::state::AppState;

/// Language options under the sign-in and password forms (`devise/shared/_links`):
/// the available locales except `en` and the regional ones.
pub(crate) fn lang_options(state: &AppState, locale: &str) -> Vec<serde_json::Value> {
    const EXCLUDED: &[&str] = &["en", "pt-PT", "de-DE", "fr-FR", "it-IT", "es-ES", "nl-NL"];
    loco_views::i18n::AVAILABLE_LOCALES
        .iter()
        .filter(|code| !EXCLUDED.contains(code))
        .map(|code| {
            serde_json::json!({
                "code": code,
                "label": state.views.t(locale, &format!("language_{code}"), &[]),
            })
        })
        .collect()
}

/// Hashes a password off the async runtime (bcrypt is deliberately slow).
pub(crate) async fn hash_password(password: String) -> anyhow::Result<String> {
    Ok(
        tokio::task::spawn_blocking(move || loco_rails_compat::password::hash(&password, None))
            .await??,
    )
}

pub(crate) async fn verify_password(password: String, encrypted: String) -> anyhow::Result<bool> {
    Ok(tokio::task::spawn_blocking(move || {
        loco_rails_compat::password::verify(&password, &encrypted, None)
    })
    .await?)
}

/// `ErrorsController::ENTERPRISE_PATHS`: unrouted requests to these paths answer 404
/// with a message instead of the plain error.
pub(crate) const ENTERPRISE_PATHS: &[&str] = &[
    "/submissions/html",
    "/api/submissions/html",
    "/templates/html",
    "/api/templates/html",
    "/submissions/pdf",
    "/api/submissions/pdf",
    "/templates/pdf",
    "/api/templates/pdf",
    "/templates/doc",
    "/api/templates/doc",
    "/templates/docx",
    "/api/templates/docx",
];

/// POST to the enterprise paths (the other methods route to `show`, `update` and
/// `destroy` with these ids).
fn enterprise_routes() -> Router<AppState> {
    ENTERPRISE_PATHS.iter().fold(Router::new(), |router, path| {
        router.route(path, post(enterprise_feature))
    })
}

async fn enterprise_feature() -> axum::response::Response {
    crate::api::render(
        axum::http::StatusCode::NOT_FOUND,
        &serde_json::json!({
            "status": 404,
            "message": "This feature is not available in this edition",
        }),
    )
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(crate::dashboard::index))
        .route("/dashboard", get(crate::dashboard::index))
        .route(
            "/templates",
            post(crate::templates::builder::create).get(crate::dashboard::templates::index),
        )
        .route("/submissions", get(crate::dashboard::submissions::index))
        .route(
            "/submissions_filters/{name}",
            get(crate::dashboard::filters::show),
        )
        .route("/search", get(crate::dashboard::search::index))
        .route("/manifest", get(crate::dashboard::manifest))
        .route("/manifest.json", get(crate::dashboard::manifest_json))
        .route("/setup", get(setup::index).post(setup::create))
        .route("/sign_in", get(sessions::new).post(sessions::create))
        .route("/sign_out", axum::routing::delete(sessions::destroy))
        .route("/password/new", get(passwords::new))
        .route(
            "/password",
            post(passwords::create)
                .put(passwords::update)
                .patch(passwords::update),
        )
        .route("/password/edit", get(passwords::edit))
        .route(
            "/invitation",
            get(passwords::edit_invitation)
                .put(passwords::update_invitation)
                .patch(passwords::update_invitation),
        )
        .route("/templates_upload", post(crate::templates::uploads::create))
        .route(
            "/templates_upload/new",
            get(crate::templates::uploads::new_from_url),
        )
        .route(
            "/templates/{template_id}/documents",
            get(crate::templates::documents::index)
                .post(crate::templates::uploads::create_documents),
        )
        .route(
            "/templates/{template_id}/documents_modify",
            post(crate::templates::modify::create),
        )
        .route(
            "/templates/{template_id}/documents_crop",
            get(crate::templates::documents::crop_corners).post(crate::templates::documents::crop),
        )
        .route(
            "/templates/{template_id}/clone_and_replace",
            post(crate::templates::clone_replace::create),
        )
        .route(
            "/templates/{template_id}/detect_fields",
            post(crate::templates::detect_fields::create),
        )
        .route("/templates/new", get(crate::templates::builder::new))
        .route(
            "/templates/{id}",
            axum::routing::put(crate::templates::builder::update)
                .patch(crate::templates::builder::update)
                .delete(crate::templates::builder::destroy),
        )
        .route("/templates/{id}/edit", get(crate::templates::builder::edit))
        .route(
            "/templates/{id}/recipients",
            post(crate::templates::builder::recipients),
        )
        .route(
            "/templates/{id}/form",
            get(crate::templates::builder::form_preview),
        )
        .route(
            "/templates/{template_id}/preferences",
            get(crate::templates::settings::show)
                .post(crate::templates::settings::create)
                .delete(crate::templates::settings::destroy),
        )
        .route(
            "/templates/{template_id}/code_modal",
            get(crate::templates::settings::code_modal),
        )
        .route(
            "/templates/{template_id}/prefillable_fields",
            post(crate::templates::settings::prefillable_create),
        )
        .route(
            "/templates/{template_id}/versions",
            get(crate::templates::versions::index).post(crate::templates::versions::create),
        )
        .route(
            "/templates/{template_id}/versions/{id}",
            get(crate::templates::versions::show),
        )
        .route(
            "/templates/{template_id}/folder",
            axum::routing::put(crate::templates::folders::update_template_folder)
                .patch(crate::templates::folders::update_template_folder),
        )
        .route(
            "/templates/{template_id}/folder/edit",
            get(crate::templates::folders::edit_template_folder),
        )
        .route(
            "/folders/{id}",
            get(crate::templates::listings::folder)
                .put(crate::templates::folders::update)
                .patch(crate::templates::folders::update),
        )
        .route("/folders/{id}/edit", get(crate::templates::folders::edit))
        .route(
            "/templates/archived",
            get(crate::templates::listings::archived),
        )
        .route("/templates/shared", get(crate::templates::listings::shared))
        .route(
            "/templates/{template_id}/archived",
            get(crate::templates::listings::archived_submissions),
        )
        .route(
            "/template_folders_autocomplete",
            get(crate::templates::folders::autocomplete),
        )
        .route(
            "/template_sharings_testing",
            post(crate::templates::sharing::testing),
        )
        .route(
            "/templates/{template_id}/share_link",
            get(crate::templates::sharing::show).post(crate::templates::sharing::create),
        )
        .route(
            "/templates/{template_id}/share_link_qr",
            get(crate::templates::sharing::qr),
        )
        .route(
            "/templates/{template_id}/restore",
            post(crate::templates::clone::restore),
        )
        .route(
            "/templates/{template_id}/clone",
            post(crate::templates::clone::create),
        )
        .route(
            "/templates/{template_id}/clone/new",
            get(crate::templates::clone::new),
        )
        .merge(enterprise_routes())
        .merge(crate::api::router())
        .route("/file/{signed_uuid}/{*filename}", get(crate::files::show))
        .route(
            "/blobs_proxy/{signed_uuid}/{*filename}",
            get(crate::files::show),
        )
        .route("/disk/{encoded_key}/{*filename}", get(crate::disk::show))
        .route(
            "/preview/{signed_key}/{id}",
            get(crate::template_preview::page_image),
        )
        .route(
            "/templates/{template_id}/preview",
            get(crate::template_preview::show),
        )
        .route(
            "/templates/{template_id}/documents_page_objects",
            get(crate::template_preview::page_objects),
        )
        .merge(crate::signing::router())
}
