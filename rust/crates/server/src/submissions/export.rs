//! `SubmissionsExportController` (`/templates/:template_id/submissions_export`) and
//! `Submissions::GenerateExportFiles`: the export modal and the CSV and XLSX files of a
//! template's submissions, with the template page's search and filters.
//!
//! Not supported yet (422): formats other than `csv` and `xlsx` (Rails renders no
//! template for them), and the modal in the Hotwire Native apps.

use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use loco_db::{
    submissions::{self, Submission, SubmissionFilter, Submitter},
    templates::{Page, Template},
    users,
};
use serde_json::{Value, json};

use crate::{
    api::{
        self, Params,
        create::values::ruby_to_s,
        serialize::{Load, SubmissionData, Urls},
        submissions::FilterParams,
    },
    auth::{Auth, MaybeAuth, RequireAuth},
    errors::AppError,
    locale,
    session::Session,
    state::AppState,
    templates::{
        folders::{hotwire_native, render_modal, turbo_frame_request},
        uploads::authorized_template,
    },
    xlsx::{self, Cell},
};

/// `params.permit(:q, :archived, *Submissions::Filter::ALLOWED_PARAMS)`.
const MODAL_PARAMS: &[&str] = &[
    "q",
    "archived",
    "author",
    "status",
    "template_id",
    "folder",
    "completed_at_from",
    "completed_at_to",
    "created_at_from",
    "created_at_to",
];

/// `GET /templates/:template_id/submissions_export/new`: the export modal.
pub async fn new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let template =
        match authorized_template(&state, &auth, &session, &headers, &template_id, &[]).await? {
            Ok(template) => template,
            Err(response) => return Ok(response),
        };
    if hotwire_native(&headers) && !turbo_frame_request(&headers) {
        return Ok(api::unprocessable(
            "The export modal in the Hotwire Native apps is not supported yet",
        ));
    }
    // Permitted scalars; the path's `template_id` wins over the query's.
    let mut permitted: Vec<(String, String)> = MODAL_PARAMS
        .iter()
        .filter_map(|&key| {
            let value = if key == "template_id" {
                template_id.clone()
            } else {
                match params.0.get(key)? {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => return None,
                }
            };
            Some((key.to_owned(), value))
        })
        .collect();
    let buttons: Vec<Value> = ["xlsx", "csv"]
        .iter()
        .map(|format| {
            permitted.push(("format".to_owned(), (*format).to_owned()));
            let mut sorted = permitted.clone();
            permitted.pop();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            json!({ "format": format, "params": sorted })
        })
        .collect();
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "submissions_export/new.html",
        json!({
            "export_path": format!("/templates/{}/submissions_export", template.id),
            "export_buttons": buttons,
        }),
    )
}

/// The request parts the export handlers pass on.
struct ExportRequest {
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    template_id: String,
    params: Params,
}

/// `GET /templates/:template_id/submissions_export?format=csv|xlsx`.
pub async fn index(
    State(state): State<AppState>,
    MaybeAuth(auth): MaybeAuth,
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let format = params.str("format");
    let request = ExportRequest {
        session,
        headers,
        uri,
        template_id,
        params,
    };
    export(&state, auth, &request, format.as_deref()).await
}

/// `GET /templates/:template_id/submissions_export.csv`.
pub async fn index_csv(
    State(state): State<AppState>,
    MaybeAuth(auth): MaybeAuth,
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let request = ExportRequest {
        session,
        headers,
        uri,
        template_id,
        params,
    };
    export(&state, auth, &request, Some("csv")).await
}

/// `GET /templates/:template_id/submissions_export.xlsx`.
pub async fn index_xlsx(
    State(state): State<AppState>,
    MaybeAuth(auth): MaybeAuth,
    session: Session,
    headers: HeaderMap,
    uri: Uri,
    Path(template_id): Path<String>,
    params: Params,
) -> Result<Response, AppError> {
    let request = ExportRequest {
        session,
        headers,
        uri,
        template_id,
        params,
    };
    export(&state, auth, &request, Some("xlsx")).await
}

