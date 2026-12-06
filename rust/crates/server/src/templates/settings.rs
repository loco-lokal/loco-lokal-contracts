//! The template settings around the builder: `TemplatesPreferencesController` (the
//! preferences modal, saving and resetting preferences), `TemplatesCodeModalController`
//! (the API and embedding modal) and `TemplatesPrefillableFieldsController` (sender form
//! fields).

use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use chrono::{NaiveDate, NaiveDateTime, TimeZone as _, Utc};
use loco_db::templates::{self, Template};
use serde_json::{Map, Value, json};

use super::uploads::{authorized_template, editable_template};
use crate::{
    api::{
        self, Params,
        permit::{Rule, permit_map},
        rails_json,
    },
    auth::{Auth, RequireAuth},
    errors::AppError,
    locale,
    page::Page,
    session::Session,
    state::AppState,
};

const SUBMITTER_INVITATION_EMAIL_KEY: &str = "submitter_invitation_email";
const SUBMITTER_VIEW_INVITATION_EMAIL_KEY: &str = "submitter_view_invitation_email";
const SUBMITTER_INVITATION_REMINDER_EMAIL_KEY: &str = "submitter_invitation_reminder_email";
const SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY: &str = "submitter_documents_copy_email";
const SUBMITTER_COMPLETED_EMAIL_KEY: &str = "submitter_completed_email";
const ENFORCE_SIGNING_ORDER_KEY: &str = "enforce_signing_order";

/// `TemplatesPreferencesController::RESETTABLE_PREFERENCE_KEYS`.
const RESETTABLE_PREFERENCE_KEYS: &[(&str, &[&str])] = &[
    (
        SUBMITTER_INVITATION_EMAIL_KEY,
        &["request_email_subject", "request_email_body", "submitters"],
    ),
    (
        SUBMITTER_VIEW_INVITATION_EMAIL_KEY,
        &[
            "invitation_view_email_subject",
            "invitation_view_email_body",
        ],
    ),
    (
        SUBMITTER_INVITATION_REMINDER_EMAIL_KEY,
        &[
            "invitation_reminder_email_subject",
            "invitation_reminder_email_body",
        ],
    ),
    (
        SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY,
        &["documents_copy_email_subject", "documents_copy_email_body"],
    ),
    (
        SUBMITTER_COMPLETED_EMAIL_KEY,
        &[
            "completed_notification_email_subject",
            "completed_notification_email_body",
        ],
    ),
];

/// `AccountConfig::EMAIL_VARIABLES`.
pub(crate) fn email_variables(key: &str) -> &'static [&'static str] {
    match key {
        SUBMITTER_COMPLETED_EMAIL_KEY => {
            &["template.name", "submission.submitters", "submission.link"]
        }
        SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY => &["template.name", "documents.link", "account.name"],
        _ => &["template.name", "submitter.link", "account.name"],
    }
}

/// `Templates::EXPIRATION_DURATIONS.keys`.
const EXPIRATION_DURATIONS: &[&str] = &[
    "one_day",
    "two_days",
    "three_days",
    "four_days",
    "five_days",
    "six_days",
    "seven_days",
    "eight_days",
    "nine_days",
    "ten_days",
    "two_weeks",
    "three_weeks",
    "four_weeks",
    "one_month",
    "two_months",
    "three_months",
];

/// `TemplatesPrefillableFieldsController::PREFILLABLE_FIELD_TYPES`.
const PREFILLABLE_FIELD_TYPES: &[&str] = &[
    "text", "number", "cells", "date", "checkbox", "select", "radio", "phone",
];

const PREFERENCE_SCALARS: &[&str] = &[
    "bcc_completed",
    "request_email_subject",
    "request_email_body",
    "invitation_view_email_subject",
    "invitation_view_email_body",
    "invitation_reminder_email_subject",
    "invitation_reminder_email_body",
    "documents_copy_email_subject",
    "documents_copy_email_body",
    "documents_copy_email_enabled",
    "documents_copy_email_attach_audit",
    "documents_copy_email_attach_documents",
    "documents_copy_email_reply_to",
    "completed_notification_email_attach_documents",
    "completed_redirect_url",
    "validate_unique_submitters",
    "require_all_submitters",
    "submitters_order",
    "require_phone_2fa",
    "require_email_2fa",
    "default_expire_at_duration",
    "shared_link_2fa",
    "default_expire_at",
    "request_email_enabled",
    "completed_notification_email_subject",
    "completed_notification_email_body",
    "completed_notification_email_enabled",
    "completed_notification_email_attach_audit",
];

