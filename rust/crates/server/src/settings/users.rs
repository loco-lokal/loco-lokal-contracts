//! `UsersController` (`/settings/users`, `/settings/users/:status`, `/users/new`,
//! `/users/:id/edit`, creating, updating and removing users),
//! `UsersSendResetPasswordController` and the invitation email
//! (`UserMailer#invitation_email`).

use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use loco_db::users::{self, InvitedUser, User, UserAttributes, UserList};
use loco_jobs::{EnqueueOptions, Job};
use loco_mailer::Email;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{configs::require_hash, native_unsupported, render};
use crate::{
    api::{self, Params, create::values::ruby_to_s, templates::blank},
    auth::{Auth, MaybeAuth},
    errors::AppError,
    locale,
    page::PRODUCT_NAME,
    routes::passwords::email_origin,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::{
        builder::redirect_back, folders::turbo_frame_request, settings::turbo_stream_replace,
    },
    validation::Errors,
};

/// `settings_users_path`.
pub(crate) const USERS_PATH: &str = "/settings/users";
/// `Pagy::OPTIONS[:limit]`.
const USERS_PER_PAGE: i64 = 10;
/// `User::ROLES`.
const ROLES: &[&str] = &[users::ADMIN_ROLE];
/// `UsersSendResetPasswordController::LIMIT_DURATION`.
const RESET_PASSWORD_LIMIT_MINUTES: i64 = 10;
const ACCESS_DENIED: &str = super::configs::ACCESS_DENIED;

// -- helpers ----------------------------------------------------------------------------

/// Ruby's `String#strip` (ASCII whitespace and NUL).
pub(crate) fn ruby_strip(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0'))
}

/// `strip_attributes` (on every model): leading and trailing whitespace and zero-width
/// characters are removed before validation, and a blank value becomes `nil`.
pub(crate) fn strip_attribute(value: Option<&str>) -> Option<String> {
    let strip = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{180E}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
            )
    };
    value
        .map(|v| v.trim_matches(strip))
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The email as saved: `strip_attributes`, then Devise's `downcase_keys` and
/// `strip_whitespace`.
pub(crate) fn normalize_email(email: Option<&str>) -> Option<String> {
    strip_attribute(email).map(|e| ruby_strip(&e.to_lowercase()).to_owned())
}

/// `Object#blank?` for a string.
fn blank_str(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// An `<input>` as the form builder writes it, or, with an error, as `field_error_proc`
/// rewrites it: re-serialized by Nokogiri with the `input-error` class, followed by
/// `shared/_field_error`.
pub(crate) fn input_tag(attrs: &[(&str, Option<&str>)], error: Option<&str>) -> String {
    let mut html = String::from("<input");
    for (name, value) in attrs {
        let Some(value) = value else { continue };
        html.push(' ');
        html.push_str(name);
        html.push_str("=\"");
        match (error, *name) {
            (Some(_), "class") => {
                html.push_str(&crate::signing::start_form::nokogiri_attr(&format!(
                    "{value} input-error"
                )));
            }
            (Some(_), _) => html.push_str(&crate::signing::start_form::nokogiri_attr(value)),
            (None, _) => html.push_str(&loco_views::assets::escape_attr(value)),
        }
        html.push('"');
    }
    match error {
        None => html.push_str(" />"),
        Some(message) => {
            html.push_str("><span class=\"label-text-alt text-red-400 mt-1\">\n  ");
            html.push_str(&loco_views::escape_html(message));
            html.push_str("\n</span>\n");
        }
    }
    html
}

/// Devise validatable and `User`'s format validation of an email that is being saved
/// (`devise_will_save_change_to_email?`), in Rails' order: presence, uniqueness, Devise's
/// format, the model's format.
pub(crate) async fn validate_email(
    state: &AppState,
    errors: &mut Errors,
    email: &str,
    changed: bool,
) -> Result<(), AppError> {
    let empty = blank_str(email);
    if empty {
        errors.add("email", "blank");
    }
    if changed && !empty && users::email_exists(&state.db, email).await? {
        errors.add("email", "taken");
    }
    // Devise's format check and the model's add the same error, which shows once.
    if (changed && !empty && !devise_email(email)) || !crate::validation::valid_email(email) {
        errors.add("email", "invalid");
    }
    Ok(())
}

/// Devise's `email_regexp`: `/\A[^@\s]+@[^@\s]+\z/`.
fn devise_email(email: &str) -> bool {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r');
    email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && !domain.is_empty()
            && !domain.contains('@')
            && !local.chars().any(ws)
            && !domain.chars().any(ws)
    })
}