/// A response with a plain body and the given content type.
fn plain(status: StatusCode, content_type: &'static str, body: String) -> Response {
    let mut response = (status, body).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

/// Devise's failure app for signed-out requests: non-navigational formats get 401 (CSV
/// as `text/csv`, XLSX, which has no registered MIME type, as `text/html`), HTML a
/// redirect to sign in. With no users at all, `maybe_redirect_to_setup` comes first.
async fn signed_out(
    state: &AppState,
    request: &ExportRequest,
    format: Option<&str>,
) -> Result<Response, AppError> {
    if !users::any_exist(&state.db).await? {
        return Ok(crate::request::found("/setup"));
    }
    let message = || {
        state.views.t(
            locale::DEFAULT_LOCALE,
            "devise.failure.unauthenticated",
            &[],
        )
    };
    Ok(match format {
        None | Some("html") => {
            crate::auth::reject(
                state,
                &request.session,
                &Method::GET,
                &request.uri,
                &request.headers,
            )
            .await?
        }
        Some("csv") => plain(
            StatusCode::UNAUTHORIZED,
            "text/csv; charset=utf-8",
            message(),
        ),
        Some("xlsx") => plain(
            StatusCode::UNAUTHORIZED,
            "text/html; charset=utf-8",
            message(),
        ),
        Some("json") => api::render(StatusCode::UNAUTHORIZED, &json!({ "error": message() })),
        Some(_) => api::unprocessable("Signed-out requests for this format are not supported yet"),
    })
}

async fn export(
    state: &AppState,
    auth: Option<Auth>,
    request: &ExportRequest,
    format: Option<&str>,
) -> Result<Response, AppError> {
    let Some(auth) = auth else {
        return signed_out(state, request, format).await;
    };
    let ExportRequest {
        session,
        headers,
        template_id,
        params,
        ..
    } = request;
    let template = match authorized_template(state, &auth, session, headers, template_id, &[]).await
    {
        Ok(Ok(template)) => template,
        Ok(Err(response)) => return Ok(response),
        // The 404 page, served as the requested format's type.
        Err(AppError::Status(StatusCode::NOT_FOUND)) if format == Some("csv") => {
            let mut response = AppError::Status(StatusCode::NOT_FOUND).into_response();
            response
                .extensions_mut()
                .insert(crate::errors::ErrorContentType("text/csv; charset=utf-8"));
            return Ok(response);
        }
        Err(err) => return Err(err),
    };
    let Some(format @ ("csv" | "xlsx")) = format else {
        return Ok(api::unprocessable(
            "Exporting submissions in formats other than CSV and XLSX is not supported yet",
        ));
    };
    let locale = locale::app_locale(state, Some(&auth), None);
    let filename = format!("{}.{format}", template.name);
    let Some(disposition) = crate::disk::send_data_disposition("attachment", &filename, &locale)
    else {
        return Ok(api::unprocessable(
            "Exporting a template whose name needs Ukrainian transliteration is not supported yet",
        ));
    };

    let list = export_submissions(state, &auth, &template, params).await?;
    let rows = build_table_rows(state, &locale, &list).await?;
    let headers_row = build_headers(&rows);

    let (body, content_type) = if format == "csv" {
        (rows_to_csv(&headers_row, &rows).into_bytes(), "text/csv")
    } else {
        let now = Utc::now().naive_utc();
        let sheet = now.date().format("%Y-%m-%d").to_string();
        (
            rows_to_xlsx(&headers_row, &rows, &sheet, now),
            "application/octet-stream",
        )
    };
    let mut response = (StatusCode::OK, body).into_response();
    let response_headers = response.headers_mut();
    response_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        response_headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response_headers.insert(
        "content-transfer-encoding",
        HeaderValue::from_static("binary"),
    );
    Ok(response)
}

/// `@template.submissions` in the account (`accessible_by`), active or archived
/// (`archived=true`), searched with `search_values: true`, filtered and ordered by id.
async fn export_submissions(
    state: &AppState,
    auth: &Auth,
    template: &Template,
    params: &Params,
) -> Result<Vec<Submission>, AppError> {
    let mut scope = FilterParams::load(state, auth, params).await?;
    scope.search_values();
    let filter = SubmissionFilter {
        // `Submissions::Filter`'s `template_id` is the path's, the template itself.
        template_id: Some(template.id),
        archived: Some(params.str("archived").as_deref() == Some("true")),
        ..scope.filter(auth.account.id)
    };
    let page = Page {
        limit: i64::MAX,
        after: None,
        before: None,
    };
    let mut list = submissions::list(&state.db, &filter, page).await?;
    list.reverse();
    Ok(list)
}

/// A column of a row: its name and value (`nil` is `None`).
struct Column {
    name: String,
    value: Option<Value>,
}

/// `I18n.t(key)` outside views: Rails' missing translation text when there is none.
fn translate(state: &AppState, locale: &str, key: &str) -> String {
    state
        .views
        .i18n()
        .translate(locale, key, &[])
        .unwrap_or_else(|| format!("Translation missing: {locale}.{key}"))
}

/// `column_name`.
fn column_name(name: &str, submitter_name: &str, submitters_count: usize) -> String {
    if submitters_count > 1 {
        format!("{submitter_name} - {name}")
    } else {
        name.to_owned()
    }
}

/// `value.blank?` of a string.
fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim().is_empty())
}