fn preference_rules() -> Vec<(&'static str, Rule)> {
    let mut rules: Vec<(&'static str, Rule)> = PREFERENCE_SCALARS
        .iter()
        .map(|k| (*k, Rule::Scalar))
        .collect();
    rules.push((
        "completed_message",
        Rule::Object(&[("title", Rule::Scalar), ("body", Rule::Scalar)]),
    ));
    rules.push((
        "submitters",
        Rule::Objects(&[
            ("uuid", Rule::Scalar),
            ("request_email_subject", Rule::Scalar),
            ("request_email_body", Rule::Scalar),
        ]),
    ));
    rules.push(("link_form_fields", Rule::Scalars));
    rules
}

/// Ruby's `blank?`.
fn blank(value: &Value) -> bool {
    api::templates::blank(value)
}

/// `value.to_s` as ERB prints it.
fn ruby_s(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn hotwire_native(headers: &HeaderMap) -> bool {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.contains("Hotwire Native"))
}

fn turbo_frame_request(headers: &HeaderMap) -> bool {
    headers.contains_key("turbo-frame")
}

/// `render turbo_stream: turbo_stream.replace(target, partial:)`. `html` is the rendered
/// partial; ERB keeps its trailing newline, which minijinja drops.
pub(crate) fn turbo_stream_replace(target: &str, html: &str) -> Response {
    turbo_stream_replace_exact(target, &format!("{html}\n"))
}

/// `turbo_stream.replace` with `html` as it is, without the newline before `</template>`.
pub(crate) fn turbo_stream_replace_exact(target: &str, html: &str) -> Response {
    let body = format!(
        "<turbo-stream action=\"replace\" target=\"{}\"><template>{html}</template></turbo-stream>",
        loco_views::assets::escape_attr(target)
    );
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/vnd.turbo-stream.html; charset=utf-8"),
    );
    response
}

fn head_ok() -> Response {
    let mut response = StatusCode::OK.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    response
}

/// `AccountConfigs.find_or_initialize_for_key(current_account, key).value`.
pub(crate) async fn email_config(
    state: &AppState,
    account_id: i64,
    locale: &str,
    key: &str,
) -> Result<Value, AppError> {
    if let Some(value) =
        loco_db::submissions::account_config_with_fallback(&state.db, account_id, key).await?
    {
        return Ok(value);
    }
    let (subject, body) = match key {
        SUBMITTER_VIEW_INVITATION_EMAIL_KEY => (
            "you_are_invited_to_view_a_document",
            "submitter_invitation_email_view_body",
        ),
        SUBMITTER_COMPLETED_EMAIL_KEY => (
            "template_name_has_been_completed_by_submitters",
            "submitter_completed_email_body",
        ),
        SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY => {
            ("your_document_copy", "submitter_documents_copy_email_body")
        }
        _ => (
            "you_are_invited_to_sign_a_document",
            "submitter_invitation_email_sign_body",
        ),
    };
    // `I18n.t` without interpolation values keeps the `%{…}` placeholders.
    let text = |k: &str| {
        state
            .views
            .i18n()
            .text(locale, k)
            .map_or_else(|| state.views.t(locale, k, &[]), str::to_owned)
    };
    Ok(json!({ "subject": text(subject), "body": text(body) }))
}

fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// `value.presence`.
fn presence(value: &Value) -> Option<&Value> {
    (!blank(value)).then_some(value)
}

