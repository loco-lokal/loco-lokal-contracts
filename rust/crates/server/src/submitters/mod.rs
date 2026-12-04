//! The signed-in submitter endpoints: `SubmittersController` (edit/update in [`edit`]),
//! `SubmittersSendEmailController`, `SubmittersResubmitController` and
//! `SubmittersAutocompleteController`.

pub mod edit;

use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
};
use chrono::{Months, Utc};
use loco_db::{
    JsonText, search,
    submissions::{self, NewSubmission, NewSubmitter, Submitter},
};
use loco_storage::Attachment;
use serde_json::{Map, Value, json};

use crate::{
    api::{self, Params, create::values::blank},
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    submissions::access_denied,
    templates::builder::redirect_back,
};

/// Paths under `/submitters/:id` use `{key}`, the name `/submitters/{key}/download`
/// (`signing::downloads`) gives that segment.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/submitters/{key}/edit", get(edit::edit))
        .route(
            "/submitters/{key}",
            axum::routing::put(edit::update).patch(edit::update),
        )
        .route("/submitters/{key}/send_email", post(send_email))
        .route(
            "/submitters_resubmit/{id}",
            axum::routing::put(resubmit).patch(resubmit),
        )
        .route("/submitters_autocomplete", get(autocomplete))
}

/// `load_and_authorize_resource :submitter`: `Submitter.find` (404 when missing) and
/// `can :manage, Submitter, account_id:`.
pub(crate) async fn authorized_submitter(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    id: &str,
) -> Result<Result<Submitter, Response>, AppError> {
    let Some(submitter) = submissions::find_submitter(&state.db, api::params::to_i(id)).await?
    else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_account_record(submitter.account_id) {
        return Ok(Err(access_denied(state, session, headers)));
    }
    Ok(Ok(submitter))
}

/// `POST /submitters/:submitter_id/send_email`: the invitation email again, then back.
pub async fn send_email(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, AppError> {
    let submitter = match authorized_submitter(&state, &auth, &session, &headers, &key).await? {
        Ok(submitter) => submitter,
        Err(response) => return Ok(response),
    };
    crate::mail::invitation_later(&state, submitter.id).await;
    submissions::mark_sent(&state.db, submitter.id).await?;
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "email_has_been_sent", &[]));
    Ok(redirect_back(
        &state,
        &headers,
        &format!("/submissions/{}", submitter.submission_id),
    ))
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `PUT /submitters_resubmit/:id`: a new submission with the same parties, the
/// signed-in party's values (but signatures, stamps, `{{date}}` defaults and formulas)
/// and the same documents; then its signing form. Only for the party's own user, within
/// a month of completing.
pub async fn resubmit(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let submitter = match authorized_submitter(&state, &auth, &session, &headers, &id).await? {
        Ok(submitter) => submitter,
        Err(response) => return Ok(response),
    };
    let form_path = format!("/s/{}", submitter.slug);
    if submitter.email.as_deref() != Some(auth.user.email.as_str()) {
        return Ok(redirect_to(&state, &headers, &form_path));
    }
    let month_ago = (Utc::now().naive_utc())
        .checked_sub_months(Months::new(1))
        .unwrap_or_default();
    if submitter.completed_at.is_none_or(|at| at < month_ago) {
        return Ok(redirect_to(&state, &headers, &form_path));
    }

    let original = submissions::find(&state.db, submitter.submission_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("submission {} missing", submitter.submission_id))?;
    let parties = submissions::submitters_for(&state.db, &[original.id]).await?;
    let attachments =
        Attachment::with_blobs_for_records(&state.db, "Submitter", &[submitter.id], "attachments")
            .await?;
    let documents =
        Attachment::for_record(&state.db, "Submission", original.id, "documents").await?;

    // `assign_submitter_values`: `template_fields.each` (nil raises).
    let template_fields = original
        .template_fields
        .as_ref()
        .and_then(|f| f.0.as_array().cloned())
        .ok_or_else(|| anyhow::anyhow!("undefined method 'each' for nil"))?;
    let mut values = Map::new();
    let mut copied: Vec<(String, i64)> = Vec::new();
    for field in &template_fields {
        if str_of(field, "submitter_uuid") != Some(submitter.uuid.as_str())
            || str_of(field, "default_value") == Some("{{date}}")
            || matches!(str_of(field, "type"), Some("stamp" | "signature"))
            || !blank(field.pointer("/preferences/formula"))
        {
            continue;
        }
        let Some(uuid) = str_of(field, "uuid") else {
            continue;
        };
        let Some(value) = submitter.values.0.get(uuid).filter(|v| !blank(Some(v))) else {
            continue;
        };
        if matches!(str_of(field, "type"), Some("image" | "file" | "initials")) {
            let items = match value {
                Value::Array(items) => items.clone(),
                other => vec![other.clone()],
            };
            for item in items {
                if let Some((attachment, _)) = attachments
                    .iter()
                    .find(|(a, _)| Some(a.uuid.as_str()) == item.as_str())
                {
                    copied.push((attachment.uuid.clone(), attachment.blob_id));
                }
            }
        }
        values.insert(uuid.to_owned(), value.clone());
    }

    let mut tx = state.db.begin().await?;
    let submission = submissions::insert(
        &mut *tx,
        &NewSubmission {
            template_id: original.template_id,
            created_by_user_id: Some(auth.user.id),
            account_id: original.account_id,
            slug: loco_rails_compat::base58(14),
            source: "link".to_owned(),
            submitters_order: "preserved".to_owned(),
            name: original.name.clone(),
            preferences: original.preferences.clone(),
            variables: None,
            expire_at: None,
            template_fields: original.template_fields.clone(),
            template_schema: original.template_schema.clone(),
            template_submitters: original.template_submitters.clone(),
            variables_schema: None,
        },
    )
    .await?;
    let mut new_slug = None;
    for party in &parties {
        let own = party.uuid == submitter.uuid && new_slug.is_none();
        let created = submissions::insert_submitter(
            &mut *tx,
            &NewSubmitter {
                submission_id: submission.id,
                template_id: submission.template_id,
                account_id: party.account_id,
                uuid: party.uuid.clone(),
                slug: loco_rails_compat::base58(14),
                email: party.email.clone(),
                phone: party.phone.clone(),
                name: party.name.clone(),
                external_id: None,
                values: JsonText(Value::Object(if party.uuid == submitter.uuid {
                    values.clone()
                } else {
                    Map::new()
                })),
                metadata: party.metadata.clone(),
                preferences: party.preferences.clone(),
                sent_at: None,
                completed_at: None,
            },
        )
        .await?;
        if party.uuid == submitter.uuid {
            for (uuid, blob_id) in &copied {
                Attachment::create_for_blob(
                    &mut *tx,
                    "Submitter",
                    created.id,
                    "attachments",
                    *blob_id,
                    uuid,
                )
                .await?;
            }
        }
        if own {
            new_slug = Some(created.slug);
        }
    }
    for document in &documents {
        Attachment::create_for_blob(
            &mut *tx,
            "Submission",
            submission.id,
            "documents",
            document.blob_id,
            &document.uuid,
        )
        .await?;
    }
    tx.commit().await?;
    let new_slug = new_slug.ok_or_else(|| anyhow::anyhow!("undefined method 'slug' for nil"))?;
    Ok(redirect_to(&state, &headers, &format!("/s/{new_slug}")))
}

