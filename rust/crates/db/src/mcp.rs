//! `McpToken` and the queries of the MCP tools (`app/controllers/mcp/*`).

use chrono::NaiveDateTime;
use sqlx::{PgExecutor, PgPool};

use crate::{DbError, JsonText};

#[derive(Clone, Debug)]
pub struct McpToken {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub sha256: String,
    pub token_prefix: String,
    pub archived_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `McpToken.accessible_by(current_ability).active.order(id: :desc)`: the user's tokens.
pub async fn active_tokens(
    db: impl PgExecutor<'_>,
    user_id: i64,
) -> Result<Vec<McpToken>, DbError> {
    Ok(sqlx::query_as!(
        McpToken,
        "SELECT id, user_id, name, sha256, token_prefix, archived_at, created_at, updated_at
         FROM mcp_tokens WHERE user_id = $1 AND archived_at IS NULL ORDER BY id DESC",
        user_id
    )
    .fetch_all(db)
    .await?)
}

/// `McpToken.find(id)`, archived or not.
pub async fn find_token(db: impl PgExecutor<'_>, id: i64) -> Result<Option<McpToken>, DbError> {
    Ok(sqlx::query_as!(
        McpToken,
        "SELECT id, user_id, name, sha256, token_prefix, archived_at, created_at, updated_at
         FROM mcp_tokens WHERE id = $1",
        id
    )
    .fetch_optional(db)
    .await?)
}

pub async fn insert_token(
    db: impl PgExecutor<'_>,
    user_id: i64,
    name: &str,
    sha256: &str,
    token_prefix: &str,
) -> Result<McpToken, DbError> {
    Ok(sqlx::query_as!(
        McpToken,
        r#"INSERT INTO mcp_tokens (user_id, name, sha256, token_prefix, created_at, updated_at)
           VALUES ($1, $2, $3, $4, (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc'))
           RETURNING id, user_id, name, sha256, token_prefix, archived_at, created_at,
                     updated_at"#,
        user_id,
        name,
        sha256,
        token_prefix
    )
    .fetch_one(db)
    .await?)
}

/// `update!(archived_at: Time.current)`.
pub async fn archive_token(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mcp_tokens SET archived_at = (now() AT TIME ZONE 'utc'),
                               updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `AccountConfig.exists?(account_id:, key: ENABLE_MCP_KEY, value: true)`.
pub async fn enabled(db: impl PgExecutor<'_>, account_id: i64) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM account_configs
                          WHERE account_id = $1 AND key = 'enable_mcp' AND value = 'true')
             AS "exists!""#,
        account_id
    )
    .fetch_one(db)
    .await?)
}

/// `Submissions.plain_search(submissions, keyword, search_template: true)` over the
/// account's active submissions: a submitter's email, phone or name, or the template's
/// name, matches the lowercase escaped pattern (Arel's `matches` is `ILIKE`).
pub async fn plain_search_submission_ids(
    db: &PgPool,
    account_id: i64,
    pattern: &str,
) -> Result<Vec<i64>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT s.id FROM submissions s LEFT JOIN templates t ON t.id = s.template_id
         WHERE s.account_id = $1 AND s.archived_at IS NULL
           AND (EXISTS (SELECT 1 FROM submitters r WHERE r.submission_id = s.id
                          AND (LOWER(r.email) ILIKE $2 OR r.phone ILIKE $2
                               OR LOWER(r.name) ILIKE $2))
                OR LOWER(t.name) ILIKE $2)",
        account_id,
        pattern
    )
    .fetch_all(db)
    .await?)
}

/// Submissions of these templates (`Submission.where(template_id:)`), for the template
/// part of `Submissions.fulltext_search(search_template: true)`.
pub async fn submission_ids_of_templates(
    db: &PgPool,
    template_ids: &[i64],
) -> Result<Vec<i64>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM submissions WHERE template_id = ANY($1)",
        template_ids
    )
    .fetch_all(db)
    .await?)
}

/// `preload(:submitters)`: the submitters of the submissions in the order PostgreSQL
/// returns them without an `ORDER BY`, which is their physical row order (`ctid`) within a
/// submission (a scan of the table, the bitmap or the `submission_id` index).
pub async fn submitters_in_row_order(
    db: impl PgExecutor<'_>,
    submission_ids: &[i64],
) -> Result<Vec<crate::submissions::Submitter>, DbError> {
    Ok(sqlx::query_as!(
        crate::submissions::Submitter,
        r#"SELECT r.id, r.submission_id, r.uuid, r.email, r.slug,
                      r.values AS "values: JsonText", r.ua, r.ip, r.sent_at, r.opened_at,
                      r.completed_at, r.created_at, r.updated_at, r.name, r.phone, r.external_id,
                      r.preferences AS "preferences: JsonText",
                      r.metadata AS "metadata: JsonText", r.account_id, r.declined_at,
                      r.timezone, r.template_id
               FROM submitters r WHERE r.submission_id = ANY($1) ORDER BY r.submission_id, r.ctid"#,
        submission_ids
    )
    .fetch_all(db)
    .await?)
}