/// The locals of the email form partials (`templates_preferences/_submitter_*_form`).
async fn email_forms(
    state: &AppState,
    auth: &Auth,
    locale: &str,
    template: &Template,
) -> Result<Value, AppError> {
    let prefs = &template.preferences.0;
    let submitters: Vec<Value> = template.submitters.as_array().cloned().unwrap_or_default();
    let field_submitters = field_submitter_uuids(template);

    let invitation = email_config(
        state,
        auth.account.id,
        locale,
        SUBMITTER_INVITATION_EMAIL_KEY,
    )
    .await?;
    let view = email_config(
        state,
        auth.account.id,
        locale,
        SUBMITTER_VIEW_INVITATION_EMAIL_KEY,
    )
    .await?;
    let copy = email_config(
        state,
        auth.account.id,
        locale,
        SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY,
    )
    .await?;
    let completed = email_config(
        state,
        auth.account.id,
        locale,
        SUBMITTER_COMPLETED_EMAIL_KEY,
    )
    .await?;

    // `values_at(...).compact_blank`
    let compact = |keys: &[&str]| -> Vec<Value> {
        keys.iter()
            .map(|k| get(prefs, k).clone())
            .filter(|v| !blank(v))
            .collect()
    };
    let template_values = compact(&["request_email_subject", "request_email_body"]);
    let default_values = vec![
        get(&invitation, "subject").clone(),
        get(&invitation, "body").clone(),
    ];
    let viewer_default = vec![get(&view, "subject").clone(), get(&view, "body").clone()];
    let viewer_template = compact(&[
        "invitation_view_email_subject",
        "invitation_view_email_body",
    ]);
    let is_custom = !template_values.is_empty();
    let pref_submitters: Vec<Value> = match get(prefs, "submitters") {
        Value::Array(items) => items.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    // `Struct.new(:subject, :body).new(*values)`.
    let pair = |values: &[Value]| {
        (
            ruby_s(values.first().unwrap_or(&Value::Null)),
            ruby_s(values.get(1).unwrap_or(&Value::Null)),
        )
    };
    let (subject, body) = pair(if template_values.is_empty() {
        &default_values
    } else {
        &template_values
    });

    let per_submitter: Vec<Value> = submitters
        .iter()
        .map(|submitter| {
            let uuid = get(submitter, "uuid");
            let own = pref_submitters
                .iter()
                .find(|e| get(e, "uuid") == uuid)
                .cloned()
                .unwrap_or_else(|| json!({}));
            let own_values: Vec<Value> = ["request_email_subject", "request_email_body"]
                .iter()
                .map(|k| get(&own, k).clone())
                .filter(|v| !blank(v))
                .collect();
            let values = if field_submitters.contains(&ruby_s(uuid)) {
                if !own_values.is_empty() {
                    &own_values
                } else if !template_values.is_empty() {
                    &template_values
                } else {
                    &default_values
                }
            } else if !viewer_template.is_empty() {
                &viewer_template
            } else if !own_values.is_empty() {
                &own_values
            } else {
                &viewer_default
            };
            json!({
                "uuid": ruby_s(uuid),
                "name": ruby_s(get(submitter, "name")),
                "custom": !own_values.is_empty(),
                "subject": ruby_s(values.first().unwrap_or(&Value::Null)),
                "body": ruby_s(values.last().unwrap_or(&Value::Null)),
            })
        })
        .collect();

    let or_config = |pref: &str, config: &Value, key: &str| {
        presence(get(prefs, pref)).map_or_else(|| ruby_s(get(config, key)), ruby_s)
    };
    let attach = |config: &Value, config_key: &str, pref: &str| {
        get(config, config_key) != &Value::Bool(false) && get(prefs, pref) != &Value::Bool(false)
    };

    Ok(json!({
        "invitation": {
            "show_reset": is_custom || pref_submitters.iter().any(|v| !v.is_null() && v != &Value::Bool(false)),
            "is_custom": is_custom,
            "multiple_submitters": submitters.len() > 1 && submitters.len() < 11,
            "per_submitter_checked": pref_submitters.len() > 1,
            "subject": subject,
            "body": body,
            "element_ids": rails_json(&Value::Array(
                per_submitter
                    .iter()
                    .map(|s| json!(format!("request_email_{}", ruby_s(get(s, "uuid")))))
                    .collect(),
            )),
            "submitters": per_submitter,
            "request_email_enabled": get(prefs, "request_email_enabled") != &Value::Bool(false),
            "variables": email_variables(SUBMITTER_INVITATION_EMAIL_KEY),
        },
        "view": {
            "is_custom": !viewer_template.is_empty(),
            "subject": or_config("invitation_view_email_subject", &view, "subject"),
            "body": or_config("invitation_view_email_body", &view, "body"),
            "variables": email_variables(SUBMITTER_VIEW_INVITATION_EMAIL_KEY),
        },
        "copy": {
            "is_custom": !compact(&["documents_copy_email_subject", "documents_copy_email_body"]).is_empty(),
            "subject": or_config("documents_copy_email_subject", &copy, "subject"),
            "body": or_config("documents_copy_email_body", &copy, "body"),
            "attach_documents": attach(&copy, "attach_documents", "documents_copy_email_attach_documents"),
            "attach_documents_disabled": get(&copy, "attach_documents") == &Value::Bool(false),
            "attach_audit": attach(&copy, "attach_audit_log", "documents_copy_email_attach_audit"),
            "attach_audit_disabled": get(&copy, "attach_audit_log") == &Value::Bool(false),
            "enabled": get(prefs, "documents_copy_email_enabled") != &Value::Bool(false)
                && get(&copy, "enabled") != &Value::Bool(false),
            "enabled_disabled": get(&copy, "enabled") == &Value::Bool(false),
            "variables": email_variables(SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY),
        },
        "completed": {
            "is_custom": !compact(&["completed_notification_email_subject", "completed_notification_email_body"]).is_empty(),
            "subject": or_config("completed_notification_email_subject", &completed, "subject"),
            "body": or_config("completed_notification_email_body", &completed, "body"),
            "attach_documents": attach(&completed, "attach_documents", "completed_notification_email_attach_documents"),
            "attach_documents_disabled": get(&completed, "attach_documents") == &Value::Bool(false),
            "attach_audit": attach(&completed, "attach_audit_log", "completed_notification_email_attach_audit"),
            "attach_audit_disabled": get(&completed, "attach_audit_log") == &Value::Bool(false),
            "enabled": get(prefs, "completed_notification_email_enabled") != &Value::Bool(false),
            "enabled_disabled": get(&completed, "enabled") == &Value::Bool(false),
            "variables": email_variables(SUBMITTER_COMPLETED_EMAIL_KEY),
        },
    }))
}

/// `Set.new(template.fields.pluck('submitter_uuid'))`.
fn field_submitter_uuids(template: &Template) -> Vec<String> {
    template
        .fields
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| ruby_s(get(f, "submitter_uuid")))
        .collect()
}

