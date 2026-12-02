//! `TemplatesCloneController` (`/templates/:template_id/clone`, the web clone modal) and
//! `TemplatesRestoreController` (`POST /templates/:template_id/restore`).
//!
//! Not supported yet (422): cloning templates with dynamic documents.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use loco_db::{JsonText, templates};
use loco_domain::ability::Action;
use loco_storage::Attachment;
use serde_json::{Value, json};

use super::{
    builder::redirect_back,
    folders::{hotwire_native, render_modal, turbo_frame_request},
    uploads::authorized_template,
};
use crate::{
    api::{self, Params, templates::blank},
    auth::RequireAuth,
    errors::AppError,
    locale,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    webhooks::{self, EventRecord},
};

fn has_dynamic_documents(schema: &Value) -> bool {
    schema.as_array().into_iter().flatten().any(|item| {
        !matches!(
            item.get("dynamic"),
            None | Some(Value::Null | Value::Bool(false))
        )
    })
}

/// `GET /templates/:template_id/clone/new`: the clone modal.
pub async fn new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let base =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if hotwire_native(&headers) && !turbo_frame_request(&headers) {
        return Ok(api::unprocessable(
            "The clone template modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let name = format!("{} ({})", base.name, state.views.t(&locale, "clone", &[]));
    // `params[:folder_name].presence || @base_template&.folder&.full_name || 'Default'`.
    let folder_name = match params.str("folder_name").filter(|f| !f.trim().is_empty()) {
        Some(name) => name,
        None => templates::find_folder(&state.db, base.folder_id)
            .await?
            .map_or_else(
                || templates::DEFAULT_FOLDER_NAME.to_owned(),
                |f| f.full_name,
            ),
    };
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "templates_clone/new.html",
        json!({ "base_template_id": base.id, "name": name, "folder_name": folder_name }),
    )
}

/// `POST /templates/:template_id/clone`: `Templates::Clone` with the documents
/// (`Templates::CloneAttachments`), `template.created` and the search entry, then the
/// builder.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let original =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if has_dynamic_documents(&original.schema) {
        return Ok(api::unprocessable(
            "Cloning templates with dynamic documents is not supported yet",
        ));
    }
    // `params.dig(:template, :name)`: `dig` on a String raises.
    let name = match params.get("template") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => map
            .get("name")
            .filter(|v| !blank(v))
            .map(crate::api::create::values::ruby_to_s),
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "TypeError: String does not have #dig method"
            )));
        }
    };
    // `true_ability.can?(:manage, Account.find(params[:account_id]))`.
    let mut account_id = auth.account.id;
    let mut author_id = auth.user.id;
    let mut other_account = false;
    if let Some(requested) = params.get("account_id").filter(|v| !blank(v)) {
        let requested = api::params::to_i(&crate::api::create::values::ruby_to_s(requested));
        if !loco_db::users::account_exists(&state.db, requested).await? {
            return Err(AppError::Status(StatusCode::NOT_FOUND));
        }
        if requested == auth.true_user.account_id {
            account_id = requested;
            author_id = auth.true_user.id;
            other_account = requested != auth.account.id;
        }
    }

    let locale = locale::app_locale(&state, Some(&auth), None);
    let default_name = format!(
        "{} ({})",
        original.name,
        state.views.t(&locale, "clone", &[])
    );
    let new_name = name.clone().unwrap_or_else(|| default_name.clone());
    // `Templates::Clone` picks the folder in the current user's account.
    let mut folder_id = match params.str("folder_name").filter(|f| !f.trim().is_empty()) {
        Some(folder_name) => {
            templates::find_or_create_folder_by_name(
                &state.db,
                auth.account.id,
                auth.user.id,
                &folder_name,
            )
            .await?
        }
        None if auth.account.id == original.account_id => original.folder_id,
        None => templates::default_folder(&state.db, auth.account.id).await?,
    };
    if other_account {
        folder_id = templates::default_folder(&state.db, account_id).await?;
    }

    let mut submitters = original.submitters.0.clone();
    let mut fields = original.fields.0.clone();
    let mut schema = original.schema.0.clone();
    let mut preferences = original.preferences.0.clone();
    api::templates::renew_uuids(&mut submitters, &mut fields, &mut schema, &mut preferences);
    if name.is_some()
        && schema.as_array().is_some_and(|s| s.len() == 1)
        && original.schema.pointer("/0/name").and_then(Value::as_str)
            == Some(original.name.as_str())
        && new_name != default_name
    {
        schema[0]["name"] = Value::String(new_name.clone());
    }

    let originals =
        Attachment::with_blobs_for_records(&state.db, "Template", &[original.id], "documents")
            .await?;
    let previews = Attachment::with_blobs_for_records(
        &state.db,
        "ActiveStorage::Attachment",
        &originals.iter().map(|(a, _)| a.id).collect::<Vec<_>>(),
        "preview_images",
    )
    .await?;

    let mut tx = state.db.begin().await?;
    // `@template.save`, then `CloneAttachments` renews the document uuids and saves again.
    let template = templates::insert(
        &mut *tx,
        &templates::NewTemplate {
            // `strip_attributes`.
            name: crate::api::create::strip(Some(new_name)).unwrap_or_default(),
            slug: loco_rails_compat::base58(14),
            schema: JsonText(schema.clone()),
            fields: JsonText(fields.clone()),
            submitters: JsonText(submitters),
            author_id,
            account_id,
            source: "native".into(),
            folder_id,
            external_id: None,
            preferences: JsonText(preferences),
            shared_link: original.shared_link,
            variables_schema: original.variables_schema.clone(),
        },
    )
    .await?;
    templates::copy_accesses(&mut *tx, original.id, template.id).await?;
    tx.commit().await?;
    // `CloneAttachments` saves again, so `updated_at` moves past `created_at`.
    let mut tx = state.db.begin().await?;
    let replacements = api::templates::renew_attachment_uuids(&mut schema, &mut fields, None);
    if !replacements.is_empty() {
        templates::update_schema_and_fields(
            &mut *tx,
            template.id,
            &JsonText(schema),
            &JsonText(fields),
        )
        .await?;
    }
    for (attachment, _) in &originals {
        let Some((_, new_uuid)) = replacements.iter().find(|(old, _)| *old == attachment.uuid)
        else {
            continue;
        };
        let copy = Attachment::create_for_blob(
            &mut *tx,
            "Template",
            template.id,
            "documents",
            attachment.blob_id,
            new_uuid,
        )
        .await?;
        for (preview, _) in previews
            .iter()
            .filter(|(p, _)| p.record_id == attachment.id)
        {
            Attachment::create_for_blob(
                &mut *tx,
                "ActiveStorage::Attachment",
                copy.id,
                "preview_images",
                preview.blob_id,
                &uuid::Uuid::new_v4().to_string(),
            )
            .await?;
        }
    }
    tx.commit().await?;

    crate::search::reindex_later(&state, "Template", &[template.id]).await;
    webhooks::enqueue(
        &state,
        "template.created",
        &[EventRecord {
            id: template.id,
            account_id: template.account_id,
        }],
    )
    .await;
    if template.account_id == auth.account.id {
        return Ok(redirect_to(
            &state,
            &headers,
            &format!("/templates/{}/edit", template.id),
        ));
    }
    session.flash_notice(state.views.t(&locale, "template_has_been_cloned", &[]));
    Ok(redirect_back(&state, &headers, "/"))
}

/// `POST /templates/:template_id/restore`: unarchives the template, enqueues
/// `template.updated`, then the template page.
pub async fn restore(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Response, AppError> {
    let template = match authorized_template(
        &state,
        &auth,
        &session,
        &headers,
        &template_id,
        &[Action::Destroy],
    )
    .await?
    {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    templates::unarchive(&state.db, template.id).await?;
    webhooks::enqueue(
        &state,
        "template.updated",
        &[EventRecord {
            id: template.id,
            account_id: template.account_id,
        }],
    )
    .await;
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "template_has_been_unarchived", &[]));
    Ok(redirect_to(
        &state,
        &headers,
        &format!("/templates/{}", template.id),
    ))
}