/// `validates_length_of :password, within: 6..128, allow_blank: true`.
pub(crate) fn validate_password_length(errors: &mut Errors, password: &str) {
    if blank_str(password) {
        return;
    }
    let length = password.chars().count();
    if length < 6 {
        errors.add_with("password", "too_short", vec![("count", "6".into())]);
    } else if length > 128 {
        errors.add_with("password", "too_long", vec![("count", "128".into())]);
    }
}

/// `SecureRandom.hex`.
fn random_hex() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

/// `user_params`: `params.require(:user).permit(...)` when `user` is given, else `{}`.
/// `role` is permitted only when it is one of `User::ROLES`.
fn user_params(params: &Params) -> Result<Map<String, Value>, AppError> {
    if !params.has("user") {
        return Ok(Map::new());
    }
    let hash = require_hash(params, "user")?;
    let mut keys = vec![
        "email",
        "first_name",
        "last_name",
        "password",
        "archived_at",
        "otp_required_for_login",
    ];
    if hash
        .get("role")
        .and_then(Value::as_str)
        .is_some_and(|r| ROLES.contains(&r))
    {
        keys.push("role");
    }
    let mut out = Map::new();
    for (key, value) in hash {
        // Permitted scalars only; `nil` stays `nil`.
        if keys.contains(&key.as_str()) {
            match value {
                Value::Array(_) | Value::Object(_) => {}
                Value::Null => {
                    out.insert(key.clone(), Value::Null);
                }
                other => {
                    out.insert(key.clone(), Value::String(ruby_to_s(other)));
                }
            }
        }
    }
    Ok(out)
}

fn param<'a>(attrs: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    attrs.get(key).and_then(Value::as_str)
}

/// `ActiveModel::Type::Boolean#cast` of a non-blank string.
fn cast_boolean(value: &str) -> bool {
    !matches!(value, "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF")
}

fn access_denied(state: &AppState, session: &Session, headers: &HeaderMap) -> Response {
    session.flash_alert(ACCESS_DENIED);
    redirect_to(state, headers, "/")
}

