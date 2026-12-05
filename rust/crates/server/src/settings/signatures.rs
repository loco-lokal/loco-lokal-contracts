//! `UserSignaturesController` (`/user_signature`) and `UserInitialsController`
//! (`/user_initials`): the user's saved signature and initials (a `user_configs` row with
//! the uuid of an attachment of the user).

use axum::{extract::State, http::HeaderMap, response::Response};
use loco_db::settings as db;
use loco_storage::Attachment;
use serde_json::{Value, json};

use super::{configs::save_user_config, native_unsupported};
use crate::{
    api::params::FormParams,
    auth::{Auth, RequireAuth},
    errors::AppError,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::folders::render_modal,
};

/// What differs between the two controllers.
struct Kind {
    /// `UserConfig::SIGNATURE_KEY` / `INITIALS_KEY`, also the attachment name.
    key: &'static str,
    path: &'static str,
    title: &'static str,
    upload_title: &'static str,
    saved: &'static str,
    unable: &'static str,
    removed: &'static str,
    page: &'static str,
}

const SIGNATURE: Kind = Kind {
    key: "signature",
    path: "/user_signature",
    title: "update_signature",
    upload_title: "upload_signature",
    saved: "signature_has_been_saved",
    unable: "unable_to_save_signature",
    removed: "signature_has_been_removed",
    page: "The signature modal",
};

const INITIALS: Kind = Kind {
    key: "initials",
    path: "/user_initials",
    title: "update_initials",
    upload_title: "upload_initials",
    saved: "initials_has_been_saved",
    unable: "unable_to_save_initials",
    removed: "initials_has_been_removed",
    page: "The initials modal",
};

/// `settings_profile_index_path`.
const PROFILE_PATH: &str = "/settings/profile";

async fn edit(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    kind: &Kind,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(headers, kind.page) {
        return Ok(response);
    }
    let locale = crate::locale::app_locale(state, Some(auth), None);
    let row = db::find_user_config(&state.db, auth.user.id, kind.key).await?;
    render_modal(
        state,
        session,
        auth,
        headers,
        "user_signatures/edit.html",
        json!({
            "modal_title": state.views.t(&locale, kind.title, &[]),
            "upload_title": state.views.t(&locale, kind.upload_title, &[]),
            "path": kind.path,
            "config_id": row.map(|r| r.id),
        }),
    )
}

async fn update(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    form: &FormParams,
    kind: &Kind,
) -> Result<Response, AppError> {
    let locale = crate::locale::app_locale(state, Some(auth), None);
    let Some(file) = form.file("file") else {
        return match form.params.get("file") {
            Some(value) if !crate::api::templates::blank(value) => Err(AppError::Internal(
                anyhow::anyhow!("undefined method 'original_filename' for a String"),
            )),
            _ => {
                session.flash_notice(state.views.t(&locale, kind.unable, &[]));
                Ok(redirect_to(state, headers, PROFILE_PATH))
            }
        };
    };
    if let Some(extension) = crate::files::dangerous_extension(&file.filename) {
        return Err(AppError::Internal(anyhow::anyhow!(
            "Submitters::MaliciousFileExtension: File type '.{extension}' is not allowed."
        )));
    }
    let row = db::find_user_config(&state.db, auth.user.id, kind.key).await?;
    // `ActiveStorage::AnalyzeJob` marks the blob analyzed (there are no analyzers).
    let mut blob = state
        .storage
        .create_and_upload(
            &state.db,
            file.data.clone(),
            &file.filename,
            Some(&file.content_type),
            json!({ "identified": true, "analyzed": true }),
        )
        .await?;
    blob.ensure_uuid(&state.db).await?;
    let attachment = Attachment::create(&state.db, "User", auth.user.id, kind.key, &blob).await?;
    // `touch_attachment_records`.
    db::touch_user(&state.db, auth.user.id).await?;
    save_user_config(
        state,
        auth.user.id,
        row.as_ref(),
        kind.key,
        &Value::String(attachment.uuid.clone()),
    )
    .await?;
    session.flash_notice(state.views.t(&locale, kind.saved, &[]));
    Ok(redirect_to(state, headers, PROFILE_PATH))
}

async fn destroy(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    kind: &Kind,
) -> Result<Response, AppError> {
    if let Some(row) = db::find_user_config(&state.db, auth.user.id, kind.key).await? {
        db::delete_user_config(&state.db, row.id).await?;
    }
    let locale = crate::locale::app_locale(state, Some(auth), None);
    session.flash_notice(state.views.t(&locale, kind.removed, &[]));
    Ok(redirect_to(state, headers, PROFILE_PATH))
}

/// `GET /user_signature/edit`.
pub async fn signature_edit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    edit(&state, &auth, &session, &headers, &SIGNATURE).await
}

/// `PUT /user_signature`: saves an uploaded or drawn signature.
pub async fn signature_update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    form: FormParams,
) -> Result<Response, AppError> {
    update(&state, &auth, &session, &headers, &form, &SIGNATURE).await
}

/// `DELETE /user_signature`.
pub async fn signature_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    destroy(&state, &auth, &session, &headers, &SIGNATURE).await
}

/// `GET /user_initials/edit`.
pub async fn initials_edit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    edit(&state, &auth, &session, &headers, &INITIALS).await
}

/// `PUT /user_initials`: saves uploaded or drawn initials.
pub async fn initials_update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    form: FormParams,
) -> Result<Response, AppError> {
    update(&state, &auth, &session, &headers, &form, &INITIALS).await
}

/// `DELETE /user_initials`.
pub async fn initials_destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    destroy(&state, &auth, &session, &headers, &INITIALS).await
}
