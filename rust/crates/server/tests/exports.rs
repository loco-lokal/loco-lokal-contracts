//! Submission exports: `SubmissionsExportController` and `Submissions::GenerateExportFiles`,
//! against the Rails schema. `rust/scripts/parity/exports.py` compares them with Rails.

use std::path::PathBuf;

use axum::{
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use loco_server::{AppState, config::Config, router};
use sqlx::PgPool;
use tower::ServiceExt;

/// `$2a$10$` hash of this password, produced by Rails (rails-compat golden data).
const RAILS_PASSWORD: &str = "correct horse battery staple";
const RAILS_HASH: &str = "$2a$10$m1sgJU6Y01Iybrg3fA2T1er9GZ5iS3D5F9YVAxin0rHeVr2CraJVi";
const PARTY: &str = "aaaaaaaa-0000-4000-8000-000000000001";

fn test_config() -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        database_url: String::new(),
        database_pool_size: 1,
        secret_key_base: "test-secret-key-base".into(),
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
    cookie: Option<String>,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: impl header::AsHeaderName) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

impl Client {
    async fn new(db: PgPool) -> Self {
        loco_db::migrate(&db).await.unwrap();
        let state = AppState::build(test_config(), db).await.unwrap();
        Self {
            app: router(state),
            cookie: None,
        }
    }

    async fn request(&mut self, mut request: Request<Body>) -> Reply {
        if let Some(cookie) = &self.cookie {
            request
                .headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
        }
        let response = self.app.clone().oneshot(request).await.unwrap();
        for value in response.headers().get_all(header::SET_COOKIE) {
            let pair = value.to_str().unwrap().split(';').next().unwrap();
            self.cookie = (!pair.ends_with('=')).then(|| pair.to_owned());
        }
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            headers,
            body: body.to_vec(),
        }
    }

    async fn get(&mut self, uri: &str) -> Reply {
        self.request(Request::get(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn sign_in(&mut self, email: &str) {
        const NEEDLE: &str = "name=\"csrf-token\" content=\"";
        let page = self.get("/sign_in").await.text();
        let start = page.find(NEEDLE).expect("csrf meta tag") + NEEDLE.len();
        let token = page[start..start + page[start..].find('"').unwrap()].to_owned();
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("user[email]", email),
                ("user[password]", RAILS_PASSWORD),
                ("authenticity_token", &token),
            ])
            .finish();
        let reply = self
            .request(
                Request::builder()
                    .method(Method::POST)
                    .uri("/sign_in")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.text());
    }
}