/// A JSON column that is `nil` in Rails (`NULL` or JSON `null`).
fn present_json(value: Option<&loco_db::JsonText>) -> Option<&Value> {
    value.map(|v| &v.0).filter(|v| !v.is_null())
}

/// `build_table_rows`.
async fn build_table_rows(
    state: &AppState,
    locale: &str,
    list: &[Submission],
) -> Result<Vec<Vec<Column>>, AppError> {
    let urls = Urls::new(state, list.first().map_or(0, |s| s.account_id)).await?;
    let data = SubmissionData::load(
        state,
        list,
        Load {
            events: false,
            documents: true,
            attachments: true,
        },
    )
    .await?;
    // `submission.submitters` comes from an unordered preload: Postgres' physical order.
    let ids: Vec<i64> = list.iter().map(|s| s.id).collect();
    let position: HashMap<i64, usize> = submissions::submitter_ids_in_heap_order(&state.db, &ids)
        .await?
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let t = |key: &str| translate(state, locale, key);
    let labels = [
        t("name"),
        t("email"),
        t("phone"),
        t("status"),
        t("completed_at"),
        t("link"),
    ];
    let document_label = t("document");

    let mut rows = Vec::with_capacity(list.len());
    for submission in list {
        let template = data.template(submission);
        let mut submitters: Vec<&Submitter> = data.submitters_of(submission.id).iter().collect();
        submitters.sort_by_key(|s| position.get(&s.id).copied().unwrap_or(usize::MAX));
        let submitters_count = submitters.len();
        // `submitters.select(&:completed_at?).max_by(&:completed_at)`
        let mut last_completed: Option<&Submitter> = None;
        for &s in &submitters {
            if let Some(at) = s.completed_at
                && last_completed.is_none_or(|l| l.completed_at.is_some_and(|l| at > l))
            {
                last_completed = Some(s);
            }
        }

        let template_submitters = present_json(submission.template_submitters.as_ref())
            .or_else(|| template.map(|t| &t.submitters.0));
        let fields = present_json(submission.template_fields.as_ref())
            .or_else(|| template.map(|t| &t.fields.0));

        let mut row = Vec::new();
        for submitter in submitters {
            let Some(entry) = template_submitters
                .and_then(Value::as_array)
                .and_then(|list| {
                    list.iter()
                        .find(|s| s.get("uuid").and_then(Value::as_str) == Some(&submitter.uuid))
                })
            else {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "undefined method '[]' for nil (submitter {} not in template_submitters)",
                    submitter.id
                )));
            };
            let submitter_name = entry.get("name").map(ruby_to_s).unwrap_or_default();
            let name = |label: &str| column_name(label, &submitter_name, submitters_count);

            // `build_submission_data`, without blank values.
            let completed_at = submitter
                .completed_at
                .map(|at| at.format("%Y-%m-%d %H:%M:%S UTC").to_string());
            let link = submitter
                .completed_at
                .is_none()
                .then(|| urls.submit_form(&submitter.slug));
            let details = [
                submitter.name.clone(),
                submitter.email.clone(),
                submitter.phone.clone(),
                Some(submitter.status().to_owned()),
                completed_at,
                link,
            ];
            for (label, value) in labels.iter().zip(details) {
                if !blank(value.as_deref()) {
                    row.push(Column {
                        name: name(label),
                        value: value.map(Value::String),
                    });
                }
            }

            let Some(fields) = fields else {
                return Err(AppError::Internal(anyhow::anyhow!(
                    "undefined method 'fields' for nil (submission {})",
                    submission.id
                )));
            };
            for column in submitter_formatted_fields(state, locale, &urls, &data, fields, submitter)
            {
                row.push(Column {
                    name: name(&column.name),
                    value: column.value,
                });
            }

            if last_completed.is_some_and(|l| l.id == submitter.id) {
                for (index, (_, blob)) in
                    data.submitter_documents_of(submitter.id).iter().enumerate()
                {
                    row.push(Column {
                        name: format!("{document_label} {}", index + 1),
                        value: Some(Value::String(urls.blob(blob))),
                    });
                }
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

/// `submitter_formatted_fields`: the submitter's fields, named (or numbered by type) with
/// their values; images, signatures and files as proxy URLs.
fn submitter_formatted_fields(
    state: &AppState,
    locale: &str,
    urls: &Urls<'_>,
    data: &SubmissionData,
    fields: &Value,
    submitter: &Submitter,
) -> Vec<Column> {
    let attachments: HashMap<&str, &loco_storage::Blob> = data
        .submitter_attachments_of(submitter.id)
        .iter()
        .map(|(a, b)| (a.uuid.as_str(), b))
        .collect();
    let url = |uuid: &Value| {
        uuid.as_str()
            .and_then(|uuid| attachments.get(uuid))
            .map(|blob| urls.blob(blob))
    };
    let mut counters: HashMap<String, usize> = HashMap::new();
    let mut columns = Vec::new();
    for field in fields.as_array().into_iter().flatten() {
        if field.get("submitter_uuid").and_then(Value::as_str) != Some(&submitter.uuid) {
            continue;
        }
        let field_type = field.get("type").map(ruby_to_s).unwrap_or_default();
        let counter = counters.entry(field_type.clone()).or_insert(0);
        *counter += 1;
        let counter = *counter;
        let name = match field.get("name") {
            Some(name) if !api::create::values::blank(Some(name)) => ruby_to_s(name),
            _ => format!(
                "{} {counter}",
                translate(state, locale, &format!("{field_type}_field"))
            ),
        };
        let submitter_value = field
            .get("uuid")
            .map(ruby_to_s)
            .and_then(|uuid| submitter.values.0.get(&uuid).cloned());
        let value = match field_type.as_str() {
            "image" | "signature" => submitter_value.as_ref().and_then(url).map(Value::String),
            "file" => {
                // `Array.wrap(value).compact_blank`
                let items = match submitter_value {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(items)) => items,
                    Some(other) => vec![other],
                };
                Some(Value::Array(
                    items
                        .iter()
                        .filter(|v| !api::create::values::blank(Some(v)))
                        .filter_map(url)
                        .map(Value::String)
                        .collect(),
                ))
            }
            _ => submitter_value,
        };
        columns.push(Column { name, value });
    }
    columns
}

