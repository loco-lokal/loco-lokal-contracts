//! `ProcessSubmissionExpiredJob` against the Rails schema: scheduled on `rust_jobs` at the
//! submission's `expire_at`, it enqueues the `submission.expired` webhooks unless the
//! submission no longer expires then. `rust/scripts/parity/webhooks.py` compares the
//! delivered webhooks with Rails.

use std::path::PathBuf;

use chrono::{NaiveDateTime, Utc};
use loco_server::{
    AppState,
    config::Config,
    expiration::{self, ProcessSubmissionExpired},
    job_registry,
};
use sqlx::PgPool;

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

/// An account subscribed to `submission.expired`, a template, and a one-party submission
/// expiring at `expire_at`. Returns the submission id.
async fn seed(db: &PgPool, expire_at: NaiveDateTime) -> i64 {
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
         VALUES ($1, 'Ana', 'Dev', md5(random()::text) || '@example.com', 'admin', 'x',
                 gen_random_uuid()::text, now(), now())
         RETURNING id",
    )
    .bind(account)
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
    let template: i64 = sqlx::query_scalar(
        "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id,
                                created_at, updated_at, source, preferences, folder_id)
         VALUES (md5(random()::text), 'Lease', '[]', '[]', $1, $2, $3, now(), now(),
                 'native', '{}', $4) RETURNING id",
    )
    .bind(format!(r#"[{{"name":"Signer","uuid":"{PARTY}"}}]"#))
    .bind(user)
    .bind(account)
    .bind(folder)
    .fetch_one(db)
    .await
    .unwrap();
    let submission: i64 = sqlx::query_scalar(
        "INSERT INTO submissions (template_id, created_by_user_id, created_at, updated_at, source,
                                  submitters_order, slug, preferences, account_id, expire_at)
         VALUES ($1, $2, now(), now(), 'api', 'random', md5(random()::text), '{}', $3, $4)
         RETURNING id",
    )
    .bind(template)
    .bind(user)
    .bind(account)
    .bind(expire_at)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO submitters (submission_id, uuid, email, slug, values, created_at,
                                 updated_at, preferences, metadata, account_id)
         VALUES ($1, $2, 'ann@example.com', md5(random()::text), '{}', now(), now(), '{}',
                 '{}', $3)",
    )
    .bind(submission)
    .bind(PARTY)
    .bind(account)
    .execute(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO webhook_urls (account_id, url, events, sha1, created_at, updated_at,
                                   secret, hmac_secret)
         VALUES ($1, 'x', '[\"submission.expired\"]', md5(random()::text), now(), now(),
                 'x', 'x')",
    )
    .bind(account)
    .execute(db)
    .await
    .unwrap();
    submission
}

async fn state(db: &PgPool) -> AppState {
    loco_db::migrate(db).await.unwrap();
    AppState::build(test_config(), db.clone()).await.unwrap()
}

/// Runs every job that is due; returns the event types of the webhooks they enqueued.
async fn run_due(db: &PgPool, state: &AppState) -> Vec<String> {
    let registry = job_registry();
    let config = loco_jobs::WorkerConfig {
        queues: vec!["default".into()],
        ..loco_jobs::WorkerConfig::default()
    };
    while registry.work_one(db, state, &config, "t").await.unwrap() {}
    sqlx::query_scalar(
        "SELECT payload->>'event_type' FROM rust_jobs WHERE kind = 'send_webhook' ORDER BY id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

fn past() -> NaiveDateTime {
    (Utc::now() - chrono::Duration::seconds(5)).naive_utc()
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn sends_the_expired_webhook_when_due(db: PgPool) {
    let state = state(&db).await;
    // Whole seconds: Postgres keeps microseconds.
    let future = chrono::DateTime::from_timestamp(Utc::now().timestamp() + 3600, 0)
        .unwrap()
        .naive_utc();
    let submission = seed(&db, future).await;

    expiration::schedule(&state, submission, future)
        .await
        .unwrap();
    // Not due yet.
    assert_eq!(run_due(&db, &state).await, Vec::<String>::new());
    let (run_at, payload): (chrono::DateTime<Utc>, serde_json::Value) =
        sqlx::query_as("SELECT run_at, payload FROM rust_jobs WHERE kind = $1")
            .bind("process_submission_expired")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(run_at.naive_utc(), future);
    assert_eq!(
        payload,
        serde_json::json!({
            "submission_id": submission,
            "expire_at": future.and_utc().timestamp(),
        })
    );

    sqlx::query("UPDATE rust_jobs SET run_at = now()")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(run_due(&db, &state).await, ["submission.expired"]);
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn skips_submissions_that_no_longer_expire_then(db: PgPool) {
    let state = state(&db).await;

    // Each case changes one thing after scheduling the job; none sends the webhook.
    let cases = [
        "UPDATE submissions SET archived_at = now() WHERE id = $1",
        "UPDATE submissions SET completed_at = now() WHERE id = $1",
        "UPDATE submissions SET expire_at = expire_at + interval '1 day' WHERE id = $1",
        "UPDATE submissions SET expire_at = NULL WHERE id = $1",
        "UPDATE submitters SET declined_at = now() WHERE submission_id = $1",
        "UPDATE templates SET archived_at = now()
         WHERE id = (SELECT template_id FROM submissions WHERE id = $1)",
        // The submission is gone.
        "WITH gone AS (DELETE FROM submitters WHERE submission_id = $1)
         DELETE FROM submissions WHERE id = $1",
    ];
    for sql in cases {
        let at = past();
        let submission = seed(&db, at).await;
        expiration::schedule(&state, submission, at).await.unwrap();
        sqlx::query(sql)
            .bind(submission)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(run_due(&db, &state).await, Vec::<String>::new(), "{sql}");
    }

    // Without `expire_at` in the payload (as `perform_at` from elsewhere), the time is
    // not checked.
    let submission = seed(&db, past()).await;
    sqlx::query("UPDATE submissions SET expire_at = NULL WHERE id = $1")
        .bind(submission)
        .execute(&db)
        .await
        .unwrap();
    loco_jobs::enqueue(
        &db,
        &ProcessSubmissionExpired {
            submission_id: submission,
            expire_at: None,
        },
        loco_jobs::EnqueueOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(run_due(&db, &state).await, ["submission.expired"]);
}