/// `User.find(params[:id])` with `authorize!` (`can :manage, User, account_id:`).
async fn authorized_user(
    state: &AppState,
    auth: &Auth,
    session: &Session,
    headers: &HeaderMap,
    id: &str,
) -> Result<Result<User, Response>, AppError> {
    let Some(user) = users::find(&state.db, api::params::to_i(id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_account_record(user.account_id) {
        return Ok(Err(access_denied(state, session, headers)));
    }
    Ok(Ok(user))
}

// -- index ------------------------------------------------------------------------------

/// The format of `/settings/users(/:status)(.:format)`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Html,
    Csv,
    Json,
    Other,
}

fn path_format(ext: Option<&str>, headers: &HeaderMap) -> Format {
    match ext {
        Some("html") => Format::Html,
        Some("csv") => Format::Csv,
        Some("json") => Format::Json,
        Some(_) => Format::Other,
        None => accept_format(headers),
    }
}

/// `request.format` from the `Accept` header (`respond_to` picks the first acceptable
/// format); browser-like headers (with `*/*` among others) mean HTML.
fn accept_format(headers: &HeaderMap) -> Format {
    let Some(accept) = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .filter(|a| !a.trim().is_empty())
    else {
        return Format::Html;
    };
    let browser_like = regex::Regex::new(r",\s*\*/\*|\*/\*\s*,").expect("valid regex");
    if browser_like.is_match(accept) {
        return Format::Html;
    }
    for mime in accept.split(',') {
        let mime = mime.split(';').next().unwrap_or_default().trim();
        match mime {
            "text/html" | "application/xhtml+xml" | "*/*" => return Format::Html,
            "text/csv" => return Format::Csv,
            "application/json" => return Format::Json,
            _ => {}
        }
    }
    Format::Other
}

/// Splits `archived.csv` into the status and the format (`(.:format)`).
fn split_format(segment: &str) -> (&str, Option<&str>) {
    match segment.rsplit_once('.') {
        Some((name, ext)) => (name, Some(ext)),
        None => (segment, None),
    }
}

/// `GET /settings/users(.:format)`.
pub async fn index(
    State(state): State<AppState>,
    MaybeAuth(auth): MaybeAuth,
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    params: Params,
) -> Result<Response, AppError> {
    let ext = uri
        .path()
        .strip_prefix("/settings/users.")
        .map(str::to_owned);
    let request = Request {
        session: &session,
        headers: &headers,
        uri: &uri,
        params: &params,
    };
    list(&state, auth, &request, None, ext.as_deref()).await
}

/// `GET /settings/users/:status(.:format)`.
pub async fn index_status(
    State(state): State<AppState>,
    MaybeAuth(auth): MaybeAuth,
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    Path(segment): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let (status, ext) = split_format(&segment);
    let request = Request {
        session: &session,
        headers: &headers,
        uri: &uri,
        params: &params,
    };
    list(&state, auth, &request, Some(status), ext).await
}

struct Request<'a> {
    session: &'a Session,
    headers: &'a HeaderMap,
    uri: &'a Uri,
    params: &'a Params,
}