/// `ActiveRecord::Base.sanitize_sql_like`.
fn sanitize_sql_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `GET /submitters_autocomplete?field=&q=`: the account's contacts as
/// `[{ email:, phone:, name: }]`.
pub async fn autocomplete(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    params: Params,
) -> Result<Response, AppError> {
    let field = params
        .str("field")
        .filter(|f| matches!(f.as_str(), "email" | "phone" | "name"));
    let q = params.get("q").filter(|v| !v.is_null());
    let account_id = auth.account.id;
    let fulltext = search::enabled(&state.db).await?;
    let scope = match (&field, q) {
        (Some(field), Some(q)) => {
            // `params[:q]` must be a String (`delete` / `downcase` on other values raise).
            let Some(q) = q.as_str() else {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "undefined method for a non-String q"
                )));
            };
            if fulltext {
                match search::submitter_field_ids(&state.db, account_id, q, field).await? {
                    Some(ids) => search::SubmitterScope::Ids(ids),
                    None => search::SubmitterScope::Nothing,
                }
            } else {
                search::SubmitterScope::Prefix(format!("{}%", sanitize_sql_like(&q.to_lowercase())))
            }
        }
        // `nil.delete` / `nil.downcase`.
        (Some(_), None) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method for nil q"
            )));
        }
        (None, q) => match q.filter(|v| !blank(Some(v))) {
            None => search::SubmitterScope::All,
            Some(q) => {
                let Some(q) = q.as_str() else {
                    return Err(AppError::Internal(anyhow::anyhow!(
                        "undefined method for a non-String q"
                    )));
                };
                if fulltext {
                    search::SubmitterScope::Fulltext(q.to_owned())
                } else {
                    search::SubmitterScope::Contains(format!(
                        "%{}%",
                        sanitize_sql_like(&q.to_lowercase())
                    ))
                }
            }
        },
    };
    let rows = search::submitter_contacts(&state.db, account_id, field.as_deref(), scope).await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(email, phone, name)| json!({ "email": email, "phone": phone, "name": name }))
        .collect();
    Ok(api::ok(&Value::Array(list)))
}
