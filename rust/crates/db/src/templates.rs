//! `templates`, `template_folders` and `template_sharings`.

use chrono::NaiveDateTime;
use sqlx::{PgExecutor, PgPool};

use crate::{DbError, JsonText};

/// `TemplateFolder::DEFAULT_NAME`.
pub const DEFAULT_FOLDER_NAME: &str = "Default";

/// A `templates` row. JSON columns are in Rails' `serialize … coder: JSON` form.
#[derive(Clone, Debug)]
pub struct Template {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub schema: JsonText,
    pub fields: JsonText,
    pub submitters: JsonText,
    pub author_id: i64,
    pub account_id: i64,
    pub archived_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub source: String,
    pub folder_id: i64,
    pub external_id: Option<String>,
    pub preferences: JsonText,
    pub shared_link: bool,
    pub variables_schema: Option<JsonText>,
}

/// Filters of `GET /api/templates` (`Api::TemplatesController#filter_templates`).
#[derive(Clone, Debug, Default)]
pub struct TemplateFilter<'a> {
    pub account_id: Option<i64>,
    /// `Templates.shared`: ids of templates shared with these accounts and without
    /// template accesses.
    pub shared_with: Option<&'a [i64]>,
    /// `Templates.plain_search`: a lowercase `LIKE` pattern, already escaped.
    pub name_like: Option<&'a str>,
    /// `Templates.fulltext_search`: only these ids.
    pub ids: Option<&'a [i64]>,
    pub archived: bool,
    pub external_id: Option<&'a str>,
    pub slug: Option<&'a str>,
    pub folder_ids: Option<&'a [i64]>,
}

/// Keyset pagination of the API (`ApiBaseController#paginate`): newest first.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub limit: i64,
    /// Only ids below this one.
    pub after: Option<i64>,
    /// Only ids above this one.
    pub before: Option<i64>,
}

pub async fn find(db: impl PgExecutor<'_>, id: i64) -> Result<Option<Template>, DbError> {
    Ok(sqlx::query_as!(
        Template,
        r#"SELECT t.id, t.slug, t.name, t.schema AS "schema: JsonText",
                      t.fields AS "fields: JsonText", t.submitters AS "submitters: JsonText",
                      t.author_id, t.account_id, t.archived_at, t.created_at, t.updated_at,
                      t.source, t.folder_id, t.external_id,
                      t.preferences AS "preferences: JsonText", t.shared_link,
                      t.variables_schema AS "variables_schema: JsonText"
               FROM templates t WHERE t.id = $1"#,
        id
    )
    .fetch_optional(db)
    .await?)
}

pub async fn find_many(db: impl PgExecutor<'_>, ids: &[i64]) -> Result<Vec<Template>, DbError> {
    Ok(sqlx::query_as!(
        Template,
        r#"SELECT t.id, t.slug, t.name, t.schema AS "schema: JsonText",
                      t.fields AS "fields: JsonText", t.submitters AS "submitters: JsonText",
                      t.author_id, t.account_id, t.archived_at, t.created_at, t.updated_at,
                      t.source, t.folder_id, t.external_id,
                      t.preferences AS "preferences: JsonText", t.shared_link,
                      t.variables_schema AS "variables_schema: JsonText"
               FROM templates t WHERE t.id = ANY($1)"#,
        ids
    )
    .fetch_all(db)
    .await?)
}

pub async fn find_by_slug(
    db: impl PgExecutor<'_>,
    slug: &str,
) -> Result<Option<Template>, DbError> {
    Ok(sqlx::query_as!(
        Template,
        r#"SELECT t.id, t.slug, t.name, t.schema AS "schema: JsonText",
                      t.fields AS "fields: JsonText", t.submitters AS "submitters: JsonText",
                      t.author_id, t.account_id, t.archived_at, t.created_at, t.updated_at,
                      t.source, t.folder_id, t.external_id,
                      t.preferences AS "preferences: JsonText", t.shared_link,
                      t.variables_schema AS "variables_schema: JsonText"
               FROM templates t WHERE t.slug = $1"#,
        slug
    )
    .fetch_optional(db)
    .await?)
}

