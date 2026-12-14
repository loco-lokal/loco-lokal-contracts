//! Database access over the PostgreSQL schema Rails built (`db/schema.rb`).
//!
//! `rust/migrations` owns the schema: its first migration is the Rails schema as a baseline,
//! and later changes are new migrations there. Queries use `sqlx` compile-time checking
//! against a migrated database, or the offline data in `rust/.sqlx/` when
//! `SQLX_OFFLINE=true`.

pub mod destroy;
mod json_text;
pub mod otp;
pub mod records;
pub mod search;
pub mod sessions;
pub mod settings;
pub mod signing;
pub mod submissions;
pub mod templates;
pub mod users;
pub mod webhooks;

pub use json_text::JsonText;

use std::time::Duration;

pub use sqlx::{PgConnection, PgPool};

/// `rust/migrations`: the Rails schema baseline, then the Rust-only tables (the job queue
/// and sessions) and later changes.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// The last Rails migration (`db/schema.rb`), which is also the version of the baseline
/// migration (`rust/migrations/20261025120002_rails_schema_baseline.sql`).
#[allow(clippy::inconsistent_digit_grouping)] // grouped like the Rails version YYYY_MM_DD_HHMMSS
pub const EXPECTED_SCHEMA_VERSION: i64 = 2026_10_25_120_002;

/// What [`migrate`] did with the Rails schema baseline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Baseline {
    /// Recorded as applied before (or created now, on an empty database).
    Applied,
    /// The database was migrated by Rails: the baseline was recorded as applied without
    /// running it.
    AdoptedRailsSchema,
}

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(
        "the database was migrated by Rails to version {found:?}, but the Rust server \
         takes over at version {expected}; run the Rails migrations up to {expected} first"
    )]
    RailsVersion { found: Option<i64>, expected: i64 },
}

/// Brings the database up to date with `rust/migrations`.
///
/// On an empty database, the baseline migration creates the Rails schema. On a database
/// that Rails has migrated (it has `schema_migrations` but sqlx has not recorded the
/// baseline), the baseline is recorded as applied without running it, provided Rails got
/// exactly to [`EXPECTED_SCHEMA_VERSION`]; then the remaining migrations run.
pub async fn migrate(db: &PgPool) -> Result<Baseline, MigrateError> {
    use sqlx::migrate::Migrate;

    let mut conn = db.acquire().await?;
    // The migrator takes the same session-level advisory lock again (PostgreSQL's advisory
    // locks are re-entrant), so checking and recording the baseline cannot race another
    // booting server.
    conn.lock().await?;
    match migrate_locked(&mut conn).await {
        Ok(baseline) => {
            conn.unlock().await?;
            Ok(baseline)
        }
        Err(err) => {
            // A failed migration can leave the migrator's own lock held; closing the
            // connection releases every lock of its session.
            let _ = conn.close().await;
            Err(err)
        }
    }
}

async fn migrate_locked(conn: &mut PgConnection) -> Result<Baseline, MigrateError> {
    use sqlx::migrate::Migrate;

    conn.ensure_migrations_table(&MIGRATOR.table_name).await?;
    let baseline_recorded = conn
        .list_applied_migrations(&MIGRATOR.table_name)
        .await?
        .iter()
        .any(|m| m.version == EXPECTED_SCHEMA_VERSION);
    let rails_migrated: bool =
        sqlx::query_scalar("SELECT to_regclass('public.schema_migrations') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;

    let baseline = if !baseline_recorded && rails_migrated {
        let found: Option<i64> =
            sqlx::query_scalar("SELECT MAX(version::bigint) FROM public.schema_migrations")
                .fetch_one(&mut *conn)
                .await?;
        if found != Some(EXPECTED_SCHEMA_VERSION) {
            return Err(MigrateError::RailsVersion {
                found,
                expected: EXPECTED_SCHEMA_VERSION,
            });
        }
        MIGRATOR
            .run_direct(Some(EXPECTED_SCHEMA_VERSION), &mut *conn, true)
            .await?;
        Baseline::AdoptedRailsSchema
    } else {
        Baseline::Applied
    };

    MIGRATOR.run_direct(None, &mut *conn, false).await?;
    Ok(baseline)
}

use sqlx::postgres::PgPoolOptions;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

pub async fn connect(database_url: &str, max_connections: u32) -> Result<PgPool, DbError> {
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;

    Ok(pool)
}

/// Cheap connectivity check used by the `/up` health endpoint.
pub async fn ping(pool: &PgPool) -> Result<(), DbError> {
    sqlx::query("SELECT 1").execute(pool).await?;

    Ok(())
}

/// Highest applied Rails migration, or `None` if the database has not been migrated.
pub async fn schema_version(pool: &PgPool) -> Result<Option<i64>, DbError> {
    let version =
        sqlx::query_scalar!(r#"SELECT MAX(version::bigint) AS "version" FROM schema_migrations"#)
            .fetch_one(pool)
            .await?;

    Ok(version)
}

/// Number of users; first-run setup is required when this is zero.
pub async fn users_count(pool: &PgPool) -> Result<i64, DbError> {
    let count = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "count!" FROM users"#)
        .fetch_one(pool)
        .await?;

    Ok(count)
}

/// A row of `encrypted_configs`. `value` is Active Record–encrypted JSON
/// (`serialize :value, coder: JSON` + `encrypts :value`); decrypt it with `loco-rails-compat`.
#[derive(Clone, Debug)]
pub struct EncryptedConfigRow {
    pub account_id: i64,
    pub account_name: String,
    pub value: String,
}

/// `EncryptedConfig.order(:account_id).find_by(key:)`, with the owning account's name.
pub async fn first_encrypted_config(
    pool: &PgPool,
    key: &str,
) -> Result<Option<EncryptedConfigRow>, DbError> {
    let row = sqlx::query_as!(
        EncryptedConfigRow,
        r#"
        SELECT c.account_id, a.name AS account_name, c.value
        FROM encrypted_configs c
        JOIN accounts a ON a.id = c.account_id
        WHERE c.key = $1
        ORDER BY c.account_id
        LIMIT 1
        "#,
        key
    )
    .fetch_optional(pool)
    .await?;

    Ok(row)
}