fn text_response(status: StatusCode, content_type: &'static str, body: String) -> Response {
    let mut response = (status, body).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

async fn list(
    state: &AppState,
    auth: Option<Auth>,
    request: &Request<'_>,
    status: Option<&str>,
    ext: Option<&str>,
) -> Result<Response, AppError> {
    let Request {
        session,
        headers,
        uri,
        params,
    } = *request;
    let format = path_format(ext, headers);
    let Some(auth) = auth else {
        // Devise's failure app answers non-navigational formats with 401.
        let message = state.views.t(
            locale::DEFAULT_LOCALE,
            "devise.failure.unauthenticated",
            &[],
        );
        return Ok(match format {
            Format::Html => {
                crate::auth::reject(state, session, &axum::http::Method::GET, uri, headers).await?
            }
            Format::Csv => {
                text_response(StatusCode::UNAUTHORIZED, "text/csv; charset=utf-8", message)
            }
            Format::Json => {
                crate::api::render(StatusCode::UNAUTHORIZED, &json!({ "error": message }))
            }
            Format::Other => {
                api::unprocessable("Signed-out requests for this format are not supported yet")
            }
        });
    };
    match format {
        Format::Html => {}
        Format::Csv => return csv(state, &auth, status).await,
        Format::Json => {
            return Ok(crate::api::render(
                StatusCode::NOT_ACCEPTABLE,
                &json!({ "status": 406 }),
            ));
        }
        Format::Other => {
            return Ok(api::unprocessable(
                "The users list in this format is not supported yet",
            ));
        }
    }
    if let Some(response) = native_unsupported(headers, "The users page") {
        return Ok(response);
    }
    let status = status.filter(|s| !s.is_empty());
    let list = user_list(status);
    let locale = locale::app_locale(state, Some(&auth), None);
    let count = users::count_in_account(&state.db, auth.account.id, list).await?;
    let pager = crate::templates::listings::Pager::new(params, USERS_PER_PAGE, count)?;
    let rows = if pager.in_range {
        users::list_in_account(
            &state.db,
            auth.account.id,
            list,
            Some(pager.limit),
            pager.offset,
        )
        .await?
    } else {
        Vec::new()
    };
    let users_json: Vec<Value> = rows
        .iter()
        .map(|user| {
            let not_self = user.id != auth.user.id;
            json!({
                "id": user.id,
                "initials": initials(user),
                "email": user.email,
                "full_name": user.full_name(),
                "role": user.role,
                "last_session": user.current_sign_in_at.map(|at| crate::l10n::time(
                    state,
                    &auth.account.locale,
                    at,
                    &auth.account.timezone,
                    "short",
                )),
                "can_edit": status.is_none() && user.archived_at.is_none(),
                "can_remove": status != Some("archived") && not_self,
                "can_unarchive": status == Some("archived") && not_self && user.archived_at.is_some(),
            })
        })
        .collect();
    let title = match status {
        Some("archived") => "archived_users",
        Some("integration") => "embedding_users",
        _ => "users",
    };
    let path = match status {
        Some(status) => format!("{USERS_PATH}/{status}"),
        None => USERS_PATH.to_owned(),
    };
    let archived =
        users::count_in_account(&state.db, auth.account.id, UserList::Archived).await? > 0;
    let integration =
        users::count_in_account(&state.db, auth.account.id, UserList::Integration).await? > 0;
    render(
        state,
        session,
        &auth,
        StatusCode::OK,
        "users/index.html",
        json!({
            "status": status,
            "heading": state.views.t(&locale, title, &[]),
            "users": users_json,
            "bottom_links": { "archived": archived, "integration": integration },
            "pagy": pager.json(&path, params),
        }),
    )
}

fn user_list(status: Option<&str>) -> UserList {
    match status {
        Some("archived") => UserList::Archived,
        Some("integration") => UserList::Integration,
        _ => UserList::Active,
    }
}

/// `user.initials.presence || user.email.first.upcase`.
fn initials(user: &User) -> String {
    let initials = user.initials();
    if initials.is_empty() {
        user.email
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default()
    } else {
        initials
    }
}

/// `CSVSafe`: fields starting with a formula character get a `'` prefix.
fn csv_safe(field: &str) -> String {
    if field.starts_with(['-', '=', '+', '@']) {
        format!("'{field}")
    } else {
        field.to_owned()
    }
}

/// Ruby's CSV field quoting (`quote_empty: true`).
fn csv_field(field: Option<&str>) -> String {
    match field {
        None => String::new(),
        Some(field) => {
            let field = csv_safe(field);
            if field.is_empty() || field.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                field
            }
        }
    }
}

/// `Time#to_s` in UTC.
fn csv_time(at: Option<chrono::NaiveDateTime>) -> Option<String> {
    at.map(|at| at.format("%Y-%m-%d %H:%M:%S UTC").to_string())
}

/// `send_data Users.generate_csv(@users)`: every user of the list (not paginated).
async fn csv(state: &AppState, auth: &Auth, status: Option<&str>) -> Result<Response, AppError> {
    let rows = users::list_in_account(
        &state.db,
        auth.account.id,
        user_list(status.filter(|s| !s.is_empty())),
        None,
        0,
    )
    .await?;
    let mut body = String::from(
        "email,first_name,last_name,role,current_sign_in_at,last_sign_in_at,updated_at,created_at\n",
    );
    for user in &rows {
        let fields = [
            Some(user.email.clone()),
            user.first_name.clone(),
            user.last_name.clone(),
            Some(user.role.clone()),
            csv_time(user.current_sign_in_at),
            csv_time(user.last_sign_in_at),
            csv_time(Some(user.updated_at)),
            csv_time(Some(user.created_at)),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f.as_deref())).collect();
        body.push_str(&line.join(","));
        body.push('\n');
    }
    let filename = format!("users-{}.csv", Utc::now().format("%Y-%m-%dT%H:%M:%SZ"));
    let mut response = text_response(StatusCode::OK, "text/csv", body);
    let headers = response.headers_mut();
    if let Ok(value) =
        HeaderValue::from_str(&crate::disk::content_disposition("attachment", &filename))
    {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(
        "content-transfer-encoding",
        HeaderValue::from_static("binary"),
    );
    Ok(response)
}