pub async fn list(
    db: &PgPool,
    filter: &TemplateFilter<'_>,
    page: Page,
) -> Result<Vec<Template>, DbError> {
    Ok(sqlx::query_as!(
        Template,
        r#"SELECT t.id, t.slug, t.name, t.schema AS "schema: JsonText",
                      t.fields AS "fields: JsonText", t.submitters AS "submitters: JsonText",
                      t.author_id, t.account_id, t.archived_at, t.created_at, t.updated_at,
                      t.source, t.folder_id, t.external_id,
                      t.preferences AS "preferences: JsonText", t.shared_link,
                      t.variables_schema AS "variables_schema: JsonText"
               FROM templates t WHERE ($1::bigint IS NULL OR t.account_id = $1)
                 AND ($2::bigint[] IS NULL OR t.id IN (
                       SELECT s.template_id FROM template_sharings s WHERE s.account_id = ANY($2))
                     AND NOT EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id))
                 AND ($3::text IS NULL OR LOWER(t.name) LIKE $3)
                 AND (CASE WHEN $4 THEN t.archived_at IS NOT NULL ELSE t.archived_at IS NULL END)
                 AND ($5::text IS NULL OR t.external_id = $5)
                 AND ($6::text IS NULL OR t.slug = $6)
                 AND ($7::bigint[] IS NULL OR t.folder_id = ANY($7))
                 AND ($8::bigint IS NULL OR t.id < $8)
                 AND ($9::bigint IS NULL OR t.id > $9)
                 AND ($11::bigint[] IS NULL OR t.id = ANY($11))
               ORDER BY t.id DESC
               LIMIT $10"#,
        filter.account_id,
        filter.shared_with,
        filter.name_like,
        filter.archived,
        filter.external_id,
        filter.slug,
        filter.folder_ids,
        page.after,
        page.before,
        page.limit,
        filter.ids,
    )
    .fetch_all(db)
    .await?)
}

pub async fn sharings(
    db: impl PgExecutor<'_>,
    template_id: i64,
) -> Result<Vec<loco_domain::ability::TemplateSharing>, DbError> {
    Ok(sqlx::query_as!(
        loco_domain::ability::TemplateSharing,
        "SELECT account_id, ability FROM template_sharings WHERE template_id = $1 ORDER BY id",
        template_id
    )
    .fetch_all(db)
    .await?)
}

/// The editable columns of `PUT /api/templates/:id`.
#[derive(Clone, Debug)]
pub struct TemplateUpdate {
    pub name: String,
    pub external_id: Option<String>,
    pub shared_link: bool,
    pub submitters: JsonText,
    pub fields: JsonText,
    pub folder_id: i64,
    pub archived_at: Option<NaiveDateTime>,
}

/// Saves the changes and bumps `updated_at` when anything changed, as `update!` does.
/// Returns the new `updated_at`.
pub async fn update(
    db: impl PgExecutor<'_>,
    id: i64,
    changes: &TemplateUpdate,
) -> Result<NaiveDateTime, DbError> {
    Ok(sqlx::query_scalar!(
        r#"UPDATE templates SET
             name = $2, external_id = $3, shared_link = $4, submitters = $5, fields = $6,
             folder_id = $7, archived_at = $8,
             updated_at = CASE
               WHEN (name, external_id, shared_link, submitters, fields, folder_id, archived_at)
                    IS NOT DISTINCT FROM
                    ($2::varchar, $3::varchar, $4::boolean, $5::text, $6::text, $7::bigint, $8::timestamp)
               THEN updated_at ELSE (now() AT TIME ZONE 'utc') END
           WHERE id = $1
           RETURNING updated_at"#,
        id,
        changes.name,
        changes.external_id,
        changes.shared_link,
        changes.submitters as _,
        changes.fields as _,
        changes.folder_id,
        changes.archived_at,
    )
    .fetch_one(db)
    .await?)
}

/// `update!(archived_at: Time.current)`. Returns the timestamp.
pub async fn archive(db: impl PgExecutor<'_>, id: i64) -> Result<NaiveDateTime, DbError> {
    Ok(sqlx::query_scalar!(
        r#"UPDATE templates SET archived_at = (now() AT TIME ZONE 'utc'),
                                updated_at = (now() AT TIME ZONE 'utc')
           WHERE id = $1 RETURNING archived_at AS "archived_at!""#,
        id
    )
    .fetch_one(db)
    .await?)
}

/// The columns the template builder saves (`TemplatesController#update`), as the JSON
/// text Active Support writes (`ActiveSupport::JSON.encode`). `None` leaves a column
/// alone.
#[derive(Clone, Debug, Default)]
pub struct BuilderUpdate {
    pub name: Option<String>,
    pub schema: Option<String>,
    pub fields: Option<String>,
    pub submitters: Option<String>,
    pub variables_schema: Option<String>,
}

