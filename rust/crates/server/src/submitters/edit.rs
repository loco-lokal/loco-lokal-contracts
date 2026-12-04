//! `SubmittersController#edit` (the edit recipient modal) and `#update`.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::Utc;
use loco_db::{
    JsonText, signing,
    submissions::{self, Submission, Submitter},
    templates::{self, Template},
};
use serde_json::{Map, Value, json};

use super::authorized_submitter;
use crate::{
    api::{
        self, Params,
        create::values::{blank, ruby_to_s},
    },
    auth::RequireAuth,
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    state::AppState,
    templates::{
        builder::redirect_back,
        folders::{hotwire_native, turbo_frame_request},
        settings::{email_config, email_variables},
    },
};

const INVITATION_EMAIL_KEY: &str = "submitter_invitation_email";
const VIEW_INVITATION_EMAIL_KEY: &str = "submitter_view_invitation_email";

fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// `value.presence`, as a string.
fn presence(value: &Value) -> Option<String> {
    (!blank(Some(value))).then(|| ruby_to_s(value))
}

/// `nil.to_s`/`value.to_s` for a value rendered into an attribute; `None` for `nil`
/// (the attribute is left out).
fn attr(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| ruby_to_s(value))
}

/// The submission and its template (`@submitter.submission`, `@submitter.template`).
async fn submission_and_template(
    state: &AppState,
    submitter: &Submitter,
) -> Result<(Submission, Option<Template>), AppError> {
    let submission = submissions::find(&state.db, submitter.submission_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("submission {} missing", submitter.submission_id))?;
    // `has_one :template, through: :submission`.
    let template = match submission.template_id {
        Some(id) => templates::find(&state.db, id).await?,
        None => None,
    };
    Ok((submission, template))
}

/// `submission.template_fields || template.fields` (`nil.fields` raises).
fn fields_of(submission: &Submission, template: Option<&Template>) -> Result<Value, AppError> {
    match (&submission.template_fields, template) {
        (Some(fields), _) => Ok(fields.0.clone()),
        (None, Some(template)) => Ok(template.fields.0.clone()),
        (None, None) => Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'fields' for nil"
        ))),
    }
}

/// `GET /submitters/:id/edit`: `submitters/edit` in the `plain` layout.
pub async fn edit(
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
    if hotwire_native(&headers) {
        return Ok(api::unprocessable(
            "The edit recipient modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let (submission, template) = submission_and_template(&state, &submitter).await?;

    let email_message = match presence(get(&submitter.preferences.0, "email_message_uuid")) {
        Some(uuid) => {
            submissions::find_email_message(&state.db, submitter.account_id, &uuid).await?
        }
        None => None,
    };

    // `(submission.template_submitters || template.submitters).pluck('uuid')` minus the
    // `submitter_uuid`s of the fields.
    let template_submitters = match (&submission.template_submitters, &template) {
        (Some(s), _) => s.0.clone(),
        (None, Some(t)) => t.submitters.0.clone(),
        (None, None) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method 'submitters' for nil"
            )));
        }
    };
    let fields = fields_of(&submission, template.as_ref())?;
    let field_submitters: Vec<&Value> = fields
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| get(f, "submitter_uuid"))
        .collect();
    let is_viewer = template_submitters
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| get(s, "uuid"))
        .filter(|uuid| !field_submitters.contains(uuid))
        .any(|uuid| uuid.as_str() == Some(submitter.uuid.as_str()));

    let config = email_config(&state, auth.account.id, &locale, INVITATION_EMAIL_KEY).await?;
    let view_config =
        email_config(&state, auth.account.id, &locale, VIEW_INVITATION_EMAIL_KEY).await?;
    let prefs = template
        .as_ref()
        .map_or(Value::Null, |t| t.preferences.0.clone());
    // `preferences['submitters'].to_a.index_by { |e| e['uuid'] }[uuid]`: the last match.
    let recipient = prefs
        .get("submitters")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .rev()
                .find(|e| get(e, "uuid").as_str() == Some(submitter.uuid.as_str()))
        })
        .cloned()
        .unwrap_or(Value::Null);
    let config_body = if get(&config, "body_type").as_str() == Some("html") {
        presence(get(&config, "html_body"))
    } else {
        None
    }
    .map_or_else(|| get(&config, "body").clone(), Value::String);

    let (message_subject, message_body) = match email_message {
        Some((subject, body)) => (
            Some(subject).filter(|s| !s.trim().is_empty()),
            Some(crate::mail::normalized_body(&state, submitter.account_id, body).await?)
                .filter(|b| !b.trim().is_empty()),
        ),
        None => (None, None),
    };
    let subject = message_subject
        .or_else(|| {
            is_viewer
                .then(|| presence(get(&prefs, "invitation_view_email_subject")))
                .flatten()
        })
        .or_else(|| presence(get(&recipient, "request_email_subject")))
        .or_else(|| {
            if is_viewer {
                attr(get(&view_config, "subject"))
            } else {
                presence(get(&prefs, "request_email_subject"))
                    .or_else(|| attr(get(&config, "subject")))
            }
        });
    let body = message_body
        .or_else(|| {
            is_viewer
                .then(|| presence(get(&prefs, "invitation_view_email_body")))
                .flatten()
        })
        .or_else(|| presence(get(&recipient, "request_email_body")))
        .or_else(|| {
            if is_viewer {
                attr(get(&view_config, "body"))
            } else {
                presence(get(&prefs, "request_email_body")).or_else(|| attr(&config_body))
            }
        });

    let message_field_id = format!("message_field_{}", hex::encode(rand::random::<[u8; 3]>()));
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(json!({
            "layout": "layouts/plain.html",
            "robots_noindex": true,
            "frame": turbo_frame_request(&headers),
            "submitter_id": submitter.id,
            "name": submitter.name,
            "email": submitter.email,
            "phone": submitter.phone,
            "resend": submitter.sent_at.is_some(),
            "can_send_emails": crate::mail::can_send_emails(&state).await?,
            "send_email_uuid": uuid::Uuid::new_v4().to_string(),
            "toggle_uuid": uuid::Uuid::new_v4().to_string(),
            "message_field_id": message_field_id,
            "message_field_ids": api::rails_json(&json!([message_field_id])),
            "subject": subject,
            "body": body.unwrap_or_default(),
            "body_variables": email_variables(INVITATION_EMAIL_KEY),
        }))
        .render("submitters/edit.html")
}

