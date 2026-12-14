//! `loco_db::migrate`: creating the schema on an empty database, and taking over a
//! database Rails migrated.

use loco_db::{Baseline, EXPECTED_SCHEMA_VERSION, MigrateError, migrate, schema_version};
use sqlx::PgPool;

async fn sqlx_versions(db: &PgPool) -> Vec<i64> {
    sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(db)
        .await
        .unwrap()
}

fn all_versions() -> Vec<i64> {
    loco_db::MIGRATOR.iter().map(|m| m.version).collect()
}

async fn table_exists(db: &PgPool, name: &str) -> bool {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(format!("public.{name}"))
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn creates_the_schema_on_an_empty_database(db: PgPool) {
    assert_eq!(migrate(&db).await.unwrap(), Baseline::Applied);

    assert_eq!(
        schema_version(&db).await.unwrap(),
        Some(EXPECTED_SCHEMA_VERSION)
    );
    for table in [
        "users",
        "access_tokens",
        "submitters",
        "active_storage_blobs",
    ] {
        assert!(table_exists(&db, table).await, "{table}");
    }
    assert!(table_exists(&db, "rust_jobs").await);
    assert!(table_exists(&db, "rust_sessions").await);
    assert_eq!(sqlx_versions(&db).await, all_versions());
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM rust_jobs")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(jobs, 0);

    assert_eq!(migrate(&db).await.unwrap(), Baseline::Applied);
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn takes_over_a_database_rails_migrated(db: PgPool) {
    assert!(!table_exists(&db, "rust_jobs").await);

    assert_eq!(migrate(&db).await.unwrap(), Baseline::AdoptedRailsSchema);

    assert_eq!(sqlx_versions(&db).await, all_versions());
    assert!(table_exists(&db, "rust_jobs").await);
    assert!(table_exists(&db, "rust_sessions").await);
    // The baseline is recorded as applied, not run again.
    let (success, checksum): (bool, Vec<u8>) =
        sqlx::query_as("SELECT success, checksum FROM _sqlx_migrations WHERE version = $1")
            .bind(EXPECTED_SCHEMA_VERSION)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(success);
    let baseline = loco_db::MIGRATOR
        .iter()
        .find(|m| m.version == EXPECTED_SCHEMA_VERSION)
        .unwrap();
    assert_eq!(checksum, baseline.checksum.as_ref());

    assert_eq!(migrate(&db).await.unwrap(), Baseline::Applied);
}

/// A database the Rust server already ran on before the baseline existed: the Rust-only
/// tables are there, the baseline is not recorded.
#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts(
            "20261025120002_rails_schema_baseline",
            "20261107000001_create_rust_jobs",
            "20261107000002_create_rust_sessions"
        )
    )
)]
async fn takes_over_a_database_with_the_rust_tables(db: PgPool) {
    {
        use sqlx::migrate::Migrate;
        let mut conn = db.acquire().await.unwrap();
        conn.ensure_migrations_table("_sqlx_migrations")
            .await
            .unwrap();
    }
    for m in loco_db::MIGRATOR
        .iter()
        .filter(|m| [20_261_107_000_001, 20_261_107_000_002].contains(&m.version))
    {
        sqlx::query("INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES ($1, $2, true, $3, 0)")
            .bind(m.version)
            .bind(&*m.description)
            .bind(&*m.checksum)
            .execute(&db)
            .await
            .unwrap();
    }

    assert_eq!(migrate(&db).await.unwrap(), Baseline::AdoptedRailsSchema);
    assert_eq!(sqlx_versions(&db).await, all_versions());
}

#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn refuses_a_rails_database_at_another_version(db: PgPool) {
    sqlx::query("DELETE FROM schema_migrations WHERE version = '20261025120002'")
        .execute(&db)
        .await
        .unwrap();

    let err = migrate(&db).await.unwrap_err();
    assert!(
        matches!(
            err,
            MigrateError::RailsVersion {
                found: Some(20_261_025_120_001),
                expected: EXPECTED_SCHEMA_VERSION
            }
        ),
        "{err}"
    );
    assert!(!table_exists(&db, "rust_jobs").await);

    // A Rails migration newer than the baseline is refused too.
    sqlx::query("INSERT INTO schema_migrations VALUES ('20261025120002'), ('20261201000000')")
        .execute(&db)
        .await
        .unwrap();
    assert!(matches!(
        migrate(&db).await.unwrap_err(),
        MigrateError::RailsVersion {
            found: Some(20_261_201_000_000),
            ..
        }
    ));

    // The failed attempts released the migration lock.
    sqlx::query("DELETE FROM schema_migrations WHERE version = '20261201000000'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(migrate(&db).await.unwrap(), Baseline::AdoptedRailsSchema);
}

/// Sidekiq's scheduled `ProcessSubmissionExpiredJob`s stay in Redis: taking over schedules
/// them again for submissions that can still expire.
#[sqlx::test(
    migrations = false,
    fixtures(
        path = "../../../migrations",
        scripts("20261025120002_rails_schema_baseline")
    )
)]
async fn schedules_the_pending_expirations_rails_had(db: PgPool) {
    sqlx::query(
        "INSERT INTO accounts (id, name, timezone, locale, uuid, created_at, updated_at)
         VALUES (1, 'A', 'UTC', 'en-US', 'u1', now(), now())",
    )
    .execute(&db)
    .await
    .unwrap();
    // 1: expires later; 2: expired; 3: archived; 4: completed; 5: no expire_at.
    sqlx::query(
        "INSERT INTO submissions
           (id, account_id, source, submitters_order, slug, preferences, created_at, updated_at,
            expire_at, archived_at, completed_at)
         VALUES
           (1, 1, 'api', 'random', 's1', '{}', now(), now(), '2999-01-02 03:04:05.678', NULL, NULL),
           (2, 1, 'api', 'random', 's2', '{}', now(), now(), '2001-01-01 00:00:00', NULL, NULL),
           (3, 1, 'api', 'random', 's3', '{}', now(), now(), '2999-01-01 00:00:00', now(), NULL),
           (4, 1, 'api', 'random', 's4', '{}', now(), now(), '2999-01-01 00:00:00', NULL, now()),
           (5, 1, 'api', 'random', 's5', '{}', now(), now(), NULL, NULL, NULL)",
    )
    .execute(&db)
    .await
    .unwrap();

    migrate(&db).await.unwrap();

    let jobs: Vec<(
        String,
        String,
        serde_json::Value,
        i32,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as("SELECT queue, kind, payload, max_attempts, run_at FROM rust_jobs")
        .fetch_all(&db)
        .await
        .unwrap();
    let expire_at = chrono::NaiveDate::from_ymd_opt(2999, 1, 2)
        .unwrap()
        .and_hms_milli_opt(3, 4, 5, 678)
        .unwrap()
        .and_utc();
    assert_eq!(
        jobs,
        [(
            "default".to_owned(),
            "process_submission_expired".to_owned(),
            serde_json::json!({ "submission_id": 1, "expire_at": expire_at.timestamp() }),
            25,
            expire_at,
        )]
    );
}