/// An account with an admin, a one-party template and a completed submission whose
/// value starts with a formula character. Returns the template id.
async fn seed(db: &PgPool, email: &str) -> i64 {
    let account: i64 = sqlx::query_scalar(
        "INSERT INTO accounts (name, locale, timezone, uuid, created_at, updated_at)
         VALUES ('Loco', 'en-US', 'UTC', gen_random_uuid()::text, now(), now()) RETURNING id",
    )
    .fetch_one(db)
    .await
    .unwrap();
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO users (account_id, first_name, last_name, email, role, encrypted_password,
                            uuid, created_at, updated_at)
         VALUES ($1, 'Ana', 'Dev', $2, 'admin', $3, gen_random_uuid()::text, now(), now())
         RETURNING id",
    )
    .bind(account)
    .bind(email)
    .bind(RAILS_HASH)
    .fetch_one(db)
    .await
    .unwrap();
    let folder: i64 = sqlx::query_scalar(
        "INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at)
         VALUES ('Default', $1, $2, now(), now()) RETURNING id",
    )
    .bind(user)
    .bind(account)
    .fetch_one(db)
    .await
    .unwrap();
    let fields = format!(
        r#"[{{"uuid":"f1","submitter_uuid":"{PARTY}","name":"Note","type":"text"}},
            {{"uuid":"f2","submitter_uuid":"{PARTY}","type":"number"}}]"#
    );
    let template: i64 = sqlx::query_scalar(
        "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id,
                                created_at, updated_at, source, preferences, folder_id)
         VALUES (md5(random()::text), 'Lease, \"A\"', '[]', $1, $2, $3, $4, now(), now(),
                 'native', '{}', $5) RETURNING id",
    )
    .bind(fields)
    .bind(format!(r#"[{{"name":"Signer","uuid":"{PARTY}"}}]"#))
    .bind(user)
    .bind(account)
    .bind(folder)
    .fetch_one(db)
    .await
    .unwrap();
    let submission: i64 = sqlx::query_scalar(
        "INSERT INTO submissions (template_id, created_by_user_id, created_at, updated_at, source,
                                  submitters_order, slug, preferences, account_id, completed_at)
         VALUES ($1, $2, now(), now(), 'invite', 'random', md5(random()::text), '{}', $3,
                 '2026-03-02 11:00:00') RETURNING id",
    )
    .bind(template)
    .bind(user)
    .bind(account)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO submitters (submission_id, uuid, email, slug, values, completed_at,
                                 created_at, updated_at, name, preferences, metadata, account_id)
         VALUES ($1, $2, 'ann@example.com', md5(random()::text),
                 '{\"f1\":\"=SUM(A1), \\\"x\\\"\",\"f2\":-3}', '2026-03-02 11:00:00', now(), now(),
                 'Ann', '{}', '{}', $3)",
    )
    .bind(submission)
    .bind(PARTY)
    .bind(account)
    .execute(db)
    .await
    .unwrap();
    template
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn exports_csv_and_xlsx(db: PgPool) {
    let template = seed(&db, "ana@example.com").await;
    let mut client = Client::new(db.clone()).await;

    // Signed out: Devise's 401 for CSV, the sign-in redirect for HTML.
    let reply = client
        .get(&format!("/templates/{template}/submissions_export.csv"))
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        reply.header(header::CONTENT_TYPE),
        "text/csv; charset=utf-8"
    );
    let reply = client
        .get(&format!("/templates/{template}/submissions_export/new"))
        .await;
    assert_eq!(reply.status, StatusCode::FOUND);

    client.sign_in("ana@example.com").await;

    let reply = client
        .get(&format!(
            "/templates/{template}/submissions_export?format=csv"
        ))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header(header::CONTENT_TYPE), "text/csv");
    assert_eq!(reply.header("content-transfer-encoding"), "binary");
    assert_eq!(
        reply.header(header::CONTENT_DISPOSITION),
        "attachment; filename=\"Lease%2C %22A%22.csv\"; \
         filename*=UTF-8''Lease%2C%20%22A%22.csv"
    );
    assert_eq!(
        reply.text(),
        "Name,Email,Status,Completed at,Note,Number Field 1\n\
         Ann,ann@example.com,completed,2026-03-02 11:00:00 UTC,\"'=SUM(A1), \"\"x\"\"\",-3\n"
    );

    let reply = client
        .get(&format!("/templates/{template}/submissions_export.xlsx"))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.header(header::CONTENT_TYPE),
        "application/octet-stream"
    );
    assert!(reply.body.starts_with(b"PK\x03\x04"));

    // The modal passes the filters on to both buttons.
    let reply = client
        .get(&format!(
            "/templates/{template}/submissions_export/new?q=ann&status=completed"
        ))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply
            .text()
            .matches("name=\"status\" value=\"completed\"")
            .count(),
        2
    );

    // A search that matches nothing leaves the header row only.
    let reply = client
        .get(&format!(
            "/templates/{template}/submissions_export.csv?q=nobody"
        ))
        .await;
    assert_eq!(reply.text(), "\n");

    // Unported formats answer 422; another account's template redirects home
    // (`CanCan::AccessDenied`).
    let reply = client
        .get(&format!(
            "/templates/{template}/submissions_export?format=json"
        ))
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let other = seed(&db, "other@example.com").await;
    let reply = client
        .get(&format!("/templates/{other}/submissions_export.csv"))
        .await;
    assert_eq!(reply.status, StatusCode::FOUND);
    assert_eq!(reply.header(header::LOCATION), "http://localhost:3000/");
}