// -- the user form ----------------------------------------------------------------------

/// The record `users/_form` renders.
pub(crate) struct FormUser {
    pub id: Option<i64>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub otp_required_for_login: bool,
    /// `f.object == current_user`.
    pub current: bool,
}

impl FormUser {
    fn from_user(user: &User, auth: &Auth) -> Self {
        Self {
            id: Some(user.id),
            first_name: user.first_name.clone(),
            last_name: user.last_name.clone(),
            email: Some(user.email.clone()),
            otp_required_for_login: user.otp_required_for_login,
            current: user.id == auth.user.id,
        }
    }
}

async fn form_json(
    state: &AppState,
    locale: &str,
    user: &FormUser,
    errors: &Errors,
) -> Result<Value, AppError> {
    let error = |attr: &str| errors.field_message(&state.views, locale, attr);
    let first_name = input_tag(
        &[
            ("required", Some("required")),
            ("class", Some("base-input w-full")),
            ("dir", Some("auto")),
            ("type", Some("text")),
            ("value", user.first_name.as_deref()),
            ("name", Some("user[first_name]")),
            ("id", Some("user_first_name")),
        ],
        error("first_name").as_deref(),
    );
    let last_name = input_tag(
        &[
            ("required", Some("required")),
            ("class", Some("base-input w-full")),
            ("dir", Some("auto")),
            ("type", Some("text")),
            ("value", user.last_name.as_deref()),
            ("name", Some("user[last_name]")),
            ("id", Some("user_last_name")),
        ],
        error("last_name").as_deref(),
    );
    let email = input_tag(
        &[
            ("required", Some("required")),
            ("class", Some("base-input")),
            ("type", Some("email")),
            ("value", user.email.as_deref()),
            ("name", Some("user[email]")),
            ("id", Some("user_email")),
        ],
        error("email").as_deref(),
    );
    let password = input_tag(
        &[
            ("class", Some("base-input")),
            ("type", Some("password")),
            ("name", Some("user[password]")),
            ("id", Some("user_password")),
        ],
        error("password").as_deref(),
    );
    Ok(json!({
        "id": user.id,
        "first_name_html": first_name,
        "last_name_html": last_name,
        "email_html": email,
        "password_html": password,
        "show_otp": !user.current && user.otp_required_for_login,
        "show_role": !user.current,
        // `f.label :role`: `User.human_attribute_name(:role)`.
        "role_label": state
            .views
            .i18n()
            .translate(locale, "activerecord.attributes.user.role", &[])
            .unwrap_or_else(|| crate::validation::humanize("role")),
        "can_send_emails": user.id.is_some() && crate::mail::can_send_emails(state).await?,
    }))
}

/// `users/new` or `users/edit` in the application layout, or in turbo-rails' frame
/// layout for `Turbo-Frame` requests.
async fn render_form_page(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    headers: &HeaderMap,
    template: &str,
    user: &FormUser,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    let form = form_json(state, &locale, user, &Errors::new("user")).await?;
    crate::templates::folders::render_modal(
        state,
        session,
        auth,
        headers,
        template,
        json!({ "form": form, "frame": turbo_frame_request(headers) }),
    )
}

/// `render turbo_stream: turbo_stream.replace(:modal, template:)` with 422.
async fn form_stream(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    template: &str,
    user: &FormUser,
    errors: &Errors,
) -> Result<Response, AppError> {
    let locale = locale::app_locale(state, Some(auth), None);
    let form = form_json(state, &locale, user, errors).await?;
    let html = state.views.render(
        template,
        json!({
            "layout": "layouts/bare.html",
            "locale": locale,
            "csrf_token": session.csrf_token(),
            "form": form,
        }),
    )?;
    let mut response = turbo_stream_replace("modal", &format!("  {}", html.trim_start()));
    *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(response)
}

// -- new / create -----------------------------------------------------------------------