/// `1.ordinalize` …: `1st`, `2nd`, `3rd`, `4th`, `11th`, `12th`, `13th`, `21st`.
fn ordinalize(n: usize) -> String {
    let suffix = if (11..=13).contains(&(n % 100)) {
        "th"
    } else {
        match n % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

fn present(value: &Value) -> bool {
    !blank(value)
}

/// The locals of `templates_preferences/_recipients`.
pub(crate) async fn recipients(
    state: &AppState,
    auth: &Auth,
    locale: &str,
    template: &Template,
) -> Result<Value, AppError> {
    let t = |key: &str, vars: &[(&str, String)]| state.views.t(locale, key, vars);
    let submitters: Vec<Value> = template.submitters.as_array().cloned().unwrap_or_default();
    let fields: Vec<Value> = template.fields.as_array().cloned().unwrap_or_default();
    let field_submitters = field_submitter_uuids(template);
    let is_order_set = submitters
        .iter()
        .any(|s| !matches!(get(s, "order"), Value::Null | Value::Bool(false)));
    let ordinals: Vec<String> = (1..=submitters.len()).map(ordinalize).collect();

    let mut rows = Vec::new();
    for (index, submitter) in submitters.iter().enumerate() {
        let uuid = get(submitter, "uuid");
        let option = if present(get(submitter, "is_requester")) {
            "is_requester".to_owned()
        } else if present(get(submitter, "email")) {
            "email".to_owned()
        } else if present(get(submitter, "linked_to_uuid")) {
            format!("linked_to_{}", ruby_s(get(submitter, "linked_to_uuid")))
        } else if present(get(submitter, "invite_by_uuid")) {
            format!("invite_by_{}", ruby_s(get(submitter, "invite_by_uuid")))
        } else if present(get(submitter, "optional_invite_by_uuid")) {
            format!(
                "optional_invite_by_{}",
                ruby_s(get(submitter, "optional_invite_by_uuid"))
            )
        } else if present(get(submitter, "invite_via_field_uuid")) {
            "invite_via_field".to_owned()
        } else {
            String::new()
        };
        let others: Vec<Value> = submitters
            .iter()
            .filter(|s| *s != submitter)
            .map(|s| json!({ "name": ruby_s(get(s, "name")), "uuid": ruby_s(get(s, "uuid")) }))
            .collect();
        let invite_fields: Vec<Value> = fields
            .iter()
            .filter(|f| present(get(f, "name")) && get(f, "submitter_uuid") != uuid)
            .map(|f| json!({ "name": ruby_s(get(f, "name")), "uuid": ruby_s(get(f, "uuid")) }))
            .collect();
        let selected_order =
            presence(get(submitter, "order")).map_or_else(|| index.to_string(), ruby_s);
        let optional = capitalize(&t("optional", &[]));
        let mut choices_invite = Vec::new();
        for other in &others {
            let name = ruby_s(get(other, "name"));
            let uuid = ruby_s(get(other, "uuid"));
            let invite = t("invite_by_name", &[("name", name.clone())]);
            choices_invite
                .push(json!({ "text": invite.clone(), "value": format!("invite_by_{uuid}") }));
            choices_invite.push(json!({
                "text": format!("{invite} ({optional})"),
                "value": format!("optional_invite_by_{uuid}"),
            }));
        }
        let via_field =
            json!({ "text": t("invite_via_form_field", &[]), "value": "invite_via_field" });
        let mut choices = vec![
            json!({ "text": t("not_specified", &[]), "value": "not_set" }),
            json!({ "text": t("submission_requester", &[]), "value": "is_requester" }),
            json!({ "text": t("specified_email", &[]), "value": "email" }),
        ];
        choices.extend(choices_invite.iter().cloned());
        for other in &others {
            choices.push(json!({
                "text": t("same_as_name", &[("name", ruby_s(get(other, "name")))]),
                "value": format!("linked_to_{}", ruby_s(get(other, "uuid"))),
            }));
        }
        if !invite_fields.is_empty() {
            choices.push(via_field.clone());
            choices_invite.push(via_field);
        }
        let is_requester = get(submitter, "is_requester");
        // `check_box`'s `checked?` with the default `"1"`.
        let is_requester_checked = match is_requester {
            Value::Bool(b) => *b,
            Value::String(s) => s == "1",
            // `value.to_i == 1`.
            Value::Number(n) => n.as_f64().is_some_and(|f| (1.0..2.0).contains(&f)),
            _ => false,
        };
        rows.push(json!({
            "index": index,
            "uuid": ruby_s(uuid),
            "name": ruby_s(get(submitter, "name")),
            "email": ruby_s(get(submitter, "email")),
            "is_requester": present(get(submitter, "is_requester")),
            "is_requester_truthy": !matches!(is_requester, Value::Null | Value::Bool(false)),
            "is_requester_checked": is_requester_checked,
            "choices": choices,
            "choices_invite": choices_invite,
            "invite_by": present(get(submitter, "invite_by_uuid")),
            "optional_invite_by": present(get(submitter, "optional_invite_by_uuid")),
            "invite_via_field": present(get(submitter, "invite_via_field_uuid")),
            "invite_via_field_uuid": ruby_s(get(submitter, "invite_via_field_uuid")),
            "option": option,
            "is_viewer_row": !field_submitters.contains(&ruby_s(uuid)),
            "selected_order": selected_order,
            "others": others,
            "invite_fields": invite_fields,
            "email_field_uuid": uuid::Uuid::new_v4().to_string(),
            "selector_uuid": uuid::Uuid::new_v4().to_string(),
            "selector_uuid2": uuid::Uuid::new_v4().to_string(),
        }));
    }

    let mut last_viewer_order: i64 = -1;
    let default_orders: Vec<Value> = submitters
        .iter()
        .enumerate()
        .map(|(index, submitter)| {
            let uuid = ruby_s(get(submitter, "uuid"));
            let order = if field_submitters.contains(&uuid) {
                last_viewer_order += 1;
                last_viewer_order
            } else {
                last_viewer_order.max(0)
            };
            json!({ "index": index, "uuid": uuid, "order": order })
        })
        .collect();

    let enforce_signing_order = templates::account_config_has_value(
        &state.db,
        auth.account.id,
        ENFORCE_SIGNING_ORDER_KEY,
        "true",
    )
    .await?;

    Ok(json!({
        "rows": rows,
        "count": submitters.len(),
        "is_order_set": is_order_set,
        "ordinals": ordinals,
        "default_orders": default_orders,
        "first_name": submitters.first().map(|s| ruby_s(get(s, "name"))).unwrap_or_default(),
        "enforce_signing_order": enforce_signing_order,
        "submitters_order_checked": get(&template.preferences, "submitters_order") == &json!("preserved"),
    }))
}

/// The locals of `templates_prefillable_fields/_form` and `_list`.
fn prefillable(template: &Template) -> Value {
    let fields: Vec<Value> = template.fields.as_array().cloned().unwrap_or_default();
    let select_fields: Vec<Value> = fields
        .iter()
        .filter(|f| {
            present(get(f, "name"))
                && get(f, "type")
                    .as_str()
                    .is_some_and(|t| PREFILLABLE_FIELD_TYPES.contains(&t))
        })
        .map(|f| json!({ "name": ruby_s(get(f, "name")), "uuid": ruby_s(get(f, "uuid")) }))
        .collect();
    let list: Vec<Value> = fields
        .iter()
        .filter(|f| !matches!(get(f, "prefillable"), Value::Null | Value::Bool(false)))
        .map(|f| {
            let title = presence(get(f, "name"))
                .map_or_else(|| capitalize(&ruby_s(get(f, "type"))), ruby_s);
            json!({ "title": title, "uuid": ruby_s(get(f, "uuid")) })
        })
        .collect();
    json!({ "select_fields": select_fields, "list": list })
}

/// Ruby's `String#capitalize`.
fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
    })
}

