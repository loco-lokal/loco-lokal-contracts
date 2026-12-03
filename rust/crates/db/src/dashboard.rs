//! Queries of the dashboard pages: `TemplatesDashboardController`,
//! `SubmissionsDashboardController` and `SearchController`.

use chrono::NaiveDateTime;
use sqlx::PgExecutor;

use crate::{DbError, templates::Folder};

/// The top-level folders `TemplatesDashboardController#index` lists: those of the account
/// with an active template, or with a subfolder that has one
/// (`TemplateFolders.filter_active_folders`), except `exclude_id` (the default folder
/// without a search), matching the `ILIKE` pattern, in `TemplateFolders.sort` order.
pub async fn root_folders(
    db: impl PgExecutor<'_>,
    account_id: i64,
    exclude_id: Option<i64>,
    like: Option<&str>,
    order: &str,
) -> Result<Vec<Folder>, DbError> {
    Ok(sqlx::query_as!(
        Folder,
        r#"SELECT f.id AS "id!", f.name AS "name!", f.author_id AS "author_id!",
                  f.account_id AS "account_id!", f.archived_at, f.parent_folder_id,
                  f.name AS "full_name!"
           FROM template_folders f
           LEFT JOIN (SELECT t.folder_id, MAX(t.updated_at) AS updated_at_max,
                             MAX(sb.created_at) AS submission_created_at_max
                      FROM templates t LEFT JOIN submissions sb ON sb.template_id = t.id
                      WHERE t.account_id = $1 GROUP BY t.folder_id) u ON u.folder_id = f.id
           WHERE f.account_id = $1 AND f.parent_folder_id IS NULL
             AND ($2::bigint IS NULL OR f.id <> $2)
             AND (EXISTS (SELECT 1 FROM templates t
                          WHERE t.account_id = $1 AND t.archived_at IS NULL AND t.folder_id = f.id)
                  OR EXISTS (SELECT 1 FROM template_folders s
                             WHERE s.parent_folder_id = f.id AND EXISTS (
                               SELECT 1 FROM templates t WHERE t.account_id = $1
                                 AND t.archived_at IS NULL AND t.folder_id = s.id)))
             AND ($3::text IS NULL OR LOWER(f.name) ILIKE $3)
           ORDER BY
             CASE WHEN $4 = 'name' THEN f.name END ASC,
             CASE WHEN $4 = 'used_at' THEN
               CASE WHEN u.submission_created_at_max > u.updated_at_max
                    THEN u.submission_created_at_max ELSE u.updated_at_max END
             END DESC,
             CASE WHEN $4 NOT IN ('name', 'used_at') THEN f.id END DESC"#,
        account_id,
        exclude_id,
        like,
        order,
    )
    .fetch_all(db)
    .await?)
}

/// `current_account.templates.archived.exists?`.
pub async fn archived_templates_exist(
    db: impl PgExecutor<'_>,
    account_id: i64,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM templates
             WHERE account_id = $1 AND archived_at IS NOT NULL) AS "e!""#,
        account_id
    )
    .fetch_one(db)
    .await?)
}

/// The "view archived" link of the submissions list: archived submissions, or archived
/// templates with submissions.
pub async fn archived_submissions_exist(
    db: impl PgExecutor<'_>,
    account_id: i64,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT (EXISTS (SELECT 1 FROM submissions
                     WHERE account_id = $1 AND archived_at IS NOT NULL)
                   OR EXISTS (SELECT 1 FROM templates t
                     WHERE t.account_id = $1 AND t.archived_at IS NOT NULL
                       AND EXISTS (SELECT 1 FROM submissions s WHERE s.template_id = t.id)))
           AS "e!""#,
        account_id
    )
    .fetch_one(db)
    .await?)
}