/// `GET /users/new`: the new user modal, filled from `user[...]`.
pub async fn new(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The new user modal") {
        return Ok(response);
    }
    let attrs = user_params(&params)?;
    let user = FormUser {
        id: None,
        first_name: param(&attrs, "first_name").map(str::to_owned),
        last_name: param(&attrs, "last_name").map(str::to_owned),
        email: param(&attrs, "email").map(str::to_owned),
        otp_required_for_login: param(&attrs, "otp_required_for_login")
            .filter(|v| !v.is_empty())
            .is_some_and(cast_boolean),
        current: false,
    };
    render_form_page(&state, &session, &auth, &headers, "users/new.html", &user).await
}

/// `POST /users`: invites a user, or re-invites an archived user of the account with the
/// same email.
pub async fn create(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    let attrs = user_params(&params)?;
    let first_name = param(&attrs, "first_name");
    let last_name = param(&attrs, "last_name");
    let raw_email = param(&attrs, "email");
    let otp_param = param(&attrs, "otp_required_for_login").filter(|v| !v.is_empty());
    if param(&attrs, "archived_at").is_some_and(|v| !v.is_empty()) {
        return Ok(api::unprocessable(
            "Creating a user with archived_at is not supported yet",
        ));
    }
    if otp_param.is_some_and(cast_boolean) {
        return Ok(api::unprocessable(
            "Creating a user with otp_required_for_login is not supported yet",
        ));
    }
    let new_user = |validated: bool, email: Option<String>| FormUser {
        id: None,
        first_name: if validated {
            strip_attribute(first_name)
        } else {
            first_name.map(str::to_owned)
        },
        last_name: if validated {
            strip_attribute(last_name)
        } else {
            last_name.map(str::to_owned)
        },
        email,
        otp_required_for_login: false,
        current: false,
    };

    let existing = match raw_email {
        Some(email) => users::find_in_account_by_email(&state.db, auth.account.id, email).await?,
        None => None,
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let user_id = if let Some(existing) = existing {
        if existing.archived_at.is_none() {
            let mut errors = Errors::new("user");
            errors.add_literal("email", state.views.t(&locale, "already_exists", &[]));
            return form_stream(
                &state,
                &session,
                &auth,
                "users/new.html",
                &new_user(false, raw_email.map(str::to_owned)),
                &errors,
            )
            .await;
        }
        // The typed password is ignored: the existing record's is blank, so a random one
        // is set.
        let mut errors = Errors::new("user");
        validate_email(&state, &mut errors, &existing.email, false).await?;
        if !errors.is_empty() {
            return Ok(api::unprocessable(
                "Re-inviting a user whose stored email is invalid is not supported yet",
            ));
        }
        let encrypted_password = crate::routes::hash_password(random_hex()).await?;
        users::reinvite(
            &state.db,
            &InvitedUser {
                account_id: auth.account.id,
                first_name: strip_attribute(first_name).as_deref(),
                last_name: strip_attribute(last_name).as_deref(),
                email: &existing.email,
                role: users::ADMIN_ROLE,
                encrypted_password: &encrypted_password,
            },
            existing.id,
        )
        .await?;
        existing.id
    } else {
        let email = normalize_email(raw_email);
        let password = param(&attrs, "password")
            .filter(|p| !blank_str(p))
            .map_or_else(random_hex, str::to_owned);
        let mut errors = Errors::new("user");
        validate_email(
            &state,
            &mut errors,
            email.as_deref().unwrap_or_default(),
            true,
        )
        .await?;
        validate_password_length(&mut errors, &password);
        if !errors.is_empty() {
            return form_stream(
                &state,
                &session,
                &auth,
                "users/new.html",
                &new_user(true, email),
                &errors,
            )
            .await;
        }
        // A blank email is an error above.
        let email = email.unwrap_or_default();
        let encrypted_password = crate::routes::hash_password(password).await?;
        users::insert_invited(
            &state.db,
            &InvitedUser {
                account_id: auth.account.id,
                first_name: strip_attribute(first_name).as_deref(),
                last_name: strip_attribute(last_name).as_deref(),
                email: &email,
                role: users::ADMIN_ROLE,
                encrypted_password: &encrypted_password,
            },
        )
        .await?
    };

    loco_jobs::enqueue(
        &state.db,
        &SendInvitationEmail { user_id },
        EnqueueOptions::default(),
    )
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    session.flash_notice(state.views.t(&locale, "user_has_been_invited", &[]));
    Ok(redirect_back(&state, &headers, USERS_PATH))
}

// -- edit / update / destroy ------------------------------------------------------------

/// `GET /users/:id/edit`.
pub async fn edit(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let user = match authorized_user(&state, &auth, &session, &headers, &id).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    if let Some(response) = native_unsupported(&headers, "The edit user modal") {
        return Ok(response);
    }
    let form = FormUser::from_user(&user, &auth);
    render_form_page(&state, &session, &auth, &headers, "users/edit.html", &form).await
}

/// `PUT`/`PATCH /users/:id`: saves the names, email, two-factor setting and archive state
/// (the password and, for oneself, two-factor and the role are never changed here).
pub async fn update(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let user = match authorized_user(&state, &auth, &session, &headers, &id).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let attrs = user_params(&params)?;
    // `params.dig(:user, :account_id)`: only the current account is accessible.
    if let Some(account_id) = params
        .get("user")
        .and_then(|u| u.get("account_id"))
        .filter(|v| !blank(v))
    {
        let id = api::params::to_i(&ruby_to_s(account_id));
        if id != auth.account.id {
            return Err(AppError::Status(StatusCode::NOT_FOUND));
        }
    }
    let current = user.id == auth.user.id;
    // `user_params.compact_blank`, plus `archived_at` as given (`can?(:create, @user)`).
    let present = |key: &str| param(&attrs, key).filter(|v| !blank_str(v));
    if let Some(value) = attrs.get("archived_at")
        && !value.as_str().is_none_or(blank_str)
    {
        return Ok(api::unprocessable(
            "Setting archived_at to a time is not supported yet",
        ));
    }
    let mut first_name = user.first_name.clone();
    let mut last_name = user.last_name.clone();
    let mut email = user.email.clone();
    let mut otp = user.otp_required_for_login;
    let mut archived_at = user.archived_at;
    if let Some(v) = present("first_name") {
        first_name = Some(v.to_owned());
    }
    if let Some(v) = present("last_name") {
        last_name = Some(v.to_owned());
    }
    // `strip_attributes` runs on every save, assigned or not.
    first_name = strip_attribute(first_name.as_deref());
    last_name = strip_attribute(last_name.as_deref());
    if let Some(v) = present("email") {
        email = normalize_email(Some(v)).unwrap_or_default();
    }
    let mut role = user.role.clone();
    if !current {
        if let Some(v) = present("otp_required_for_login") {
            otp = cast_boolean(v);
        }
        if let Some(v) = present("role") {
            role = v.to_owned();
        }
    }
    if attrs.contains_key("archived_at") {
        archived_at = None;
    }
    let email_changed = email != user.email;
    let mut errors = Errors::new("user");
    validate_email(&state, &mut errors, &email, email_changed).await?;
    if !errors.is_empty() {
        let form = FormUser {
            id: Some(user.id),
            first_name,
            last_name,
            email: Some(email),
            otp_required_for_login: otp,
            current,
        };
        return form_stream(&state, &session, &auth, "users/edit.html", &form, &errors).await;
    }
    let changed = first_name != user.first_name
        || last_name != user.last_name
        || email_changed
        || otp != user.otp_required_for_login
        || archived_at != user.archived_at
        || role != user.role;
    if changed {
        users::update_attributes(
            &state.db,
            user.id,
            &UserAttributes {
                first_name: first_name.as_deref(),
                last_name: last_name.as_deref(),
                email: &email,
                role: &role,
                archived_at,
                otp_required_for_login: otp,
            },
        )
        .await?;
    }
    let locale = locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "user_has_been_updated", &[]));
    Ok(redirect_back(&state, &headers, USERS_PATH))
}