/// The `TemplateSharing` testing toggle: shown when the template is the user's account's.
async fn sharing(state: &AppState, auth: &Auth, template: &Template) -> Result<Value, AppError> {
    let can_manage = template.account_id == auth.account.id;
    let checked = if can_manage {
        templates::shared_with_testing_accounts(&state.db, template.id, auth.true_user.account_id)
            .await?
    } else {
        false
    };
    Ok(json!({ "can_manage": can_manage, "checked": checked }))
}

fn template_json(state: &AppState, template: &Template) -> Value {
    let origin = state.default_url();
    json!({
        "id": template.id,
        "slug": template.slug,
        "shared_link": template.shared_link,
        "start_form_url": format!("{origin}/d/{}", template.slug),
        "embed_script_url": format!("{origin}/js/form.js"),
    })
}

/// `Time.zone.parse(value).in_time_zone(timezone)`, as `datetime_field` prints it.
fn local_expire_at(value: &Value, timezone: &str) -> Option<String> {
    let text = value.as_str()?;
    let utc = chrono::DateTime::parse_from_rfc3339(text)
        .ok()?
        .with_timezone(&Utc);
    let tz = loco_domain::timezones::tz(timezone).unwrap_or(chrono_tz::UTC);
    Some(
        utc.with_timezone(&tz)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string(),
    )
}