/// The filters of the submission lists (`Submissions.search` and `Submissions::Filter`
/// over `Submission.accessible_by(current_ability).left_joins(:template)`).
#[derive(Clone, Debug, Default)]
pub struct SubmissionListFilter<'a> {
    pub account_id: i64,
    /// `false`: active submissions of active (or no) templates; `true`: archived
    /// submissions or submissions of archived templates (`SearchController`).
    pub archived: bool,
    /// `Submissions.fulltext_search`: these submission ids…
    pub ids: Option<&'a [i64]>,
    /// …or the submissions of these templates (`search_template: true`).
    pub template_ids: Option<&'a [i64]>,
    /// `Submissions.plain_search`: submitters' email, phone or name, or the template's
    /// name, matching this lowercase `ILIKE` pattern.
    pub like: Option<&'a str>,
    /// `-1` matches no user, as `created_by_user_id: user&.id || -1` does.
    pub created_by_user_id: Option<i64>,
    pub template_id: Option<i64>,
    /// `filter_by_folder` (an inner join on the template).
    pub folder_ids: Option<&'a [i64]>,
    pub status: Option<&'a str>,
    pub created_at_from: Option<NaiveDateTime>,
    pub created_at_to: Option<NaiveDateTime>,
    pub completed_at_from: Option<NaiveDateTime>,
    pub completed_at_to: Option<NaiveDateTime>,
    /// `order(completed_at: :desc)` instead of `order(id: :desc)`.
    pub order_completed: bool,
    /// `search_template: true`: `like` also matches the template's name.
    pub search_template: bool,
}

/// A submission row of the lists (`Submission.select_for_list`) with its template and
/// author.
#[derive(Clone, Debug)]
pub struct ListedSubmission {
    pub id: i64,
    pub name: Option<String>,
    pub completed_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub archived_at: Option<NaiveDateTime>,
    pub expire_at: Option<NaiveDateTime>,
    pub template_id: Option<i64>,
    pub template_submitters: Option<String>,
    pub template_name: Option<String>,
    pub template_archived_at: Option<NaiveDateTime>,
    pub template_submitters_json: Option<String>,
    pub template_account_id: Option<i64>,
    pub template_author_email: Option<String>,
    pub template_author_first_name: Option<String>,
    pub template_author_last_name: Option<String>,
    pub created_by_email: Option<String>,
    pub created_by_first_name: Option<String>,
    pub created_by_last_name: Option<String>,
}

/// A page of the submissions matching `filter`; `limit` `None` lists them all.
pub async fn list_submissions(
    db: impl PgExecutor<'_>,
    filter: &SubmissionListFilter<'_>,
    limit: Option<i64>,
    offset: i64,
) -> Result<Vec<ListedSubmission>, DbError> {
    let completed_filter = filter.completed_at_from.is_some() || filter.completed_at_to.is_some();
    Ok(sqlx::query_as!(
        ListedSubmission,
        r#"SELECT s.id, s.name, s.completed_at, s.created_at, s.archived_at, s.expire_at,
                  s.template_id, s.template_submitters,
                  t.name AS "template_name?", t.archived_at AS "template_archived_at?",
                  t.submitters AS "template_submitters_json?",
                  t.account_id AS "template_account_id?",
                  a.email AS "template_author_email?",
                  a.first_name AS "template_author_first_name?",
                  a.last_name AS "template_author_last_name?",
                  c.email AS "created_by_email?", c.first_name AS "created_by_first_name?",
                  c.last_name AS "created_by_last_name?"
           FROM submissions s
           LEFT JOIN templates t ON t.id = s.template_id
           LEFT JOIN users a ON a.id = t.author_id
           LEFT JOIN users c ON c.id = s.created_by_user_id
           WHERE s.account_id = $1
             AND (CASE WHEN $2 THEN s.archived_at IS NOT NULL OR t.archived_at IS NOT NULL
                       ELSE s.archived_at IS NULL AND t.archived_at IS NULL END)
             AND (($3::bigint[] IS NULL AND $4::bigint[] IS NULL)
                  OR s.id = ANY($3) OR s.template_id = ANY($4))
             AND ($5::text IS NULL OR EXISTS (
                   SELECT 1 FROM submitters r WHERE r.submission_id = s.id
                     AND (LOWER(r.email) ILIKE $5 OR r.phone ILIKE $5 OR LOWER(r.name) ILIKE $5))
                  OR ($18 AND LOWER(t.name) ILIKE $5))
             AND ($6::bigint IS NULL OR s.created_by_user_id = $6)
             AND ($7::bigint IS NULL OR s.template_id = $7)
             AND ($8::bigint[] IS NULL OR t.folder_id = ANY($8))
             AND (CASE $9::text
               WHEN 'pending' THEN s.completed_at IS NULL
                 AND (s.expire_at IS NULL OR s.expire_at >= (now() AT TIME ZONE 'utc'))
               WHEN 'completed' THEN s.completed_at IS NOT NULL
               WHEN 'declined' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.declined_at IS NOT NULL)
               WHEN 'expired' THEN s.expire_at <= (now() AT TIME ZONE 'utc')
                 AND s.completed_at IS NULL
               WHEN 'sent' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.opened_at IS NULL
                   AND r.completed_at IS NULL AND r.declined_at IS NULL
                   AND r.sent_at IS NOT NULL)
               WHEN 'opened' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.completed_at IS NULL
                   AND r.declined_at IS NULL AND r.opened_at IS NOT NULL)
               WHEN 'partially_completed' THEN s.completed_at IS NULL AND EXISTS (
                 SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.completed_at IS NOT NULL)
               ELSE true END)
             AND ($10::timestamp IS NULL OR s.id >= COALESCE((
                   SELECT x.id FROM submissions x WHERE x.created_at >= $10
                   ORDER BY x.created_at, x.id LIMIT 1), 9223372036854775807))
             AND ($11::timestamp IS NULL OR s.id <= COALESCE((
                   SELECT x.id FROM submissions x WHERE x.created_at <= $11
                   ORDER BY x.created_at DESC, x.id DESC LIMIT 1), 0))
             AND (NOT $12 OR s.completed_at IS NOT NULL)
             AND ($13::timestamp IS NULL OR s.completed_at >= $13)
             AND ($14::timestamp IS NULL OR s.completed_at <= $14)
           ORDER BY CASE WHEN $15 THEN s.completed_at END DESC, s.id DESC
           LIMIT $16 OFFSET $17"#,
        filter.account_id,
        filter.archived,
        filter.ids,
        filter.template_ids,
        filter.like,
        filter.created_by_user_id,
        filter.template_id,
        filter.folder_ids,
        filter.status,
        filter.created_at_from,
        filter.created_at_to,
        completed_filter,
        filter.completed_at_from,
        filter.completed_at_to,
        filter.order_completed,
        limit,
        offset,
        filter.search_template,
    )
    .fetch_all(db)
    .await?)
}