/// `DELETE /users/:id`: archives the user (not oneself).
pub async fn destroy(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let user = match authorized_user(&state, &auth, &session, &headers, &id).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    if user.id == auth.user.id {
        session.flash_notice(state.views.t(&locale, "unable_to_remove_user", &[]));
        return Ok(redirect_to(&state, &headers, USERS_PATH));
    }
    users::archive(&state.db, user.id).await?;
    session.flash_notice(state.views.t(&locale, "user_has_been_removed", &[]));
    Ok(redirect_back(&state, &headers, USERS_PATH))
}

/// `PUT /users/:user_id/send_reset_password`: emails reset instructions unless they were
/// sent in the last ten minutes.
pub async fn send_reset_password(
    State(state): State<AppState>,
    crate::auth::RequireAuth(auth): crate::auth::RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let user = match authorized_user(&state, &auth, &session, &headers, &id).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale = locale::app_locale(&state, Some(&auth), None);
    let recent = user.reset_password_sent_at.is_some_and(|sent| {
        sent > (Utc::now() - chrono::Duration::minutes(RESET_PASSWORD_LIMIT_MINUTES)).naive_utc()
    });
    let key = if recent {
        "email_has_been_sent_already"
    } else {
        crate::routes::passwords::send_reset_password_instructions(&state, &user).await?;
        "an_email_with_password_reset_instructions_has_been_sent"
    };
    session.flash_notice(state.views.t(&locale, key, &[]));
    Ok(redirect_back(&state, &headers, USERS_PATH))
}