/// `GET /templates/:template_id/preferences`.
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
    let frame = turbo_frame_request(&headers);
    if hotwire_native(&headers) && !frame {
        return Ok(api::unprocessable(
            "The template preferences in the Hotwire Native apps are not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let prefs = &template.preferences.0;
    let submitters = template.submitters.as_array().map_or(0, Vec::len);
    let show_api = auth.account.testing || !auth.account.linked;
    let field_submitters = field_submitter_uuids(&template);
    let all_submitters_have_fields = template
        .submitters
        .as_array()
        .into_iter()
        .flatten()
        .all(|s| field_submitters.contains(&ruby_s(get(s, "uuid"))));
    let completed_message = get(prefs, "completed_message");

    let mut options = vec!["general"];
    if submitters > 1 {
        options.push("recipients");
    }
    if show_api {
        options.push("api");
    }

    Page::new(&state, &session, locale.clone())
        .auth(Some(&auth))
        .with(json!({
            "robots_noindex": true,
            "frame": frame,
            "template": template_json(&state, &template),
            "options": options,
            "options_json": rails_json(&json!(options)),
            "show_api": show_api,
            "show_recipients": submitters > 1,
            "bcc_completed": get(prefs, "bcc_completed"),
            "expire_duration": ruby_s(get(prefs, "default_expire_at_duration")),
            "expire_at": local_expire_at(get(prefs, "default_expire_at"), &auth.account.timezone),
            "durations": EXPIRATION_DURATIONS,
            "completed_redirect_url": presence(get(prefs, "completed_redirect_url")).map(ruby_s),
            "completed_message_body": ruby_s(get(completed_message, "body")),
            "require_email_2fa": get(prefs, "require_email_2fa") == &Value::Bool(true),
            "show_view_email": !all_submitters_have_fields,
            "emails": email_forms(&state, &auth, &locale, &template).await?,
            "recipients": recipients(&state, &auth, &locale, &template).await?,
            "prefillable": prefillable(&template),
            "sharing": sharing(&state, &auth, &template).await?,
        }))
        .render("templates_preferences/show.html")
}

/// `Time.zone.parse` of the `datetime-local` and date values the form sends; other
/// formats are not ported.
fn parse_local(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    for format in [
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(time) = NaiveDateTime::parse_from_str(text, format) {
            return Some(time);
        }
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
}

/// `ActiveSupport::TimeZone[timezone].parse(text).utc`, as JSON (`Time#as_json`).
fn expire_at_utc(text: &str, timezone: &str) -> Option<String> {
    let local = parse_local(text)?;
    let tz = loco_domain::timezones::tz(timezone).unwrap_or(chrono_tz::UTC);
    // `TimeZone#parse` takes the earlier time of an ambiguous one and moves a skipped
    // time forward.
    let time = match tz.from_local_datetime(&local) {
        chrono::LocalResult::Single(t) | chrono::LocalResult::Ambiguous(t, _) => t,
        chrono::LocalResult::None => tz
            .from_local_datetime(&(local + chrono::Duration::hours(1)))
            .earliest()?,
    };
    Some(
        time.with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string(),
    )
}

/// `compact_blank` of a hash or an array.
fn compact_blank(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| !blank(v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().filter(|v| !blank(v)).cloned().collect()),
        other => other.clone(),
    }
}

/// `POST /templates/:template_id/preferences`.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template = match editable_template(&state, &auth, &session, &headers, &template_id).await? {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    // `params.require(:template)`.
    let nested = match params.get("template") {
        Some(value) if !blank(value) => value,
        _ => return Err(AppError::Status(StatusCode::BAD_REQUEST)),
    };
    let Some(nested) = nested.as_object() else {
        // `String#permit`.
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method 'permit' for an instance of String"
        )));
    };
    let rules = preference_rules();
    let Some(Value::Object(mut attrs)) = nested
        .get("preferences")
        .and_then(Value::as_object)
        .map(|map| Value::Object(permit_map(map, &rules)))
    else {
        // `attrs[:preferences]` is nil: `nil.delete` / `nil.transform_values`.
        return Err(AppError::Internal(anyhow::anyhow!(
            "undefined method for nil (template[preferences] is missing)"
        )));
    };

    if params
        .get("request_email_per_submitter")
        .and_then(Value::as_str)
        != Some("1")
    {
        attrs.shift_remove("submitters");
    }
    if let Some(text) = attrs.get("default_expire_at").filter(|v| !blank(v)) {
        let Some(text) = text.as_str() else {
            return Err(AppError::Unsupported(
                "A non-string default_expire_at is not supported yet".into(),
            ));
        };
        let Some(utc) = expire_at_utc(text, &auth.account.timezone) else {
            return Err(AppError::Unsupported(format!(
                "Parsing the expiration date {text:?} is not supported yet"
            )));
        };
        attrs.insert("default_expire_at".into(), Value::String(utc));
    }
    for value in attrs.values_mut() {
        let cast = match &*value {
            Value::String(s) if s == "true" => Value::Bool(true),
            Value::String(s) if s == "false" => Value::Bool(false),
            Value::Object(_) | Value::Array(_) => compact_blank(value),
            other => other.clone(),
        };
        *value = cast;
    }

    let mut preferences = template
        .preferences
        .0
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (key, value) in attrs {
        preferences.insert(key, value);
    }
    preferences.retain(|_, v| !matches!(v, Value::String(_) | Value::Object(_)) || !blank(v));
    save_preferences(&state, &template, preferences).await?;
    Ok(head_ok())
}

