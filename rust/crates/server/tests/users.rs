//! Users, the profile and two-factor setup: `UsersController`, `ProfileController` and
//! `MfaSetupController`, against the Rails schema.

use std::path::PathBuf;

use axum::{
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use loco_rails_compat::devise::Totp;
use loco_server::{AppState, config::Config, router};
use sqlx::PgPool;
use tower::ServiceExt;

const SECRET_KEY_BASE: &str = "test-secret-key-base";
/// `$2a$10$` hash of this password, produced by Rails (rails-compat golden data).
const RAILS_PASSWORD: &str = "correct horse battery staple";
const RAILS_HASH: &str = "$2a$10$m1sgJU6Y01Iybrg3fA2T1er9GZ5iS3D5F9YVAxin0rHeVr2CraJVi";

fn test_config() -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        database_url: String::new(),
        database_pool_size: 1,
        secret_key_base: SECRET_KEY_BASE.into(),
        encryption_secret: None,
        workdir: tempfile::tempdir().unwrap().keep(),
        app_url: None,
        app_root: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")),
        production: false,
        job_concurrency: 0,
        force_ssl: false,
        pdf_format: String::new(),
        certs: serde_json::Map::new(),
    }
}

struct Client {
    app: axum::Router,
    state: AppState,
    cookie: Option<String>,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Reply {
    fn location(&self) -> &str {
        self.headers
            .get(header::LOCATION)
            .map_or("", |v| v.to_str().unwrap())
    }

    /// The first `authenticity_token` on the page.
    fn csrf(&self) -> String {
        const NEEDLE: &str = "name=\"csrf-token\" content=\"";
        let start = self.body.find(NEEDLE).expect("csrf meta tag") + NEEDLE.len();
        let end = self.body[start..].find('"').unwrap();
        self.body[start..start + end].to_owned()
    }
}

impl Client {
    async fn new(db: PgPool) -> Self {
        let _ = tracing_subscriber::fmt().with_test_writer().try_init();
        loco_db::migrate(&db).await.unwrap();
        let state = AppState::build(test_config(), db).await.unwrap();
        Self {
            app: router(state.clone()),
            state,
            cookie: None,
        }
    }