/// `params.require(:submitter).permit(:email, :name, :phone).transform_values(&:strip)`.
/// `Err` for a missing or blank `submitter` (`ActionController::ParameterMissing`).
fn submitter_params(params: &Params) -> Result<Vec<(&'static str, String)>, AppError> {
    let missing = || AppError::Status(StatusCode::BAD_REQUEST);
    let attrs = match params.get("submitter") {
        Some(Value::Object(map)) if !map.is_empty() => map,
        _ => return Err(missing()),
    };
    let mut permitted = Vec::new();
    for key in ["email", "name", "phone"] {
        match attrs.get(key) {
            Some(Value::String(s)) => permitted.push((key, s.trim().to_owned())),
            // Numbers and booleans are permitted scalars, and `strip` raises on them.
            Some(Value::Number(_) | Value::Bool(_)) => {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "undefined method 'strip' for a non-string submitter[{key}]"
                )));
            }
            // `nil.strip` raises too; arrays and hashes are not permitted.
            Some(Value::Null) => {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "undefined method 'strip' for nil"
                )));
            }
            _ => {}
        }
    }
    Ok(permitted)
}

/// `PUT`/`PATCH /submitters/:id`: the recipient's name, email and phone (a changed
/// recipient gets a new link, with the old one kept in `submitter_versions`), a custom
/// invitation message, and the invitation email again with `send_email=1`.
pub async fn update(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(key): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let submitter = match authorized_submitter(&state, &auth, &session, &headers, &key).await? {
        Ok(submitter) => submitter,
        Err(response) => return Ok(response),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let (submission, template) = submission_and_template(&state, &submitter).await?;
    let fallback = format!("/submissions/{}", submission.id);

    let editable = !submissions::has_event(&state.db, submitter.id, "start_form").await?
        && submitter.completed_at.is_none()
        && submitter.declined_at.is_none()
        && submission.completed_at.is_none()
        && submission.archived_at.is_none()
        && !submission.expired(Utc::now().naive_utc())
        && template.as_ref().is_none_or(|t| t.archived_at.is_none());
    if !editable {
        session.flash_alert(state.views.t(&locale, "submitter_cannot_be_updated", &[]));
        return Ok(redirect_back(&state, &headers, &fallback));
    }

    let attrs = submitter_params(&params)?;
    if attrs.iter().all(|(_, v)| v.is_empty()) {
        session.flash_alert(
            state
                .views
                .t(&locale, "at_least_one_field_must_be_filled", &[]),
        );
        return Ok(redirect_back(&state, &headers, &fallback));
    }

    let phone_present = |phone: Option<&str>| phone.is_some_and(|p| !p.trim().is_empty());
    // `SendSubmitterInvitationSmsJob` is not part of this edition: Rails saves the
    // changes, then fails with a `NameError`.
    let send_sms = params.str("send_sms").as_deref() == Some("1");
    let new_phone = attrs
        .iter()
        .find(|(k, _)| *k == "phone")
        .map(|(_, v)| v.as_str());
    if send_sms && phone_present(new_phone.or(submitter.phone.as_deref())) {
        return Ok(api::unprocessable(
            "Sending SMS invitations is not supported yet",
        ));
    }

    // `Submitters.normalize_preferences`, with the message only for a custom message.
    let mut message_params: Map<String, Value> = params.0.as_object().cloned().unwrap_or_default();
    if params.str("is_custom_message").as_deref() != Some("1") {
        message_params.remove("subject");
        message_params.remove("body");
    }
    let normalized =
        crate::api::create::normalize_preferences(&state, &auth, &message_params).await?;
    let mut preferences = submitter.preferences.0.clone();
    if let (Some(uuid), Value::Object(map)) =
        (normalized.get("email_message_uuid"), &mut preferences)
    {
        map.insert("email_message_uuid".into(), uuid.clone());
    }

    // `assign_submitter_attrs`.
    let mut email = submitter.email.clone();
    let mut name = submitter.name.clone();
    let mut phone = submitter.phone.clone();
    for (key, value) in &attrs {
        match *key {
            "phone" => {
                phone = Some(
                    value
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '+')
                        .collect(),
                );
            }
            "email" => email = crate::api::create::email::normalize_email(value),
            _ => name = Some(value.clone()),
        }
    }
    let present = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
    // `strip_attributes` runs before saving: blank names and phones become `nil`.
    let name = name.filter(|v| !v.trim().is_empty());
    let phone = phone.filter(|v| !v.trim().is_empty());
    let changed = if !present(&submitter.email) && !present(&submitter.phone) {
        present(&submitter.name) && name != submitter.name
    } else {
        (present(&submitter.email) && email != submitter.email)
            || (present(&submitter.phone) && phone != submitter.phone)
    };

    let mut slug = submitter.slug.clone();
    let mut values = submitter.values.0.clone();
    let mut tx = state.db.begin().await?;
    if changed {
        signing::insert_submitter_version(&mut *tx, &submitter).await?;
        slug = loco_rails_compat::base58(14);
        values = Value::Object(values_for_delegate(
            &submitter,
            &fields_of(&submission, template.as_ref())?,
        ));
    }
    submissions::update_recipient(
        &mut *tx,
        submitter.id,
        email.as_deref(),
        name.as_deref(),
        phone.as_deref(),
        &slug,
        &JsonText(values),
        &JsonText(preferences),
    )
    .await?;
    tx.commit().await?;

    // `maybe_resend_email_sms` (outside multitenant mode, without the 4 hour limit).
    if params.str("send_email").as_deref() == Some("1") && present(&email) {
        crate::mail::invitation_later(&state, submitter.id).await;
    }
    crate::search::reindex_later(&state, "Submitter", &[submitter.id]).await;

    session.flash_notice(state.views.t(&locale, "changes_have_been_saved", &[]));
    Ok(redirect_back(&state, &headers, &fallback))
}

/// `Submitters.fetch_values_for_delegate`: the values without the party's signatures,
/// phone, verification, KBA and initials (unless they are defaults).
fn values_for_delegate(submitter: &Submitter, fields: &Value) -> Map<String, Value> {
    let default_values = submitter.preferences.0.get("default_values");
    let drop: Vec<&str> = fields
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| get(f, "submitter_uuid").as_str() == Some(submitter.uuid.as_str()))
        .filter(|f| {
            matches!(
                get(f, "type").as_str(),
                Some("signature" | "phone" | "verification" | "kba" | "initials")
            )
        })
        .filter_map(|f| get(f, "uuid").as_str())
        .filter(|uuid| !loco_domain::submit::present(default_values.and_then(|d| d.get(*uuid))))
        .collect();
    submitter
        .values
        .0
        .as_object()
        .map(|values| {
            values
                .iter()
                .filter(|(k, _)| !drop.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}
