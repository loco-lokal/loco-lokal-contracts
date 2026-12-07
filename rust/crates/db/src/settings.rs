//! Queries of the account and personal settings: `account_configs`, `user_configs`,
//! `encrypted_configs`, `encrypted_user_configs`, and the account itself.

use sqlx::PgExecutor;

use crate::DbError;

/// A `*_configs` row with its value as stored (JSON text, or encrypted JSON text).
#[derive(Clone, Debug)]
pub struct ConfigRow {
    pub id: i64,
    pub owner_id: i64,
    pub key: String,
    pub value: String,
}

/// The account's `account_configs` rows (`current_account.account_configs`).
pub async fn account_configs(
    db: impl PgExecutor<'_>,
    account_id: i64,
) -> Result<Vec<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, account_id AS owner_id, key, value FROM account_configs
           WHERE account_id = $1 ORDER BY id"#,
        account_id
    )
    .fetch_all(db)
    .await?)
}

/// `AccountConfig.find_by(account:, key:)`.
pub async fn find_account_config(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, account_id AS owner_id, key, value FROM account_configs
           WHERE account_id = $1 AND key = $2 ORDER BY id LIMIT 1"#,
        account_id,
        key
    )
    .fetch_optional(db)
    .await?)
}

/// `AccountConfig.find(id)`.
pub async fn find_account_config_by_id(
    db: impl PgExecutor<'_>,
    id: i64,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, account_id AS owner_id, key, value FROM account_configs WHERE id = $1"#,
        id
    )
    .fetch_optional(db)
    .await?)
}

/// Inserts an `account_configs` row with its serialized value.
pub async fn insert_account_config(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
    value: &str,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO account_configs (account_id, key, value, created_at, updated_at)
         VALUES ($1, $2, $3, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC')
         RETURNING id",
        account_id,
        key,
        value
    )
    .fetch_one(db)
    .await?)
}

/// Sets an `account_configs` row's serialized value (with `key`, which a write may change).
pub async fn update_account_config(
    db: impl PgExecutor<'_>,
    id: i64,
    key: &str,
    value: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE account_configs SET key = $2, value = $3, updated_at = now() AT TIME ZONE 'UTC'
         WHERE id = $1",
        id,
        key,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete_account_config(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM account_configs WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// `UserConfig.find_by(user:, key:)`.
pub async fn find_user_config(
    db: impl PgExecutor<'_>,
    user_id: i64,
    key: &str,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, user_id AS owner_id, key, value FROM user_configs
           WHERE user_id = $1 AND key = $2 ORDER BY id LIMIT 1"#,
        user_id,
        key
    )
    .fetch_optional(db)
    .await?)
}

pub async fn insert_user_config(
    db: impl PgExecutor<'_>,
    user_id: i64,
    key: &str,
    value: &str,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO user_configs (user_id, key, value, created_at, updated_at)
         VALUES ($1, $2, $3, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC')
         RETURNING id",
        user_id,
        key,
        value
    )
    .fetch_one(db)
    .await?)
}

pub async fn update_user_config(
    db: impl PgExecutor<'_>,
    id: i64,
    value: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE user_configs SET value = $2, updated_at = now() AT TIME ZONE 'UTC' WHERE id = $1",
        id,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete_user_config(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM user_configs WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// `EncryptedConfig.find_by(account:, key:)`, still encrypted.
pub async fn find_encrypted_config(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, account_id AS owner_id, key, value FROM encrypted_configs
           WHERE account_id = $1 AND key = $2 ORDER BY id LIMIT 1"#,
        account_id,
        key
    )
    .fetch_optional(db)
    .await?)
}

/// Inserts an `encrypted_configs` row; `value` must already be encrypted.
pub async fn insert_encrypted_config(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
    value: &str,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO encrypted_configs (account_id, key, value, created_at, updated_at)
         VALUES ($1, $2, $3, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC')
         RETURNING id",
        account_id,
        key,
        value
    )
    .fetch_one(db)
    .await?)
}

/// Sets an `encrypted_configs` row's value; `value` must already be encrypted.
pub async fn update_encrypted_config(
    db: impl PgExecutor<'_>,
    id: i64,
    value: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE encrypted_configs SET value = $2, updated_at = now() AT TIME ZONE 'UTC'
         WHERE id = $1",
        id,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `EncryptedUserConfig.find(id)`.
pub async fn find_encrypted_user_config(
    db: impl PgExecutor<'_>,
    id: i64,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT id, user_id AS owner_id, key, value FROM encrypted_user_configs WHERE id = $1"#,
        id
    )
    .fetch_optional(db)
    .await?)
}

pub async fn delete_encrypted_user_config(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM encrypted_user_configs WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// `account.update!(name:, timezone:, locale:)` with only the attributes that change;
/// `updated_at` moves when one does.
pub async fn update_account(
    db: impl PgExecutor<'_>,
    id: i64,
    name: &str,
    timezone: &str,
    locale: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE accounts SET name = $2, timezone = $3, locale = $4,
                updated_at = now() AT TIME ZONE 'UTC'
         WHERE id = $1 AND (name, timezone, locale) IS DISTINCT FROM ($2, $3, $4)",
        id,
        name,
        timezone,
        locale
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `AccountConfig.exists?(key: :fulltext_search, value: true)` (`Docuseal.fulltext_search?`).
pub async fn fulltext_search(db: impl PgExecutor<'_>) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM account_configs
                          WHERE key = 'fulltext_search' AND value = 'true') AS "exists!""#
    )
    .fetch_one(db)
    .await?)
}

/// `AccountConfigs.find_for_account`: the account's config, else the first account's.
pub async fn find_account_config_with_fallback(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
) -> Result<Option<ConfigRow>, DbError> {
    Ok(sqlx::query_as!(
        ConfigRow,
        r#"SELECT c.id, c.account_id AS owner_id, c.key, c.value FROM account_configs c
           WHERE c.key = $2 AND c.account_id IN ($1, (SELECT id FROM accounts ORDER BY id LIMIT 1))
           ORDER BY (c.account_id = $1) DESC, c.id LIMIT 1"#,
        account_id,
        key
    )
    .fetch_optional(db)
    .await?)
}

/// `user.touch` (Active Storage's `touch_attachment_records`).
pub async fn touch_user(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET updated_at = now() AT TIME ZONE 'UTC' WHERE id = $1",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Removes an `encrypted_configs` row.
pub async fn delete_encrypted_config(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM encrypted_configs WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// `Account.minimum(:id)`.
pub async fn first_account_id(db: impl PgExecutor<'_>) -> Result<Option<i64>, DbError> {
    Ok(sqlx::query_scalar!("SELECT min(id) FROM accounts")
        .fetch_one(db)
        .await?)
}