/// The number of submissions matching `filter`.
pub async fn count_submissions(
    db: impl PgExecutor<'_>,
    filter: &SubmissionListFilter<'_>,
) -> Result<i64, DbError> {
    let completed_filter = filter.completed_at_from.is_some() || filter.completed_at_to.is_some();
    Ok(sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!"
           FROM submissions s
           LEFT JOIN templates t ON t.id = s.template_id
           WHERE s.account_id = $1
             AND (CASE WHEN $2 THEN s.archived_at IS NOT NULL OR t.archived_at IS NOT NULL
                       ELSE s.archived_at IS NULL AND t.archived_at IS NULL END)
             AND (($3::bigint[] IS NULL AND $4::bigint[] IS NULL)
                  OR s.id = ANY($3) OR s.template_id = ANY($4))
             AND ($5::text IS NULL OR EXISTS (
                   SELECT 1 FROM submitters r WHERE r.submission_id = s.id
                     AND (LOWER(r.email) ILIKE $5 OR r.phone ILIKE $5 OR LOWER(r.name) ILIKE $5))
                  OR ($15 AND LOWER(t.name) ILIKE $5))
             AND ($6::bigint IS NULL OR s.created_by_user_id = $6)
             AND ($7::bigint IS NULL OR s.template_id = $7)
             AND ($8::bigint[] IS NULL OR t.folder_id = ANY($8))
             AND (CASE $9::text
               WHEN 'pending' THEN s.completed_at IS NULL
                 AND (s.expire_at IS NULL OR s.expire_at >= (now() AT TIME ZONE 'utc'))
               WHEN 'completed' THEN s.completed_at IS NOT NULL
               WHEN 'declined' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.declined_at IS NOT NULL)
               WHEN 'expired' THEN s.expire_at <= (now() AT TIME ZONE 'utc')
                 AND s.completed_at IS NULL
               WHEN 'sent' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.opened_at IS NULL
                   AND r.completed_at IS NULL AND r.declined_at IS NULL
                   AND r.sent_at IS NOT NULL)
               WHEN 'opened' THEN EXISTS (SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.completed_at IS NULL
                   AND r.declined_at IS NULL AND r.opened_at IS NOT NULL)
               WHEN 'partially_completed' THEN s.completed_at IS NULL AND EXISTS (
                 SELECT 1 FROM submitters r
                 WHERE r.submission_id = s.id AND r.completed_at IS NOT NULL)
               ELSE true END)
             AND ($10::timestamp IS NULL OR s.id >= COALESCE((
                   SELECT x.id FROM submissions x WHERE x.created_at >= $10
                   ORDER BY x.created_at, x.id LIMIT 1), 9223372036854775807))
             AND ($11::timestamp IS NULL OR s.id <= COALESCE((
                   SELECT x.id FROM submissions x WHERE x.created_at <= $11
                   ORDER BY x.created_at DESC, x.id DESC LIMIT 1), 0))
             AND (NOT $12 OR s.completed_at IS NOT NULL)
             AND ($13::timestamp IS NULL OR s.completed_at >= $13)
             AND ($14::timestamp IS NULL OR s.completed_at <= $14)"#,
        filter.account_id,
        filter.archived,
        filter.ids,
        filter.template_ids,
        filter.like,
        filter.created_by_user_id,
        filter.template_id,
        filter.folder_ids,
        filter.status,
        filter.created_at_from,
        filter.created_at_to,
        completed_filter,
        filter.completed_at_from,
        filter.completed_at_to,
        filter.search_template,
    )
    .fetch_one(db)
    .await?)
}