/// `save!` after `assign_attributes`. Like Active Record's dirty tracking, a column is
/// written only when it differs from the stored value: serialized JSON columns compare the
/// encoded text (`changed_in_place?`). Without changes nothing is written, `updated_at`
/// included. Returns whether a row was updated.
pub async fn update_builder(
    db: impl PgExecutor<'_>,
    id: i64,
    changes: &BuilderUpdate,
) -> Result<bool, DbError> {
    let result = sqlx::query!(
        r#"UPDATE templates SET
             name = COALESCE($2, name),
             schema = COALESCE($3, schema),
             fields = COALESCE($4, fields),
             submitters = COALESCE($5, submitters),
             variables_schema = COALESCE($6, variables_schema),
             updated_at = (now() AT TIME ZONE 'utc')
           WHERE id = $1
             AND (($2::varchar IS NOT NULL AND $2 IS DISTINCT FROM name)
               OR ($3::text IS NOT NULL AND $3 IS DISTINCT FROM schema)
               OR ($4::text IS NOT NULL AND $4 IS DISTINCT FROM fields)
               OR ($5::text IS NOT NULL AND $5 IS DISTINCT FROM submitters)
               OR ($6::text IS NOT NULL AND $6 IS DISTINCT FROM variables_schema))"#,
        id,
        changes.name,
        changes.schema,
        changes.fields,
        changes.submitters,
        changes.variables_schema,
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// `template.update!(submitters:)` with `text` as Active Support encodes it, written
/// (with `updated_at`) only when it differs from the stored text.
pub async fn write_submitters_json(
    db: impl PgExecutor<'_>,
    id: i64,
    text: &str,
) -> Result<bool, DbError> {
    let result = sqlx::query!(
        "UPDATE templates SET submitters = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND submitters IS DISTINCT FROM $2",
        id,
        text,
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Whether the template has `template_versions` (`template_versions.exists?`).
pub async fn has_versions(db: impl PgExecutor<'_>, id: i64) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM template_versions WHERE template_id = $1) AS "e!""#,
        id
    )
    .fetch_one(db)
    .await?)
}

/// A `template_versions` row with its author's email and name.
#[derive(Clone, Debug)]
pub struct TemplateVersion {
    pub id: i64,
    pub template_id: i64,
    pub data: JsonText,
    pub created_at: NaiveDateTime,
    pub author_email: String,
    pub author_first_name: Option<String>,
    pub author_last_name: Option<String>,
}

/// `template.template_versions.order(id: :desc).preload(:author)`.
pub async fn versions(
    db: impl PgExecutor<'_>,
    template_id: i64,
) -> Result<Vec<TemplateVersion>, DbError> {
    Ok(sqlx::query_as!(
        TemplateVersion,
        r#"SELECT v.id, v.template_id, v.data AS "data: JsonText", v.created_at,
                  u.email AS author_email, u.first_name AS author_first_name,
                  u.last_name AS author_last_name
           FROM template_versions v JOIN users u ON u.id = v.author_id
           WHERE v.template_id = $1 ORDER BY v.id DESC"#,
        template_id
    )
    .fetch_all(db)
    .await?)
}

/// `template.template_versions.find(id)`.
pub async fn find_version(
    db: impl PgExecutor<'_>,
    template_id: i64,
    id: i64,
) -> Result<Option<TemplateVersion>, DbError> {
    Ok(sqlx::query_as!(
        TemplateVersion,
        r#"SELECT v.id, v.template_id, v.data AS "data: JsonText", v.created_at,
                  u.email AS author_email, u.first_name AS author_first_name,
                  u.last_name AS author_last_name
           FROM template_versions v JOIN users u ON u.id = v.author_id
           WHERE v.template_id = $1 AND v.id = $2"#,
        template_id,
        id
    )
    .fetch_optional(db)
    .await?)
}

/// `TemplateVersions.find_or_create_for`: the version with this `sha1`, else a new one
/// with `data` (its JSON text) in the template's account.
pub async fn find_or_create_version(
    db: &PgPool,
    template_id: i64,
    author_id: i64,
    data: &str,
    sha1: &str,
) -> Result<i64, DbError> {
    loop {
        if let Some(id) = sqlx::query_scalar!(
            "SELECT id FROM template_versions WHERE template_id = $1 AND sha1 = $2 LIMIT 1",
            template_id,
            sha1
        )
        .fetch_optional(db)
        .await?
        {
            return Ok(id);
        }
        // `rescue ActiveRecord::RecordNotUnique; retry`.
        if let Some(id) = sqlx::query_scalar!(
            r#"INSERT INTO template_versions
                 (template_id, account_id, author_id, data, sha1, created_at, updated_at)
               SELECT t.id, t.account_id, $2, $3, $4,
                      (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc')
               FROM templates t WHERE t.id = $1
               ON CONFLICT (template_id, sha1) DO NOTHING
               RETURNING id"#,
            template_id,
            author_id,
            data,
            sha1
        )
        .fetch_optional(db)
        .await?
        {
            return Ok(id);
        }
    }
}

/// A new template, e.g. a clone (`Templates::Clone`).
#[derive(Clone, Debug)]
pub struct NewTemplate {
    pub name: String,
    pub slug: String,
    pub schema: JsonText,
    pub fields: JsonText,
    pub submitters: JsonText,
    pub author_id: i64,
    pub account_id: i64,
    pub source: String,
    pub folder_id: i64,
    pub external_id: Option<String>,
    pub preferences: JsonText,
    pub shared_link: bool,
    pub variables_schema: Option<JsonText>,
}

pub async fn insert(db: impl PgExecutor<'_>, new: &NewTemplate) -> Result<Template, DbError> {
    Ok(sqlx::query_as!(
        Template,
        r#"INSERT INTO templates
             (name, slug, schema, fields, submitters, author_id, account_id, source, folder_id,
              external_id, preferences, shared_link, variables_schema, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
                   (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc'))
           RETURNING id, slug, name, schema AS "schema: JsonText", fields AS "fields: JsonText",
                     submitters AS "submitters: JsonText", author_id, account_id, archived_at,
                     created_at, updated_at, source, folder_id, external_id,
                     preferences AS "preferences: JsonText", shared_link,
                     variables_schema AS "variables_schema: JsonText""#,
        new.name,
        new.slug,
        new.schema as _,
        new.fields as _,
        new.submitters as _,
        new.author_id,
        new.account_id,
        new.source,
        new.folder_id,
        new.external_id,
        new.preferences as _,
        new.shared_link,
        new.variables_schema as _,
    )
    .fetch_one(db)
    .await?)
}

/// Updates the JSON columns a clone rewrites after copying documents.
pub async fn update_documents(
    db: impl PgExecutor<'_>,
    id: i64,
    schema: &JsonText,
    fields: &JsonText,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE templates SET schema = $2, fields = $3 WHERE id = $1",
        id,
        schema as _,
        fields as _,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `template.update!(schema:, fields:)` after an upload.
pub async fn update_schema_and_fields(
    db: impl PgExecutor<'_>,
    id: i64,
    schema: &JsonText,
    fields: &JsonText,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE templates SET schema = $2, fields = $3, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1",
        id,
        schema as _,
        fields as _,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Copies the template accesses of one template to another (`Templates::Clone`).
pub async fn copy_accesses(db: impl PgExecutor<'_>, from: i64, to: i64) -> Result<(), DbError> {
    sqlx::query!(
        r#"INSERT INTO template_accesses (template_id, user_id, created_at, updated_at)
           SELECT $2, user_id, (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc')
           FROM template_accesses WHERE template_id = $1"#,
        from,
        to,
    )
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub author_id: i64,
    pub account_id: i64,
    pub archived_at: Option<NaiveDateTime>,
    pub parent_folder_id: Option<i64>,
    /// `TemplateFolder#full_name`: `"Parent / Name"` for subfolders.
    pub full_name: String,
}

pub async fn find_folder(db: impl PgExecutor<'_>, id: i64) -> Result<Option<Folder>, DbError> {
    Ok(
        sqlx::query_as!(Folder, r#"SELECT f.id AS "id!", f.name AS "name!", f.author_id AS "author_id!", f.account_id AS "account_id!", f.archived_at, f.parent_folder_id,
                      CASE WHEN p.id IS NULL THEN f.name ELSE p.name || ' / ' || f.name END
                        AS "full_name!"
               FROM template_folders f
               LEFT JOIN template_folders p ON p.id = f.parent_folder_id WHERE f.id = $1"#, id)
            .fetch_optional(db)
            .await?,
    )
}

pub async fn find_folders(db: impl PgExecutor<'_>, ids: &[i64]) -> Result<Vec<Folder>, DbError> {
    Ok(
        sqlx::query_as!(Folder, r#"SELECT f.id AS "id!", f.name AS "name!", f.author_id AS "author_id!", f.account_id AS "account_id!", f.archived_at, f.parent_folder_id,
                      CASE WHEN p.id IS NULL THEN f.name ELSE p.name || ' / ' || f.name END
                        AS "full_name!"
               FROM template_folders f
               LEFT JOIN template_folders p ON p.id = f.parent_folder_id WHERE f.id = ANY($1)"#, ids)
            .fetch_all(db)
            .await?,
    )
}

/// Splits `"Parent / Name"` as `TemplateFolders` does: `(parent, name)`, or `(name, None)`
/// for a top-level name. Both parts are squished.
#[must_use]
pub fn split_full_name(full_name: &str) -> (String, Option<String>) {
    let squish = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match full_name.split_once(" / ") {
        Some((parent, name)) => (squish(parent), Some(squish(name))),
        None => (squish(full_name), None),
    }
}

/// `TemplateFolders.filter_by_full_name` within an account: ids of the matching folders.
pub async fn filter_folders_by_full_name(
    db: &PgPool,
    account_id: i64,
    full_name: &str,
) -> Result<Vec<i64>, DbError> {
    if full_name.trim().is_empty() {
        return Ok(Vec::new());
    }
    let (first, second) = split_full_name(full_name);
    let ids = match second.filter(|n| !n.is_empty()) {
        Some(name) => {
            sqlx::query_scalar!(
                "SELECT f.id FROM template_folders f
                 WHERE f.account_id = $1 AND f.name = $3
                   AND f.parent_folder_id IS NOT DISTINCT FROM (
                     SELECT p.id FROM template_folders p
                     WHERE p.account_id = $1 AND p.parent_folder_id IS NULL AND p.name = $2
                     ORDER BY p.id LIMIT 1)",
                account_id,
                first,
                name,
            )
            .fetch_all(db)
            .await?
        }
        None => {
            sqlx::query_scalar!(
                "SELECT id FROM template_folders
                 WHERE account_id = $1 AND name = $2 AND parent_folder_id IS NULL",
                account_id,
                first,
            )
            .fetch_all(db)
            .await?
        }
    };
    Ok(ids)
}

/// Ids of the direct subfolders of `folder_ids`.
pub async fn subfolder_ids(db: &PgPool, folder_ids: &[i64]) -> Result<Vec<i64>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM template_folders WHERE parent_folder_id = ANY($1) ORDER BY id",
        folder_ids
    )
    .fetch_all(db)
    .await?)
}

/// `account.default_template_folder`, created with the account's first user as author
/// when missing.
pub async fn default_folder(db: &PgPool, account_id: i64) -> Result<i64, DbError> {
    if let Some(id) = sqlx::query_scalar!(
        "SELECT id FROM template_folders WHERE account_id = $1 AND name = $2 ORDER BY id LIMIT 1",
        account_id,
        DEFAULT_FOLDER_NAME
    )
    .fetch_optional(db)
    .await?
    {
        return Ok(id);
    }
    Ok(sqlx::query_scalar!(
        r#"INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at)
           SELECT $2, MIN(u.id), $1, (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc')
           FROM users u WHERE u.account_id = $1
           RETURNING id"#,
        account_id,
        DEFAULT_FOLDER_NAME
    )
    .fetch_one(db)
    .await?)
}

async fn find_or_create_folder(
    db: &PgPool,
    account_id: i64,
    author_id: i64,
    name: &str,
    parent_folder_id: Option<i64>,
) -> Result<i64, DbError> {
    if let Some(id) = sqlx::query_scalar!(
        "SELECT id FROM template_folders
         WHERE account_id = $1 AND name = $2 AND parent_folder_id IS NOT DISTINCT FROM $3
         ORDER BY id LIMIT 1",
        account_id,
        name,
        parent_folder_id,
    )
    .fetch_optional(db)
    .await?
    {
        return Ok(id);
    }
    Ok(sqlx::query_scalar!(
        r#"INSERT INTO template_folders
             (name, author_id, account_id, parent_folder_id, created_at, updated_at)
           VALUES ($1, $2, $3, $4, (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc'))
           RETURNING id"#,
        name,
        author_id,
        account_id,
        parent_folder_id,
    )
    .fetch_one(db)
    .await?)
}

/// `TemplateFolders.find_or_create_by_name(author, name)`.
pub async fn find_or_create_folder_by_name(
    db: &PgPool,
    account_id: i64,
    author_id: i64,
    full_name: &str,
) -> Result<i64, DbError> {
    if full_name.trim().is_empty() || full_name == DEFAULT_FOLDER_NAME {
        return default_folder(db, account_id).await;
    }
    let (first, second) = split_full_name(full_name);
    match second.filter(|n| !n.is_empty()) {
        Some(name) => {
            let parent = find_or_create_folder(db, account_id, author_id, &first, None).await?;
            find_or_create_folder(db, account_id, author_id, &name, Some(parent)).await
        }
        None => find_or_create_folder(db, account_id, author_id, &first, None).await,
    }
}

/// `TemplateFolder.accessible_by(ability).find_by(name:, parent_folder_id: nil)`.
pub async fn find_root_folder_by_name(
    db: impl PgExecutor<'_>,
    account_id: i64,
    name: &str,
) -> Result<Option<i64>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM template_folders
         WHERE account_id = $1 AND name = $2 AND parent_folder_id IS NULL LIMIT 1",
        account_id,
        name
    )
    .fetch_optional(db)
    .await?)
}

/// `TemplateFoldersAutocompleteController#index`'s query: the account's folders under
/// `parent_folder_id` (top-level ones for `None`) that hold an active template or have a
/// subfolder that does (`TemplateFolders.filter_active_folders`), whose name matches the
/// `ILIKE` pattern, newest first.
pub async fn autocomplete_folders(
    db: impl PgExecutor<'_>,
    account_id: i64,
    parent_folder_id: Option<i64>,
    like: Option<&str>,
    limit: i64,
) -> Result<Vec<Folder>, DbError> {
    Ok(sqlx::query_as!(
        Folder,
        r#"SELECT f.id AS "id!", f.name AS "name!", f.author_id AS "author_id!",
                  f.account_id AS "account_id!", f.archived_at, f.parent_folder_id,
                  CASE WHEN p.id IS NULL THEN f.name ELSE p.name || ' / ' || f.name END
                    AS "full_name!"
           FROM template_folders f
           LEFT JOIN template_folders p ON p.id = f.parent_folder_id
           WHERE f.account_id = $1 AND f.parent_folder_id IS NOT DISTINCT FROM $2
             AND (EXISTS (SELECT 1 FROM templates t
                          WHERE t.account_id = $1 AND t.archived_at IS NULL
                            AND t.folder_id = f.id)
                  OR EXISTS (SELECT 1 FROM template_folders s
                             WHERE s.parent_folder_id = f.id
                               AND EXISTS (SELECT 1 FROM templates t
                                           WHERE t.account_id = $1 AND t.archived_at IS NULL
                                             AND t.folder_id = s.id)))
             AND ($3::text IS NULL OR LOWER(f.name) ILIKE $3)
           ORDER BY f.id DESC LIMIT $4"#,
        account_id,
        parent_folder_id,
        like,
        limit
    )
    .fetch_all(db)
    .await?)
}

/// `template_folder.update(name:)`.
pub async fn rename_folder(db: impl PgExecutor<'_>, id: i64, name: &str) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE template_folders SET name = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND name IS DISTINCT FROM $2",
        id,
        name
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `template.folder = folder; template.save`: written (with `updated_at`) only when the
/// folder changes.
pub async fn move_to_folder(
    db: impl PgExecutor<'_>,
    id: i64,
    folder_id: i64,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE templates SET folder_id = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND folder_id IS DISTINCT FROM $2",
        id,
        folder_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `template.update!(archived_at: nil)` (`TemplatesRestoreController`).
pub async fn unarchive(db: impl PgExecutor<'_>, id: i64) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE templates SET archived_at = NULL, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND archived_at IS NOT NULL",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `template.update!(shared_link:)` (`TemplatesShareLinkController#create`).
pub async fn set_shared_link(
    db: impl PgExecutor<'_>,
    id: i64,
    shared_link: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE templates SET shared_link = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND shared_link IS DISTINCT FROM $2",
        id,
        shared_link
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `TemplateSharing.create!(ability:, account_id:, template_id:)`; fails on the unique
/// index when the sharing exists, as in Rails.
pub async fn insert_sharing(
    db: impl PgExecutor<'_>,
    template_id: i64,
    account_id: i64,
    ability: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO template_sharings (template_id, account_id, ability, created_at, updated_at)
         VALUES ($1, $2, $3, (now() AT TIME ZONE 'utc'), (now() AT TIME ZONE 'utc'))",
        template_id,
        account_id,
        ability
    )
    .execute(db)
    .await?;
    Ok(())
}

/// `TemplateSharing.find_by(template:, account:)&.destroy!`.
pub async fn delete_sharing(
    db: impl PgExecutor<'_>,
    template_id: i64,
    account_id: i64,
) -> Result<(), DbError> {
    sqlx::query!(
        "DELETE FROM template_sharings WHERE id = (
           SELECT id FROM template_sharings WHERE template_id = $1 AND account_id = $2 LIMIT 1)",
        template_id,
        account_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A template card of the dashboard lists (`templates/_template`).
#[derive(Clone, Debug)]
pub struct ListedTemplate {
    pub id: i64,
    pub name: String,
    pub account_id: i64,
    pub archived_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub author_email: String,
    pub author_first_name: Option<String>,
    pub author_last_name: Option<String>,
    pub folder_full_name: String,
    pub has_accesses: bool,
    /// The number of matching templates (`COUNT(*) OVER ()`).
    pub total: i64,
}

/// Filters and order of the dashboard template lists.
#[derive(Clone, Debug, Default)]
pub struct ListFilter<'a> {
    pub account_id: Option<i64>,
    /// `Templates.shared`: templates shared with these accounts and without accesses.
    pub shared_with: Option<&'a [i64]>,
    pub folder_ids: Option<&'a [i64]>,
    pub archived: bool,
    /// `Templates.plain_search`: a lowercase `ILIKE` pattern, already escaped.
    pub name_like: Option<&'a str>,
    /// `Templates.fulltext_search`: only these ids.
    pub ids: Option<&'a [i64]>,
    /// `Templates::Order`: `used_at`, `name`, else newest first.
    pub order: &'a str,
    /// The user's account, for `used_at` (its submissions).
    pub user_account_id: i64,
}

/// A page of [`ListedTemplate`]s (`pagy(..., limit:)`).
pub async fn list_cards(
    db: impl PgExecutor<'_>,
    filter: &ListFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ListedTemplate>, DbError> {
    Ok(sqlx::query_as!(
        ListedTemplate,
        r#"SELECT t.id, t.name, t.account_id, t.archived_at, t.created_at,
                  u.email AS author_email, u.first_name AS author_first_name,
                  u.last_name AS author_last_name,
                  CASE WHEN p.id IS NULL THEN f.name ELSE p.name || ' / ' || f.name END
                    AS "folder_full_name!",
                  EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id)
                    AS "has_accesses!",
                  COUNT(*) OVER () AS "total!"
           FROM templates t
           JOIN users u ON u.id = t.author_id
           JOIN template_folders f ON f.id = t.folder_id
           LEFT JOIN template_folders p ON p.id = f.parent_folder_id
           LEFT JOIN (SELECT template_id, MAX(created_at) AS created_at FROM submissions
                      WHERE account_id = $8 GROUP BY template_id) s ON s.template_id = t.id
           WHERE ($1::bigint IS NULL OR t.account_id = $1)
             AND ($2::bigint[] IS NULL OR (t.id IN (
                   SELECT sh.template_id FROM template_sharings sh WHERE sh.account_id = ANY($2))
                 AND NOT EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id)))
             AND ($3::bigint[] IS NULL OR t.folder_id = ANY($3))
             AND (CASE WHEN $4 THEN t.archived_at IS NOT NULL ELSE t.archived_at IS NULL END)
             AND ($5::text IS NULL OR LOWER(t.name) ILIKE $5)
             AND ($6::bigint[] IS NULL OR t.id = ANY($6))
           ORDER BY
             CASE WHEN $7 = 'name' THEN t.name END ASC,
             CASE WHEN $7 = 'used_at' THEN
               CASE WHEN s.created_at > t.updated_at THEN s.created_at ELSE t.updated_at END
             END DESC,
             CASE WHEN $7 NOT IN ('name', 'used_at') THEN t.id END DESC
           LIMIT $9 OFFSET $10"#,
        filter.account_id,
        filter.shared_with,
        filter.folder_ids,
        filter.archived,
        filter.name_like,
        filter.ids,
        filter.order,
        filter.user_account_id,
        limit,
        offset,
    )
    .fetch_all(db)
    .await?)
}

/// The number of templates [`list_cards`] would list.
pub async fn count_cards(db: impl PgExecutor<'_>, filter: &ListFilter<'_>) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM templates t
           WHERE ($1::bigint IS NULL OR t.account_id = $1)
             AND ($2::bigint[] IS NULL OR (t.id IN (
                   SELECT sh.template_id FROM template_sharings sh WHERE sh.account_id = ANY($2))
                 AND NOT EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id)))
             AND ($3::bigint[] IS NULL OR t.folder_id = ANY($3))
             AND (CASE WHEN $4 THEN t.archived_at IS NOT NULL ELSE t.archived_at IS NULL END)
             AND ($5::text IS NULL OR LOWER(t.name) ILIKE $5)
             AND ($6::bigint[] IS NULL OR t.id = ANY($6))"#,
        filter.account_id,
        filter.shared_with,
        filter.folder_ids,
        filter.archived,
        filter.name_like,
        filter.ids,
    )
    .fetch_one(db)
    .await?)
}

/// The ids of the templates [`list_cards`] would list.
pub async fn card_ids(
    db: impl PgExecutor<'_>,
    filter: &ListFilter<'_>,
) -> Result<Vec<i64>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT t.id FROM templates t
           WHERE ($1::bigint IS NULL OR t.account_id = $1)
             AND ($2::bigint[] IS NULL OR (t.id IN (
                   SELECT sh.template_id FROM template_sharings sh WHERE sh.account_id = ANY($2))
                 AND NOT EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id)))
             AND ($3::bigint[] IS NULL OR t.folder_id = ANY($3))
             AND (CASE WHEN $4 THEN t.archived_at IS NOT NULL ELSE t.archived_at IS NULL END)
             AND ($5::text IS NULL OR LOWER(t.name) ILIKE $5)
             AND ($6::bigint[] IS NULL OR t.id = ANY($6))"#,
        filter.account_id,
        filter.shared_with,
        filter.folder_ids,
        filter.archived,
        filter.name_like,
        filter.ids,
    )
    .fetch_all(db)
    .await?)
}

/// Whether the account has submissions of these templates that match a search
/// (`Submissions.search`: the full-text matches `ids`, or submitters whose email, phone or
/// name match the `ILIKE` pattern), unarchived ones only with `active_only`.
pub async fn related_submissions_exist(
    db: impl PgExecutor<'_>,
    account_id: i64,
    template_ids: &[i64],
    active_only: bool,
    ids: Option<&[i64]>,
    like: Option<&str>,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM submissions s
             WHERE s.account_id = $1 AND s.template_id = ANY($2)
               AND (NOT $3 OR s.archived_at IS NULL)
               AND ($4::bigint[] IS NULL OR s.id = ANY($4))
               AND ($5::text IS NULL OR EXISTS (
                     SELECT 1 FROM submitters sb WHERE sb.submission_id = s.id
                       AND (LOWER(sb.email) ILIKE $5 OR sb.phone ILIKE $5
                            OR LOWER(sb.name) ILIKE $5)))) AS "e!""#,
        account_id,
        template_ids,
        active_only,
        ids,
        like,
    )
    .fetch_one(db)
    .await?)
}