// -- the invitation email ---------------------------------------------------------------

/// `UserMailer.invitation_email(user).deliver_later!`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SendInvitationEmail {
    pub user_id: i64,
}

impl Job for SendInvitationEmail {
    const KIND: &'static str = "send_user_invitation_email";
    const QUEUE: &'static str = "mailers";

    type Context = AppState;

    async fn run(self, state: AppState) -> anyhow::Result<()> {
        send_invitation(&state, self.user_id).await
    }
}

/// `UserMailer#invitation_email`: a new reset-password token, and the email in the
/// account's locale, recorded as a `user_invitation` email event.
async fn send_invitation(state: &AppState, user_id: i64) -> anyhow::Result<()> {
    let Some(user) = users::find(&state.db, user_id).await? else {
        anyhow::bail!("user {user_id} not found");
    };
    let Some(account) = users::find_account(&state.db, user.account_id).await? else {
        anyhow::bail!("account of user {user_id} not found");
    };
    let tokens = loco_rails_compat::devise::TokenGenerator::new(&state.config.secret_key_base);
    let (raw, digest) = tokens.generate("reset_password_token");
    users::set_reset_password_token(&state.db, user.id, &digest).await?;

    let url = format!(
        "{}/invitation?{}",
        email_origin(state),
        form_urlencoded::Serializer::new(String::new())
            .append_pair("reset_password_token", &raw)
            .finish()
    );
    let html = crate::mail::apply_direction(state.views.render(
        "user_mailer/invitation_email.html",
        json!({
            "locale": account.locale,
            "first_name": user.first_name.as_deref().filter(|n| !blank_str(n)),
            "account_name": account.name,
            "invitation_url": url,
            "product_name": PRODUCT_NAME,
        }),
    )?);
    let message_uuid = uuid::Uuid::new_v4().to_string();
    let email = Email {
        from: None,
        to: vec![user.friendly_name()],
        cc: Vec::new(),
        bcc: Vec::new(),
        reply_to: None,
        subject: state.views.t(
            &account.locale,
            "you_are_invited_to_product_name",
            &[("product_name", PRODUCT_NAME.to_owned())],
        ),
        html,
        text: None,
        attachments: Vec::new(),
        headers: vec![("X-Message-Uuid".to_owned(), message_uuid.clone())],
    };
    let delivered = state.mailer.deliver(&email).await?;
    crate::mail::record_delivery_for(
        state,
        account.id,
        "user_invitation",
        &message_uuid,
        ("User", user.id),
        &delivered,
    )
    .await;
    Ok(())
}