/// `@template.save!` after changing `preferences`: no write when nothing changed.
async fn save_preferences(
    state: &AppState,
    template: &Template,
    preferences: Map<String, Value>,
) -> Result<(), AppError> {
    let text = rails_json(&Value::Object(preferences));
    templates::write_preferences_json(&state.db, template.id, &text).await?;
    Ok(())
}

/// `DELETE /templates/:template_id/preferences?config_key=`.
pub async fn destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template = match editable_template(&state, &auth, &session, &headers, &template_id).await? {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    let config_key = params.str("config_key").unwrap_or_default();
    let Some((_, keys)) = RESETTABLE_PREFERENCE_KEYS
        .iter()
        .find(|(key, _)| *key == config_key)
    else {
        return Ok(head_ok());
    };
    let mut preferences = template
        .preferences
        .0
        .as_object()
        .cloned()
        .unwrap_or_default();
    for key in *keys {
        preferences.shift_remove(*key);
    }
    save_preferences(&state, &template, preferences).await?;

    let partial = match config_key.as_str() {
        SUBMITTER_INVITATION_EMAIL_KEY => "submitter_invitation_email_form",
        SUBMITTER_VIEW_INVITATION_EMAIL_KEY => "submitter_view_invitation_email_form",
        SUBMITTER_DOCUMENTS_COPY_EMAIL_KEY => "submitter_documents_copy_email_form",
        SUBMITTER_COMPLETED_EMAIL_KEY => "submitter_completed_email_form",
        // `templates_preferences/_submitter_invitation_reminder_email_form` does not
        // exist: `ActionView::MissingTemplate`, after the save.
        _ => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "missing partial templates_preferences/_{config_key}_form"
            )));
        }
    };
    let Some(template) = templates::find(&state.db, template.id).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let html = state.views.render(
        &format!("templates_preferences/_{partial}.html"),
        json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "template": template_json(&state, &template),
            "emails": email_forms(&state, &auth, &locale, &template).await?,
        }),
    )?;
    Ok(turbo_stream_replace(&format!("{config_key}_form"), &html))
}