/// `template_folder.subfolders` that hold an active template of the account
/// (`TemplateFoldersController#filter_folders`), matching the `ILIKE` pattern, in
/// `TemplateFolders.sort` order (`used_at`, `name`, else newest first).
pub async fn listed_subfolders(
    db: impl PgExecutor<'_>,
    parent_id: i64,
    account_id: i64,
    like: Option<&str>,
    order: &str,
) -> Result<Vec<Folder>, DbError> {
    Ok(sqlx::query_as!(
        Folder,
        r#"SELECT f.id AS "id!", f.name AS "name!", f.author_id AS "author_id!",
                  f.account_id AS "account_id!", f.archived_at, f.parent_folder_id,
                  CASE WHEN p.id IS NULL THEN f.name ELSE p.name || ' / ' || f.name END
                    AS "full_name!"
           FROM template_folders f
           LEFT JOIN template_folders p ON p.id = f.parent_folder_id
           LEFT JOIN (SELECT t.folder_id, MAX(t.updated_at) AS updated_at_max,
                             MAX(sb.created_at) AS submission_created_at_max
                      FROM templates t LEFT JOIN submissions sb ON sb.template_id = t.id
                      WHERE t.account_id = $2 GROUP BY t.folder_id) u ON u.folder_id = f.id
           WHERE f.parent_folder_id = $1
             AND f.id IN (SELECT t.folder_id FROM templates t
                          WHERE t.account_id = $2 AND t.archived_at IS NULL)
             AND ($3::text IS NULL OR LOWER(f.name) ILIKE $3)
           ORDER BY
             CASE WHEN $4 = 'name' THEN f.name END ASC,
             CASE WHEN $4 = 'used_at' THEN
               CASE WHEN u.submission_created_at_max > u.updated_at_max
                    THEN u.submission_created_at_max ELSE u.updated_at_max END
             END DESC,
             CASE WHEN $4 NOT IN ('name', 'used_at') THEN f.id END DESC"#,
        parent_id,
        account_id,
        like,
        order,
    )
    .fetch_all(db)
    .await?)
}