/// A submitter of a listed submission.
#[derive(Clone, Debug)]
pub struct ListedSubmitter {
    pub id: i64,
    pub submission_id: i64,
    pub uuid: String,
    pub slug: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub sent_at: Option<NaiveDateTime>,
    pub opened_at: Option<NaiveDateTime>,
    pub completed_at: Option<NaiveDateTime>,
    pub declined_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    /// `submitter.start_form_submission_events.any?`.
    pub started: bool,
}

/// The submitters of these submissions. Like Rails' `preload(:submitters)`, the query
/// has no `ORDER BY`: the search rows list them in the table's order.
pub async fn listed_submitters(
    db: impl PgExecutor<'_>,
    submission_ids: &[i64],
) -> Result<Vec<ListedSubmitter>, DbError> {
    Ok(sqlx::query_as!(
        ListedSubmitter,
        r#"SELECT r.id, r.submission_id, r.uuid, r.slug, r.name, r.email, r.phone, r.sent_at,
                  r.opened_at, r.completed_at, r.declined_at, r.created_at,
                  EXISTS (SELECT 1 FROM submission_events e
                          WHERE e.submitter_id = r.id AND e.event_type = 'start_form')
                    AS "started!"
           FROM submitters r WHERE r.submission_id = ANY($1)"#,
        submission_ids
    )
    .fetch_all(db)
    .await?)
}

/// The users the author filter offers (`current_account.users.accessible_by(...)
/// .where.not(role: :integration)`): `(first_name, last_name, email)`. Like Rails' query,
/// this one has no `ORDER BY`, so both return the table's order.
pub async fn author_options(
    db: impl PgExecutor<'_>,
    account_id: i64,
) -> Result<Vec<(Option<String>, Option<String>, String)>, DbError> {
    Ok(sqlx::query!(
        "SELECT first_name, last_name, email FROM users
         WHERE account_id = $1 AND role <> 'integration'",
        account_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.first_name, r.last_name, r.email))
    .collect())
}

/// A user of the account by email: `(first_name, last_name)`.
pub async fn account_user_by_email(
    db: impl PgExecutor<'_>,
    account_id: i64,
    email: &str,
) -> Result<Option<(Option<String>, Option<String>)>, DbError> {
    Ok(sqlx::query!(
        "SELECT first_name, last_name FROM users WHERE account_id = $1 AND email = $2
         ORDER BY id LIMIT 1",
        account_id,
        email
    )
    .fetch_optional(db)
    .await?
    .map(|r| (r.first_name, r.last_name)))
}

/// A folder of the search results (`search/_folder`).
#[derive(Clone, Debug)]
pub struct SearchFolder {
    pub id: i64,
    pub name: String,
    pub parent_name: Option<String>,
}