/// `GET /templates/:template_id/code_modal`.
pub async fn code_modal(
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
            "The API and embedding modal in the Hotwire Native apps is not supported yet",
        ));
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    let frame = turbo_frame_request(&headers);
    let vars = json!({
        "frame": frame,
        "template": template_json(&state, &template),
        "sharing": sharing(&state, &auth, &template).await?,
    });
    if frame {
        // turbo-rails' `turbo_rails/frame` layout.
        let html = state.views.render(
            "templates_code_modal/show.html",
            json!({
                "locale": locale,
                "csrf_token": session.csrf_token(),
                "layout": "layouts/turbo_rails_frame.html",
                "frame": true,
                "template": vars["template"],
                "sharing": vars["sharing"],
            }),
        )?;
        return Ok(Html(html).into_response());
    }
    Page::new(&state, &session, locale)
        .auth(Some(&auth))
        .with(vars)
        .with(json!({ "layout": "layouts/application.html", "robots_noindex": true }))
        .render("templates_code_modal/show.html")
}

/// `POST /templates/:template_id/prefillable_fields`.
pub async fn prefillable_create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template = match editable_template(&state, &auth, &session, &headers, &template_id).await? {
        Ok(template) => template,
        Err(response) => return Ok(response),
    };
    let mut fields = template.fields.0.clone();
    let uuid = params.get("field_uuid").cloned().unwrap_or(Value::Null);
    let toggle = params.get("prefillable").and_then(Value::as_str);
    if let Some(prefillable) = toggle.filter(|p| *p == "true" || *p == "false") {
        let Some(field) = fields
            .as_array_mut()
            .and_then(|items| items.iter_mut().find(|f| get(f, "uuid") == &uuid))
            .and_then(Value::as_object_mut)
        else {
            return Err(AppError::Internal(anyhow::anyhow!(
                "undefined method for nil (no field {uuid})"
            )));
        };
        if prefillable == "false" {
            field.shift_remove("prefillable");
            field.shift_remove("readonly");
        } else {
            field.insert("prefillable".into(), Value::Bool(true));
            field.insert("readonly".into(), Value::Bool(true));
        }
    }
    templates::write_fields_json(&state.db, template.id, &rails_json(&fields)).await?;
    let template = Template {
        fields: fields.into(),
        ..template
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let html = state.views.render(
        "templates_prefillable_fields/_list.html",
        json!({
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "template": template_json(&state, &template),
            "prefillable": prefillable(&template),
        }),
    )?;
    Ok(turbo_stream_replace("prefillable_fields_list", &html))
}