/// `build_headers`: the column names in the order they first appear.
fn build_headers(rows: &[Vec<Column>]) -> Vec<String> {
    let mut headers: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for column in rows.iter().flatten() {
        if seen.insert(column.name.as_str()) {
            headers.push(column.name.clone());
        }
    }
    headers
}

/// `extract_columns`: the value of the first column with each name.
fn extract_columns<'r>(row: &'r [Column], headers: &[String]) -> Vec<Option<&'r Value>> {
    headers
        .iter()
        .map(|key| {
            row.iter()
                .find(|c| &c.name == key)
                .and_then(|c| c.value.as_ref())
        })
        .collect()
}

/// `CSVSafe#sanitize_field` and Ruby's CSV quoting (`String(field)`, `quote_empty`).
fn csv_field(value: Option<&Value>) -> String {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return String::new();
    };
    let text = ruby_to_s(value);
    let text = if value.is_number() {
        text
    } else {
        crate::csv::safe(&text)
    };
    crate::csv::quote(&text)
}

/// `rows_to_csv`.
fn rows_to_csv(headers: &[String], rows: &[Vec<Column>]) -> String {
    let mut csv = String::new();
    let header_values: Vec<Value> = headers.iter().map(|h| Value::String(h.clone())).collect();
    let line: Vec<String> = header_values.iter().map(|h| csv_field(Some(h))).collect();
    csv.push_str(&line.join(","));
    csv.push('\n');
    for row in rows {
        let line: Vec<String> = extract_columns(row, headers)
            .into_iter()
            .map(csv_field)
            .collect();
        csv.push_str(&line.join(","));
        csv.push('\n');
    }
    csv
}

/// A value as `Xlsxtream::Row` writes it.
fn xlsx_cell(value: Option<&Value>) -> Option<Cell> {
    match value? {
        Value::Null => None,
        Value::Bool(b) => Some(Cell::Bool(*b)),
        number @ Value::Number(_) => Some(Cell::Number(ruby_to_s(number))),
        other => Some(Cell::Text(ruby_to_s(other))),
    }
}

/// `rows_to_xlsx`: a worksheet named after today's date.
fn rows_to_xlsx(
    headers: &[String],
    rows: &[Vec<Column>],
    sheet: &str,
    now: chrono::NaiveDateTime,
) -> Vec<u8> {
    let mut table: Vec<Vec<Option<Cell>>> = Vec::with_capacity(rows.len() + 1);
    table.push(
        headers
            .iter()
            .map(|h| Some(Cell::Text(h.clone())))
            .collect(),
    );
    for row in rows {
        table.push(
            extract_columns(row, headers)
                .into_iter()
                .map(xlsx_cell)
                .collect(),
        );
    }
    xlsx::workbook(sheet, &table, now)
}