    async fn request(&mut self, request: Request<Body>) -> Reply {
        let mut request = request;
        if let Some(cookie) = &self.cookie {
            request
                .headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
        }
        let response = self.app.clone().oneshot(request).await.unwrap();

        for value in response.headers().get_all(header::SET_COOKIE) {
            let pair = value
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned();
            self.cookie = if pair.ends_with('=') {
                None
            } else {
                Some(pair)
            };
        }

        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    async fn get(&mut self, uri: &str) -> Reply {
        self.request(Request::get(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn form(&mut self, method: Method, uri: &str, fields: &[(&str, &str)]) -> Reply {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        self.request(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
    }

    /// Loads `page` for a CSRF token, then posts the form with it.
    async fn submit(&mut self, page: &str, uri: &str, fields: &[(&str, &str)]) -> Reply {
        let token = self.get(page).await.csrf();
        let mut fields = fields.to_vec();
        fields.push(("authenticity_token", &token));
        self.form(Method::POST, uri, &fields).await
    }
}

async fn insert_account(db: &PgPool, locale: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO accounts (name, locale, timezone, uuid, created_at, updated_at)
         VALUES ('Loco', $1, 'Berlin', gen_random_uuid()::text, now(), now()) RETURNING id",
    )
    .bind(locale)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn insert_user(db: &PgPool, account_id: i64, email: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO users (account_id, first_name, last_name, email, role, encrypted_password,
                            uuid, created_at, updated_at)
         VALUES ($1, 'Ana', 'Dev', $2, 'admin', $3, gen_random_uuid()::text, now(), now())
         RETURNING id",
    )
    .bind(account_id)
    .bind(email)
    .bind(RAILS_HASH)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn sign_in(client: &mut Client, email: &str, password: &str) -> Reply {
    client
        .submit(
            "/sign_in",
            "/sign_in",
            &[("user[email]", email), ("user[password]", password)],
        )
        .await
}

impl Client {
    /// The flash on the next page.
    async fn flash(&mut self) -> String {
        let page = self.get("/settings").await;
        let start = page.body.find("<flash-message").unwrap_or(0);
        let end = page.body[start..]
            .find("</flash-message>")
            .map_or(start, |i| start + i);
        page.body[start..end].to_owned()
    }
}

/// Pretends a reset was requested (`send_reset_password_instructions`).
async fn set_reset_token(db: &PgPool, email: &str) {
    sqlx::query(
        "UPDATE users SET reset_password_token = 'digest',
                          reset_password_sent_at = now() AT TIME ZONE 'UTC' WHERE email = $1",
    )
    .bind(email)
    .execute(db)
    .await
    .unwrap();
}

/// Whether `reset_password_token` and `reset_password_sent_at` are set.
async fn reset_token(db: &PgPool, email: &str) -> (bool, bool) {
    sqlx::query_as(
        "SELECT reset_password_token IS NOT NULL, reset_password_sent_at IS NOT NULL
         FROM users WHERE email = $1",
    )
    .bind(email)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn user_row(db: &PgPool, email: &str) -> Option<(String, String, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT first_name, last_name, archived_at::text, otp_required_for_login FROM users
         WHERE email = $1",
    )
    .bind(email)
    .fetch_optional(db)
    .await
    .unwrap()
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn invites_lists_edits_and_archives_users(db: PgPool) {
    let account_id = insert_account(&db, "en-US").await;
    let admin_id = insert_user(&db, account_id, "ana@example.test").await;
    let ben_id = insert_user(&db, account_id, "ben@example.test").await;
    let other_account = insert_account(&db, "en-US").await;
    let other_id = insert_user(&db, other_account, "olga@example.test").await;
    let mut client = Client::new(db.clone()).await;
    sign_in(&mut client, "ana@example.test", RAILS_PASSWORD).await;

    let list = client.get("/settings/users").await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("ben@example.test"));
    assert!(!list.body.contains("olga@example.test"));
    assert!(list.body.contains(&format!("/users/{ben_id}/edit")));

    let csv = client.get("/settings/users.csv").await;
    assert_eq!(csv.headers[header::CONTENT_TYPE], "text/csv");
    assert!(csv.body.starts_with(
        "email,first_name,last_name,role,current_sign_in_at,last_sign_in_at,updated_at,created_at\n"
    ));
    assert!(csv.body.contains("ben@example.test,Ana,Dev,admin,"));

    let invited = client
        .submit(
            "/users/new",
            "/users",
            &[
                ("user[first_name]", "Cleo"),
                ("user[last_name]", "New"),
                ("user[email]", " Cleo@Example.TEST "),
                ("user[role]", "admin"),
            ],
        )
        .await;
    assert_eq!(invited.status, StatusCode::FOUND);
    assert!(invited.location().ends_with("/settings/users"));
    assert!(client.flash().await.contains("User has been invited"));
    assert_eq!(
        user_row(&db, "cleo@example.test").await,
        Some(("Cleo".into(), "New".into(), None, false))
    );
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM rust_jobs WHERE kind = 'send_user_invitation_email'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(jobs, 1);

    let taken = client
        .submit(
            "/users/new",
            "/users",
            &[
                ("user[first_name]", "Ben"),
                ("user[email]", "ben@example.test"),
            ],
        )
        .await;
    assert_eq!(taken.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        taken
            .body
            .starts_with(r#"<turbo-stream action="replace" target="modal">"#)
    );
    assert!(taken.body.contains("Email already exists."));

    let invalid = client
        .submit("/users/new", "/users", &[("user[email]", "bad email@x")])
        .await;
    assert!(invalid.body.contains("Email is invalid\n"));

    let updated = client
        .submit(
            "/settings/users",
            &format!("/users/{ben_id}"),
            &[
                ("_method", "patch"),
                ("user[first_name]", "Benedict"),
                ("user[last_name]", ""),
                ("user[password]", "ignored-password"),
            ],
        )
        .await;
    assert_eq!(updated.status, StatusCode::FOUND);
    assert_eq!(
        user_row(&db, "ben@example.test").await,
        Some(("Benedict".into(), "Dev".into(), None, false))
    );

    let denied = client
        .submit(
            "/settings/users",
            &format!("/users/{other_id}"),
            &[("_method", "delete")],
        )
        .await;
    assert_eq!(denied.status, StatusCode::FOUND);
    assert!(
        client
            .flash()
            .await
            .contains("You are not authorized to access this page.")
    );

    let removed = client
        .submit(
            "/settings/users",
            &format!("/users/{ben_id}"),
            &[("_method", "delete")],
        )
        .await;
    assert_eq!(removed.status, StatusCode::FOUND);
    assert!(user_row(&db, "ben@example.test").await.unwrap().2.is_some());
    let archived = client.get("/settings/users/archived").await;
    assert!(archived.body.contains("ben@example.test"));
    assert!(
        archived
            .body
            .contains(r#"<input type="hidden" name="user[archived_at]" />"#)
    );

    let unarchived = client
        .submit(
            "/settings/users/archived",
            &format!("/users/{ben_id}"),
            &[("_method", "put"), ("user[archived_at]", "")],
        )
        .await;
    assert_eq!(unarchived.status, StatusCode::FOUND);
    assert!(user_row(&db, "ben@example.test").await.unwrap().2.is_none());

    let own = client
        .submit(
            "/settings/users",
            &format!("/users/{admin_id}"),
            &[("_method", "delete")],
        )
        .await;
    assert!(own.location().ends_with("/settings/users"));
    assert!(client.flash().await.contains("Unable to remove user"));
    assert!(user_row(&db, "ana@example.test").await.unwrap().2.is_none());
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn changes_contact_details_and_the_password(db: PgPool) {
    let account_id = insert_account(&db, "en-US").await;
    insert_user(&db, account_id, "ana@example.test").await;
    insert_user(&db, account_id, "ben@example.test").await;
    let mut client = Client::new(db.clone()).await;
    sign_in(&mut client, "ana@example.test", RAILS_PASSWORD).await;

    let taken = client
        .submit(
            "/settings/profile",
            "/settings/profile/update_contact",
            &[("_method", "patch"), ("user[email]", "BEN@example.test")],
        )
        .await;
    assert_eq!(taken.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(taken.body.contains(r#"value="ben@example.test""#));
    assert!(taken.body.contains("Email has already been taken"));

    // Recoverable's `clear_reset_password_token`: a changed email clears the reset token,
    // other changes keep it.
    set_reset_token(&db, "ana@example.test").await;
    let name_only = client
        .submit(
            "/settings/profile",
            "/settings/profile/update_contact",
            &[
                ("_method", "patch"),
                ("user[first_name]", "Ana"),
                ("user[email]", "ANA@example.test"),
            ],
        )
        .await;
    assert_eq!(name_only.status, StatusCode::FOUND);
    assert_eq!(reset_token(&db, "ana@example.test").await, (true, true));

    let contact = client
        .submit(
            "/settings/profile",
            "/settings/profile/update_contact",
            &[
                ("_method", "patch"),
                ("user[first_name]", "Anna"),
                ("user[email]", "anna@example.test"),
            ],
        )
        .await;
    assert_eq!(contact.status, StatusCode::FOUND);
    assert!(user_row(&db, "anna@example.test").await.is_some());
    assert_eq!(reset_token(&db, "anna@example.test").await, (false, false));
    set_reset_token(&db, "anna@example.test").await;

    let wrong = client
        .submit(
            "/settings/profile",
            "/settings/profile/update_password",
            &[
                ("_method", "patch"),
                ("user[password]", "new-password"),
                ("user[password_confirmation]", "other"),
                ("user[current_password]", "wrong"),
            ],
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong
            .body
            .contains("Password confirmation doesn&#39;t match Password")
    );
    assert!(wrong.body.contains("Current password is invalid"));
    assert_eq!(reset_token(&db, "anna@example.test").await, (true, true));

    let changed = client
        .submit(
            "/settings/profile",
            "/settings/profile/update_password",
            &[
                ("_method", "patch"),
                ("user[password]", "new-password"),
                ("user[password_confirmation]", "new-password"),
                ("user[current_password]", RAILS_PASSWORD),
            ],
        )
        .await;
    assert_eq!(changed.status, StatusCode::FOUND);
    assert_eq!(reset_token(&db, "anna@example.test").await, (false, false));
    // `bypass_sign_in`: the session survives the new password.
    assert_eq!(client.get("/settings/profile").await.status, StatusCode::OK);
    let mut fresh = Client::new(db.clone()).await;
    let signed_in = sign_in(&mut fresh, "anna@example.test", "new-password").await;
    assert_eq!(signed_in.status, StatusCode::SEE_OTHER);
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn sets_up_and_removes_two_factor_authentication(db: PgPool) {
    let account_id = insert_account(&db, "en-US").await;
    let user_id = insert_user(&db, account_id, "ana@example.test").await;
    let mut client = Client::new(db.clone()).await;
    sign_in(&mut client, "ana@example.test", RAILS_PASSWORD).await;

    let page = client.get("/mfa_setup/new").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"shape-rendering="crispEdges" class="md:w-80 md:h-80 my-4 mx-auto""#)
    );
    let encrypted: String = sqlx::query_scalar("SELECT otp_secret FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    let secret = client.state.secrets.encryptor.decrypt(&encrypted).unwrap();
    let totp = Totp::new(&secret).unwrap();
    let now = chrono::Utc::now().timestamp();

    let wrong_code = if totp.at(now) == "000000" {
        "111111"
    } else {
        "000000"
    };
    let wrong = client
        .submit(
            "/settings/profile",
            "/mfa_setup",
            &[("otp_attempt", wrong_code)],
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong
            .body
            .starts_with(r#"<turbo-stream action="replace" target="mfa_form">"#)
    );
    assert!(wrong.body.contains("Code is invalid"));

    let code = totp.at(now);
    let enabled = client
        .submit("/settings/profile", "/mfa_setup", &[("otp_attempt", &code)])
        .await;
    assert_eq!(enabled.status, StatusCode::FOUND);
    assert!(user_row(&db, "ana@example.test").await.unwrap().3);
    let again = client.get("/mfa_setup/new").await;
    assert!(again.location().ends_with('/'));

    let wrong = client
        .submit(
            "/settings/profile",
            "/mfa_setup",
            &[("_method", "delete"), ("otp_attempt", wrong_code)],
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    let attempts: i32 = sqlx::query_scalar("SELECT failed_attempts FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(attempts, 1);

    // `consume_otp!` takes one code per timestep, so pretend the last one was earlier.
    sqlx::query("UPDATE users SET consumed_timestep = consumed_timestep - 1 WHERE id = $1")
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();
    let next = totp.at(chrono::Utc::now().timestamp());
    let removed = client
        .submit(
            "/settings/profile",
            "/mfa_setup",
            &[("_method", "delete"), ("otp_attempt", &next)],
        )
        .await;
    assert_eq!(removed.status, StatusCode::FOUND);
    let (required, secret): (bool, Option<String>) =
        sqlx::query_as("SELECT otp_required_for_login, otp_secret FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(!required);
    assert!(secret.is_none());
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn stores_the_matched_otp_timestep_and_rejects_its_replay(db: PgPool) {
    let account_id = insert_account(&db, "en-US").await;
    let user_id = insert_user(&db, account_id, "ana@example.test").await;
    let mut client = Client::new(db.clone()).await;
    sign_in(&mut client, "ana@example.test", RAILS_PASSWORD).await;
    assert_eq!(client.get("/mfa_setup/new").await.status, StatusCode::OK);
    let encrypted: String = sqlx::query_scalar("SELECT otp_secret FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    let secret = client.state.secrets.encryptor.decrypt(&encrypted).unwrap();
    let totp = Totp::new(&secret).unwrap();

    // A code from 60 s ahead (`drift_ahead: 60`) is accepted, and its step is stored.
    let ahead = chrono::Utc::now().timestamp() + 60;
    let code = totp.at(ahead);
    let enabled = client
        .submit("/settings/profile", "/mfa_setup", &[("otp_attempt", &code)])
        .await;
    assert_eq!(enabled.status, StatusCode::FOUND);
    let consumed = consumed_timestep(&db, user_id).await;
    assert_eq!(consumed.map(i64::from), Some(ahead.div_euclid(30)));

    // Replaying it, or using the current step's (earlier) code, fails.
    for replay in [code, totp.at(chrono::Utc::now().timestamp())] {
        let rejected = client
            .submit(
                "/settings/profile",
                "/mfa_setup",
                &[("_method", "delete"), ("otp_attempt", &replay)],
            )
            .await;
        assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(user_row(&db, "ana@example.test").await.unwrap().3);
    assert_eq!(consumed_timestep(&db, user_id).await, consumed);
}

async fn consumed_timestep(db: &PgPool, user_id: i64) -> Option<i32> {
    sqlx::query_scalar("SELECT consumed_timestep FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn admin_email_changes_and_reinvites_clear_the_reset_token(db: PgPool) {
    let account_id = insert_account(&db, "en-US").await;
    insert_user(&db, account_id, "ana@example.test").await;
    let ben_id = insert_user(&db, account_id, "ben@example.test").await;
    let mut client = Client::new(db.clone()).await;
    sign_in(&mut client, "ana@example.test", RAILS_PASSWORD).await;

    set_reset_token(&db, "ben@example.test").await;
    let renamed = client
        .submit(
            "/settings/users",
            &format!("/users/{ben_id}"),
            &[("_method", "patch"), ("user[first_name]", "Benedict")],
        )
        .await;
    assert_eq!(renamed.status, StatusCode::FOUND);
    assert_eq!(reset_token(&db, "ben@example.test").await, (true, true));

    let new_email = client
        .submit(
            "/settings/users",
            &format!("/users/{ben_id}"),
            &[("_method", "patch"), ("user[email]", "benny@example.test")],
        )
        .await;
    assert_eq!(new_email.status, StatusCode::FOUND);
    assert_eq!(reset_token(&db, "benny@example.test").await, (false, false));

    set_reset_token(&db, "benny@example.test").await;
    sqlx::query("UPDATE users SET archived_at = now() WHERE id = $1")
        .bind(ben_id)
        .execute(&db)
        .await
        .unwrap();
    let reinvited = client
        .submit(
            "/users/new",
            "/users",
            &[
                ("user[first_name]", "Ben"),
                ("user[email]", "benny@example.test"),
            ],
        )
        .await;
    assert_eq!(reinvited.status, StatusCode::FOUND);
    assert_eq!(reset_token(&db, "benny@example.test").await, (false, false));
}