/// `SearchController#filter_folders`: the account's folders (not the default one) with
/// an active template or a subfolder with one, under `parent_ids`, by `author_id`,
/// matching the `ILIKE` pattern, by name.
#[allow(clippy::too_many_arguments)]
pub async fn search_folders(
    db: impl PgExecutor<'_>,
    account_id: i64,
    default_id: i64,
    parent_ids: Option<&[i64]>,
    author_id: Option<i64>,
    like: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SearchFolder>, DbError> {
    Ok(sqlx::query_as!(
        SearchFolder,
        r#"SELECT f.id, f.name, p.name AS "parent_name?"
           FROM template_folders f
           LEFT JOIN template_folders p ON p.id = f.parent_folder_id
           WHERE f.account_id = $1 AND f.id <> $2
             AND ($3::bigint[] IS NULL OR f.parent_folder_id = ANY($3))
             AND ($4::bigint IS NULL OR f.author_id = $4)
             AND (EXISTS (SELECT 1 FROM templates t
                          WHERE t.account_id = $1 AND t.archived_at IS NULL AND t.folder_id = f.id)
                  OR EXISTS (SELECT 1 FROM template_folders s
                             WHERE s.parent_folder_id = f.id AND EXISTS (
                               SELECT 1 FROM templates t WHERE t.account_id = $1
                                 AND t.archived_at IS NULL AND t.folder_id = s.id)))
             AND ($5::text IS NULL OR LOWER(f.name) ILIKE $5)
           ORDER BY f.name
           LIMIT $6 OFFSET $7"#,
        account_id,
        default_id,
        parent_ids,
        author_id,
        like,
        limit,
        offset,
    )
    .fetch_all(db)
    .await?)
}

/// A template of the search results (`search/_template`).
#[derive(Clone, Debug)]
pub struct SearchTemplate {
    pub id: i64,
    pub name: String,
    pub created_at: NaiveDateTime,
    pub folder_name: String,
    pub folder_parent_name: Option<String>,
    pub author_email: String,
    pub author_first_name: Option<String>,
    pub author_last_name: Option<String>,
}

/// `SearchController#filter_templates`: the account's active (or archived) templates in
/// `folder_ids`, by `author_id`, among `ids` (full-text) or matching the `ILIKE` pattern,
/// newest first.
#[allow(clippy::too_many_arguments)]
pub async fn search_templates(
    db: impl PgExecutor<'_>,
    account_id: i64,
    archived: bool,
    folder_ids: Option<&[i64]>,
    author_id: Option<i64>,
    ids: Option<&[i64]>,
    like: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SearchTemplate>, DbError> {
    Ok(sqlx::query_as!(
        SearchTemplate,
        r#"SELECT t.id, t.name, t.created_at, f.name AS folder_name,
                  p.name AS "folder_parent_name?", u.email AS author_email,
                  u.first_name AS author_first_name, u.last_name AS author_last_name
           FROM templates t
           JOIN template_folders f ON f.id = t.folder_id
           LEFT JOIN template_folders p ON p.id = f.parent_folder_id
           JOIN users u ON u.id = t.author_id
           WHERE t.account_id = $1
             AND (CASE WHEN $2 THEN t.archived_at IS NOT NULL ELSE t.archived_at IS NULL END)
             AND ($3::bigint[] IS NULL OR t.folder_id = ANY($3))
             AND ($4::bigint IS NULL OR t.author_id = $4)
             AND ($5::bigint[] IS NULL OR t.id = ANY($5))
             AND ($6::text IS NULL OR LOWER(t.name) ILIKE $6)
           ORDER BY t.id DESC
           LIMIT $7 OFFSET $8"#,
        account_id,
        archived,
        folder_ids,
        author_id,
        ids,
        like,
        limit,
        offset,
    )
    .fetch_all(db)
    .await?)
}

/// `CompletedSubmitter.distinct.count(:submission_id)` (the landing page's counter).
pub async fn signed_submissions_count(db: impl PgExecutor<'_>) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT COUNT(DISTINCT submission_id) AS "count!" FROM completed_submitters"#
    )
    .fetch_one(db)
    .await?)
}