/// Whether the shared templates include archived ones (`@templates.archived.exists?`).
pub async fn shared_archived_exists(
    db: impl PgExecutor<'_>,
    shared_with: &[i64],
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM templates t
             WHERE t.archived_at IS NOT NULL
               AND t.id IN (SELECT sh.template_id FROM template_sharings sh
                            WHERE sh.account_id = ANY($1))
               AND NOT EXISTS (SELECT 1 FROM template_accesses a WHERE a.template_id = t.id))
           AS "e!""#,
        shared_with
    )
    .fetch_one(db)
    .await?)
}

/// Ids of the template's `template_sharings` with their abilities, for many templates.
pub async fn sharings_of(
    db: impl PgExecutor<'_>,
    template_ids: &[i64],
) -> Result<Vec<(i64, i64, String)>, DbError> {
    Ok(sqlx::query!(
        "SELECT template_id, account_id, ability FROM template_sharings
         WHERE template_id = ANY($1) ORDER BY id",
        template_ids
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.template_id, r.account_id, r.ability))
    .collect())
}

/// `template.save!` after changing `preferences`, with `text` as Active Support encodes
/// it (`<`, `>`, `&` escaped). Like Active Record's `changed_in_place?`, only a text that
/// differs from the stored one is written (with `updated_at`).
pub async fn write_preferences_json(
    db: impl PgExecutor<'_>,
    id: i64,
    text: &str,
) -> Result<bool, DbError> {
    let result = sqlx::query!(
        "UPDATE templates SET preferences = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND preferences IS DISTINCT FROM $2",
        id,
        text,
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// [`write_preferences_json`] for `fields`.
pub async fn write_fields_json(
    db: impl PgExecutor<'_>,
    id: i64,
    text: &str,
) -> Result<bool, DbError> {
    let result = sqlx::query!(
        "UPDATE templates SET fields = $2, updated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1 AND fields IS DISTINCT FROM $2",
        id,
        text,
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// `template.template_sharings.exists?(account_id: account.testing_accounts)`.
pub async fn shared_with_testing_accounts(
    db: impl PgExecutor<'_>,
    template_id: i64,
    account_id: i64,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM template_sharings
             WHERE template_id = $1 AND account_id IN (
               SELECT linked_account_id FROM account_linked_accounts
               WHERE account_id = $2 AND account_type = 'testing')) AS "e!""#,
        template_id,
        account_id
    )
    .fetch_one(db)
    .await?)
}

/// `account.account_configs.exists?(key:, value:)`: `value` as its stored JSON text.
pub async fn account_config_has_value(
    db: impl PgExecutor<'_>,
    account_id: i64,
    key: &str,
    value: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM account_configs
                          WHERE account_id = $1 AND key = $2 AND value = $3) AS "e!""#,
        account_id,
        key,
        value
    )
    .fetch_one(db)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_folder_names_like_rails() {
        assert_eq!(split_full_name("Sales"), ("Sales".into(), None));
        assert_eq!(
            split_full_name("  Sales  /  EU   2026 "),
            ("Sales".into(), Some("EU 2026".into()))
        );
        assert_eq!(
            split_full_name("A / B / C"),
            ("A".into(), Some("B / C".into()))
        );
    }
}
