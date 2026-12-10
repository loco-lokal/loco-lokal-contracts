//! The MCP server at `/mcp` (`McpController`, `Mcp::ProtocolController` and the tool
//! controllers under `app/controllers/mcp/`): JSON-RPC over HTTP, authenticated with an
//! MCP token (`Authorization: Bearer`), and only for accounts that enabled it.

use std::sync::OnceLock;

use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use loco_db::{
    JsonText, search as db_search,
    submissions::{self, SubmissionFilter},
    templates::{self, Page, Template, TemplateFilter},
    users,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{
    api::{self, create::values::ruby_to_s, like_pattern, templates::blank},
    auth::Auth,
    errors::AppError,
    state::AppState,
    webhooks::{self, EventRecord},
};

pub fn router() -> Router<AppState> {
    Router::new().route("/mcp", get(call).post(call))
}

/// `McpController::TOOLS`, as Rails serializes them.
const TOOLS: &str = include_str!("mcp_tools.json");

fn tools() -> &'static Value {
    static TOOLS_VALUE: OnceLock<Value> = OnceLock::new();
    TOOLS_VALUE.get_or_init(|| serde_json::from_str(TOOLS).expect("mcp_tools.json"))
}

// -- JSON -------------------------------------------------------------------------------

/// `JSON.generate` (json 2.21): what `render json:` writes in Rails 8.1, which no longer
/// escapes HTML entities. With `html`, `<`, `>` and `&` are escaped as
/// `ActiveSupport::JSON.encode` (`to_json`) does; U+2028 and U+2029 are not
/// (`escape_js_separators_in_json` is off in the 8.1 defaults).
fn generate(value: &Value, html: bool) -> String {
    fn write(out: &mut String, value: &Value, html: bool) {
        match value {
            Value::Number(n) if n.is_f64() => {
                out.push_str(&loco_rails_compat::json::float(
                    n.as_f64().unwrap_or_default(),
                ));
            }
            Value::String(s) => {
                let quoted = Value::String(s.clone()).to_string();
                if html {
                    for c in quoted.chars() {
                        match c {
                            '<' => out.push_str("\\u003c"),
                            '>' => out.push_str("\\u003e"),
                            '&' => out.push_str("\\u0026"),
                            c => out.push(c),
                        }
                    }
                } else {
                    out.push_str(&quoted);
                }
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(out, item, html);
                }
                out.push(']');
            }
            Value::Object(map) => {
                out.push('{');
                for (i, (key, item)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(out, &Value::String(key.clone()), html);
                    out.push(':');
                    write(out, item, html);
                }
                out.push('}');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    write(&mut out, value, html);
    out
}

fn render_json(status: StatusCode, value: &Value) -> Response {
    let mut response = (status, Body::from(generate(value, false))).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

/// `head status`.
fn head(status: StatusCode) -> Response {
    let mut response = status.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    response
}

/// What the request body is to `JSON.parse`.
enum ParsedBody {
    Parsed(Value),
    ParseError,
    /// Something the `json` gem reads in a way `serde_json` cannot reproduce.
    Unsupported(&'static str),
}

/// `JSON.parse(request.raw_post)`. The gem also skips `/* */` and `//` comments, which are
/// removed first; integers beyond 64 bits (which the gem keeps exact) are not supported.
fn parse_body(raw: &[u8]) -> ParsedBody {
    let Ok(text) = std::str::from_utf8(raw) else {
        return ParsedBody::Unsupported("MCP requests that are not UTF-8 are not supported yet");
    };
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut digits = String::new();
    // An integer literal `serde_json` would read as a float. `-0` is the integer 0 to the
    // gem, and -0.0 to `serde_json`.
    let flush = |digits: &mut String, out: &mut String| -> bool {
        if digits == "-0" {
            out.truncate(out.len() - 2);
            out.push('0');
        }
        let big = match digits.strip_prefix('-') {
            Some(d) => !d.is_empty() && digits.parse::<i64>().is_err(),
            None => !digits.is_empty() && digits.parse::<u64>().is_err(),
        };
        digits.clear();
        big
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if flush(&mut digits, &mut out) {
                    return ParsedBody::Unsupported(
                        "Integers beyond 64 bits in MCP requests are not supported yet",
                    );
                }
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => {
                            if let Some(next) = chars.next() {
                                out.push(next);
                            }
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if matches!(chars.peek(), Some('*' | '/')) => {
                if flush(&mut digits, &mut out) {
                    return ParsedBody::Unsupported(
                        "Integers beyond 64 bits in MCP requests are not supported yet",
                    );
                }
                if chars.next() == Some('*') {
                    let mut closed = false;
                    let mut previous = '\0';
                    for c in chars.by_ref() {
                        if previous == '*' && c == '/' {
                            closed = true;
                            break;
                        }
                        previous = c;
                    }
                    if !closed {
                        return ParsedBody::ParseError;
                    }
                } else {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                out.push(' ');
            }
            c if c.is_ascii_digit() || (c == '-' && digits.is_empty()) => {
                digits.push(c);
                out.push(c);
            }
            '.' | 'e' | 'E' if !digits.is_empty() => {
                // A float literal: `serde_json` reads it as `f64`, as the gem does.
                digits.clear();
                out.push(c);
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_digit() || matches!(next, '+' | '-' | '.' | 'e' | 'E') {
                        out.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
            c => {
                if flush(&mut digits, &mut out) {
                    return ParsedBody::Unsupported(
                        "Integers beyond 64 bits in MCP requests are not supported yet",
                    );
                }
                out.push(c);
            }
        }
    }
    if flush(&mut digits, &mut out) {
        return ParsedBody::Unsupported(
            "Integers beyond 64 bits in MCP requests are not supported yet",
        );
    }
    match serde_json::from_str(&out) {
        Ok(value) => ParsedBody::Parsed(value),
        Err(_) => ParsedBody::ParseError,
    }
}

// -- authentication ---------------------------------------------------------------------

/// `user_from_api_key`: `Authorization: Bearer <token>`.
async fn current_user(state: &AppState, headers: &HeaderMap) -> Result<Option<Auth>, AppError> {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
    else {
        return Ok(None);
    };
    // `/\ABearer\s+(.+)\z/`: the greedy `\s+` leaves the token without leading whitespace,
    // or only whitespace, which is blank.
    let Some(rest) = value.strip_prefix("Bearer") else {
        return Ok(None);
    };
    let token = rest.trim_start_matches([' ', '\t', '\r', '\n', '\x0b', '\x0c']);
    if token.len() == rest.len() || token.trim().is_empty() || token.contains('\n') {
        return Ok(None);
    }
    let sha256 = hex::encode(Sha256::digest(token.as_bytes()));
    let Some(user) = users::find_by_mcp_token_digest(&state.db, &sha256).await? else {
        return Ok(None);
    };
    let Some(account) = users::find_account(&state.db, user.account_id).await? else {
        return Ok(None);
    };
    Ok(Some(Auth {
        true_user: user.clone(),
        user,
        account,
    }))
}

// -- McpController#call -----------------------------------------------------------------

/// `McpController::TOOL_CONTROLLERS`.
const TOOL_NAMES: [&str; 5] = [
    "search_templates",
    "load_template",
    "create_template",
    "send_documents",
    "search_documents",
];

/// What `McpController#call` dispatches to.
enum Action {
    Ok,
    ParseError,
    Initialize,
    Initialized,
    Ping,
    ToolsList,
    Tool(&'static str),
    ToolNotFound,
    MethodNotFound,
}

/// `GET`/`POST /mcp`.
pub async fn call(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    // `McpBaseController`'s `before_action`s run for every action, the protocol's included.
    let Some(auth) = current_user(&state, &headers).await? else {
        return Ok(render_json(
            StatusCode::UNAUTHORIZED,
            &json!({ "error": "Not authenticated" }),
        ));
    };
    if !loco_db::mcp::enabled(&state.db, auth.account.id).await? {
        return Ok(render_json(
            StatusCode::FORBIDDEN,
            &json!({ "error": "MCP is disabled" }),
        ));
    }

    // `request.raw_post.blank?` (a binary string: ASCII whitespace).
    let (action, body) = if body
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r'))
    {
        (Action::Ok, Map::new())
    } else {
        match parse_body(&body) {
            ParsedBody::Unsupported(message) => return Ok(api::unprocessable(message)),
            ParsedBody::ParseError => (Action::ParseError, Map::new()),
            ParsedBody::Parsed(value) => {
                let body = match value {
                    Value::Object(map) => map,
                    _ => Map::new(),
                };
                let action = match body.get("method").and_then(Value::as_str) {
                    Some("initialize") => Action::Initialize,
                    Some("notifications/initialized") => Action::Initialized,
                    Some("ping") => Action::Ping,
                    Some("tools/list") => Action::ToolsList,
                    Some("tools/call") => {
                        let name = tool_name(&body)?.and_then(Value::as_str);
                        TOOL_NAMES
                            .iter()
                            .find(|tool| Some(**tool) == name)
                            .map_or(Action::ToolNotFound, |tool| Action::Tool(tool))
                    }
                    _ => Action::MethodNotFound,
                };
                (action, body)
            }
        }
    };

    let id = body.get("id").cloned().unwrap_or(Value::Null);
    Ok(match action {
        Action::Ok => head(StatusCode::OK),
        Action::Initialized => head(StatusCode::ACCEPTED),
        Action::ParseError => render_error(StatusCode::BAD_REQUEST, -32_700, "Parse error", None),
        Action::Initialize => render_result(
            &id,
            &json!({
                "protocolVersion": "2025-11-25",
                "serverInfo": {
                    "name": "DocuSeal",
                    "version": crate::settings::version(&state).unwrap_or_default(),
                },
                "capabilities": { "tools": { "listChanged": false } },
            }),
        ),
        Action::Ping => render_result(&id, &json!({})),
        Action::ToolsList => render_result(&id, &json!({ "tools": tools() })),
        Action::MethodNotFound => render_error(
            StatusCode::OK,
            -32_601,
            &format!(
                "Method not found: {}",
                ruby_to_s(body.get("method").unwrap_or(&Value::Null))
            ),
            Some(&id),
        ),
        Action::ToolNotFound => render_error(
            StatusCode::OK,
            -32_602,
            &format!(
                "Unknown tool: {}",
                ruby_to_s(tool_name(&body)?.unwrap_or(&Value::Null))
            ),
            Some(&id),
        ),
        Action::Tool(name) => {
            let arguments = match arguments(&body)? {
                Ok(arguments) => arguments,
                Err(response) => return Ok(response),
            };
            let result = match name {
                "search_templates" => search_templates(&state, &auth, &arguments).await?,
                "load_template" => load_template(&state, &auth, &arguments).await?,
                "create_template" => create_template(&state, &auth, &arguments).await?,
                "send_documents" => send_documents(&state, &auth, &arguments).await?,
                _ => search_documents(&state, &auth, &arguments).await?,
            };
            match result {
                ToolResult::Data(data) => render_result(
                    &id,
                    &json!({ "content": [{ "type": "text", "text": generate(&data, true) }] }),
                ),
                ToolResult::Error(message) => render_result(
                    &id,
                    &json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
                ),
                ToolResult::Response(response) => response,
            }
        }
    })
}

/// `body.dig('params', 'name')`: `dig` raises `TypeError` on anything but a hash or nil.
fn tool_name(body: &Map<String, Value>) -> Result<Option<&Value>, AppError> {
    match body.get("params") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(params)) => Ok(params.get("name")),
        Some(_) => Err(AppError::Internal(anyhow::anyhow!(
            "TypeError: params does not have #dig method"
        ))),
    }
}

/// `mcp_params`: `mcp_body.dig('params', 'arguments') || {}`.
fn arguments(body: &Map<String, Value>) -> Result<Result<Map<String, Value>, Response>, AppError> {
    let value = body
        .get("params")
        .and_then(|p| p.get("arguments"))
        .cloned()
        .unwrap_or(Value::Null);
    match value {
        Value::Null | Value::Bool(false) => Ok(Ok(Map::new())),
        Value::Object(map) => Ok(Ok(map)),
        // `String#[]` and `#fetch` on a string: substrings, then `NoMethodError`.
        Value::String(_) => Ok(Err(api::unprocessable(
            "MCP tool arguments that are not an object are not supported yet",
        ))),
        _ => Err(AppError::Internal(anyhow::anyhow!(
            "NoMethodError: undefined method '[]' for the tool arguments"
        ))),
    }
}

fn render_result(id: &Value, result: &Value) -> Response {
    render_json(
        StatusCode::OK,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn render_error(status: StatusCode, code: i64, message: &str, id: Option<&Value>) -> Response {
    render_json(
        status,
        &json!({
            "jsonrpc": "2.0",
            "id": id.cloned().unwrap_or(Value::Null),
            "error": { "code": code, "message": message },
        }),
    )
}

enum ToolResult {
    /// `render_tool_result(data)`.
    Data(Value),
    /// `render_tool_error(message)`.
    Error(String),
    /// Any other response (a 422 for unported branches).
    Response(Response),
}

const NOT_FOUND: &str = "Not found";

// -- arguments as Ruby reads them -------------------------------------------------------

/// `mcp_params.fetch('limit', 10).to_i`, then at least 1 (10 otherwise) and at most 100.
fn limit(arguments: &Map<String, Value>) -> Result<i64, AppError> {
    let value = match arguments.get("limit") {
        None => 10,
        Some(Value::Null) => 0,
        // `Float#to_i` (saturating: beyond 64 bits it is still more than 100).
        #[allow(clippy::cast_possible_truncation, reason = "Float#to_i truncates")]
        Some(Value::Number(n)) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().map_or(0, |f| f.trunc() as i64)),
        Some(Value::String(s)) => string_to_i(s),
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "NoMethodError: undefined method 'to_i' for the limit"
            )));
        }
    };
    Ok(if value <= 0 { 10 } else { value.min(100) })
}

/// `String#to_i`, saturating where Ruby would make a `Bignum`.
fn string_to_i(s: &str) -> i64 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut value: i64 = 0;
    let mut previous_digit = false;
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(d) = c.to_digit(10) {
            value = value.saturating_mul(10).saturating_add(i64::from(d));
            previous_digit = true;
        } else if c == '_' && previous_digit && chars.peek().is_some_and(char::is_ascii_digit) {
            previous_digit = false;
        } else {
            break;
        }
    }
    if negative { -value } else { value }
}

/// `Template.accessible_by(current_ability).find(id)`: the id as Active Record's integer
/// type casts it (`"12abc"` is 12, `"abc"` is nil, `true` is 1), `None` when nothing can
/// match.
fn record_id(value: Option<&Value>) -> Result<Option<i64>, &'static str> {
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(id) => Some(id),
            // `Float#to_i`; out of the bigint range is `RecordNotFound`.
            None => n.as_f64().filter(|f| f.abs() < 9.2e18).map(|f| {
                #[allow(clippy::cast_possible_truncation, reason = "Float#to_i truncates")]
                let id = f.trunc() as i64;
                id
            }),
        },
        Some(Value::String(s)) => {
            let numeric = {
                let t = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
                let t = t.strip_prefix(['+', '-']).unwrap_or(t);
                t.starts_with(|c: char| c.is_ascii_digit())
            };
            if numeric {
                let id = string_to_i(s);
                (id != i64::MAX && id != -i64::MAX).then_some(id)
            } else {
                None
            }
        }
        // `find({})` finds nothing.
        Some(Value::Object(map)) if map.is_empty() => None,
        Some(Value::Array(_) | Value::Object(_)) => {
            return Err("MCP template ids that are not a number or a string are not supported yet");
        }
    })
}

/// The search keyword: blank values search nothing; anything but a string fails in
/// `downcase` or `build_tsquery`.
fn keyword(arguments: &Map<String, Value>) -> Result<Option<String>, AppError> {
    let value = arguments.get("q").unwrap_or(&Value::Null);
    if blank(value) {
        return Ok(None);
    }
    match value {
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(AppError::Internal(anyhow::anyhow!(
            "the search keyword cannot be searched"
        ))),
    }
}

/// `Template.accessible_by(current_ability).find(...)`, as a tool result for the misses.
async fn find_template(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<Result<Template, ToolResult>, AppError> {
    let id = match record_id(arguments.get("template_id")) {
        Ok(id) => id,
        Err(message) => return Ok(Err(ToolResult::Response(api::unprocessable(message)))),
    };
    let Some(id) = id else {
        return Ok(Err(ToolResult::Error(NOT_FOUND.into())));
    };
    match templates::find(&state.db, id).await? {
        // `Abilities::TemplateConditions.collection`: the account's templates.
        Some(template) if template.account_id == auth.account.id => Ok(Ok(template)),
        _ => Ok(Err(ToolResult::Error(NOT_FOUND.into()))),
    }
}

// -- tools ------------------------------------------------------------------------------

/// `Mcp::SearchTemplatesController#call`.
async fn search_templates(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<ToolResult, AppError> {
    let keyword = keyword(arguments)?;
    let limit = limit(arguments)?;
    let (name_like, ids) = match &keyword {
        None => (None, None),
        Some(q) if db_search::enabled(&state.db).await? => (
            None,
            Some(
                db_search::matching_ids(&state.db, "Template", &[auth.account.id], q, false)
                    .await?,
            ),
        ),
        Some(q) => (Some(like_pattern(q)), None),
    };
    let filter = TemplateFilter {
        account_id: Some(auth.account.id),
        name_like: name_like.as_deref(),
        ids: ids.as_deref(),
        archived: false,
        ..TemplateFilter::default()
    };
    let list = templates::list(
        &state.db,
        &filter,
        Page {
            limit,
            after: None,
            before: None,
        },
    )
    .await?;
    Ok(ToolResult::Data(Value::Array(
        list.iter()
            .map(|t| json!({ "id": t.id, "name": t.name }))
            .collect(),
    )))
}

/// `Mcp::LoadTemplateController#call`.
async fn load_template(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<ToolResult, AppError> {
    let template = match find_template(state, auth, arguments).await? {
        Ok(template) => template,
        Err(result) => return Ok(result),
    };
    let submitters = template.submitters.as_array().cloned().unwrap_or_default();
    let name_of = |uuid: &Value| {
        // `index_by { |s| s['uuid'] }`: the last one with the uuid.
        submitters
            .iter()
            .rev()
            .find(|s| s.get("uuid").unwrap_or(&Value::Null) == uuid)
            .map_or(Value::Null, |s| {
                s.get("name").cloned().unwrap_or(Value::Null)
            })
    };
    let roles: Vec<Value> = submitters
        .iter()
        .map(|s| s.get("name").cloned().unwrap_or(Value::Null))
        .collect();
    let fields: Vec<Value> = template
        .fields
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|f| !blank(f.get("name").unwrap_or(&Value::Null)))
        .map(|f| {
            json!({
                "name": f.get("name"),
                "type": f.get("type"),
                "role": name_of(f.get("submitter_uuid").unwrap_or(&Value::Null)),
            })
        })
        .collect();
    Ok(ToolResult::Data(json!({
        "id": template.id,
        "name": template.name,
        "roles": roles,
        "fields": fields,
    })))
}

/// `Mcp::CreateTemplateController#call`. Uploading a file from `url` is not ported.
async fn create_template(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<ToolResult, AppError> {
    let name = ruby_to_s(arguments.get("name").unwrap_or(&Value::Null));
    let name = if blank(&Value::String(name.clone())) {
        "New Template".to_owned()
    } else {
        name
    };
    // `strip_attributes`; only zero-width characters leave `nil`.
    let Some(name) = crate::settings::users::strip_attribute(Some(&name)) else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PG::NotNullViolation: null value in column \"name\" of relation \"templates\""
        )));
    };
    if !blank(arguments.get("url").unwrap_or(&Value::Null)) {
        return Ok(ToolResult::Response(api::unprocessable(
            "Creating a template from a URL over MCP is not supported yet",
        )));
    }
    let folder_id = templates::default_folder(&state.db, auth.account.id).await?;
    // The API controller runs in the default locale.
    let first_party = state
        .views
        .t(crate::locale::DEFAULT_LOCALE, "first_party", &[]);
    let template = templates::insert(
        &state.db,
        &templates::NewTemplate {
            name,
            slug: loco_rails_compat::base58(14),
            schema: JsonText(json!([])),
            fields: JsonText(json!([])),
            submitters: JsonText(json!([{
                "name": first_party,
                "uuid": uuid::Uuid::new_v4().to_string(),
            }])),
            author_id: auth.user.id,
            account_id: auth.account.id,
            source: "mcp".into(),
            folder_id,
            external_id: None,
            preferences: JsonText(json!({})),
            shared_link: false,
            variables_schema: None,
        },
    )
    .await?;
    webhooks::enqueue(
        state,
        "template.created",
        &[EventRecord {
            id: template.id,
            account_id: template.account_id,
        }],
    )
    .await;
    crate::search::reindex_later(state, "Template", &[template.id]).await;
    Ok(ToolResult::Data(json!({
        "id": template.id,
        "name": template.name,
        "edit_url": format!("{}/templates/{}/edit", state.default_url(), template.id),
    })))
}

/// The submitters `Mcp::SendDocumentsController` passes on: email, name, role and phone
/// (`compact_blank`), and the named fields as read-only default values.
fn send_submitters(
    arguments: &Map<String, Value>,
) -> Result<Result<Vec<Value>, &'static str>, AppError> {
    let list = match arguments.get("submitters") {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(Ok(Vec::new())),
        Some(Value::Object(map)) if map.is_empty() => return Ok(Ok(Vec::new())),
        Some(Value::Array(items)) => items,
        Some(_) => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "NoMethodError: undefined method 'map' for the submitters"
            )));
        }
    };
    let mut submitters = Vec::new();
    for item in list {
        let Some(s) = item.as_object() else {
            return Err(AppError::Internal(anyhow::anyhow!(
                "TypeError: a submitter that is not a hash"
            )));
        };
        let mut attrs = Map::new();
        for key in ["email", "name", "role", "phone"] {
            if let Some(value) = s.get(key).filter(|v| !blank(v)) {
                attrs.insert(key.into(), value.clone());
            }
        }
        // `Array.wrap(s['fields'])`.
        let wrapped = match s.get("fields") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
        };
        let mut fields = Vec::new();
        for f in wrapped {
            let Some(f) = f.as_object() else {
                return Ok(Err(
                    "MCP submitter fields that are not objects are not supported yet",
                ));
            };
            let name = f.get("name").cloned().unwrap_or(Value::Null);
            if blank(&name) {
                continue;
            }
            fields.push(json!({
                "name": name,
                "default_value": f.get("value").cloned().unwrap_or(Value::Null),
                "readonly": true,
            }));
        }
        if !fields.is_empty() {
            attrs.insert("fields".into(), Value::Array(fields));
        }
        submitters.push(Value::Object(attrs));
    }
    Ok(Ok(submitters))
}

/// `Mcp::SendDocumentsController#call`.
async fn send_documents(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<ToolResult, AppError> {
    let template = match find_template(state, auth, arguments).await? {
        Ok(template) => template,
        Err(result) => return Ok(result),
    };
    if template.archived_at.is_some() {
        return Ok(ToolResult::Error("Template has been archived".into()));
    }
    if blank(&template.fields) {
        return Ok(ToolResult::Error("Template has no fields".into()));
    }
    let submitters = match send_submitters(arguments)? {
        Ok(submitters) => submitters,
        Err(message) => return Ok(ToolResult::Response(api::unprocessable(message))),
    };
    let order = match template.preferences.get("submitters_order") {
        Some(Value::String(order)) if !order.trim().is_empty() => order.clone(),
        Some(value) if !blank(value) => {
            return Ok(ToolResult::Response(api::unprocessable(
                "A submitters order that is not a string is not supported yet",
            )));
        }
        _ => "random".to_owned(),
    };
    match api::create::create_for_mcp(state, auth, &template, submitters, &order).await? {
        Ok(ids) => match ids.first() {
            Some(id) => Ok(ToolResult::Data(json!({ "id": id, "status": "pending" }))),
            None => Ok(ToolResult::Error("No valid submitters provided".into())),
        },
        Err(message) if message.ends_with("not supported yet") => {
            Ok(ToolResult::Response(api::unprocessable(message)))
        }
        Err(message) => Ok(ToolResult::Error(message)),
    }
}

/// `Submissions::SerializeForApi.build_status`, which has no `completed`.
fn build_status(
    submission: &submissions::Submission,
    submitters: &[submissions::Submitter],
) -> &'static str {
    if submitters.iter().any(|s| s.declined_at.is_some()) {
        "declined"
    } else if submission.expired(chrono::Utc::now().naive_utc()) {
        "expired"
    } else {
        "pending"
    }
}

/// `Submissions.search(current_user, submissions, q, search_template: true)`: the ids that
/// match, or `None` for a blank keyword.
async fn matching_submissions(
    state: &AppState,
    auth: &Auth,
    keyword: Option<&str>,
) -> Result<Option<Vec<i64>>, AppError> {
    let Some(q) = keyword else {
        return Ok(None);
    };
    if !db_search::enabled(&state.db).await? {
        return Ok(Some(
            loco_db::mcp::plain_search_submission_ids(&state.db, auth.account.id, &like_pattern(q))
                .await?,
        ));
    }
    let mut ids = db_search::matching_submission_ids(&state.db, auth.account.id, q).await?;
    // The templates of the account and of its linked parent account.
    let mut accounts = vec![auth.account.id];
    accounts.extend(users::linked_parent_account_id(&state.db, auth.account.id).await?);
    let template_ids = db_search::matching_ids(&state.db, "Template", &accounts, q, false).await?;
    if !template_ids.is_empty() {
        ids.extend(loco_db::mcp::submission_ids_of_templates(&state.db, &template_ids).await?);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(Some(ids))
}

/// `Mcp::SearchDocumentsController#call`.
async fn search_documents(
    state: &AppState,
    auth: &Auth,
    arguments: &Map<String, Value>,
) -> Result<ToolResult, AppError> {
    let keyword = keyword(arguments)?;
    let ids = matching_submissions(state, auth, keyword.as_deref()).await?;
    let limit = limit(arguments)?;
    let filter = SubmissionFilter {
        account_id: auth.account.id,
        ids: ids.as_deref(),
        archived: Some(false),
        ..SubmissionFilter::default()
    };
    let list = submissions::list(
        &state.db,
        &filter,
        Page {
            limit,
            after: None,
            before: None,
        },
    )
    .await?;
    let submission_ids: Vec<i64> = list.iter().map(|s| s.id).collect();
    let all_submitters = loco_db::mcp::submitters_in_row_order(&state.db, &submission_ids).await?;
    let template_ids: Vec<i64> = list.iter().filter_map(|s| s.template_id).collect();
    let templates = templates::find_many(&state.db, &template_ids).await?;
    let origin = state.default_url();
    let data: Vec<Value> = list
        .iter()
        .map(|submission| {
            let submitters: Vec<submissions::Submitter> = all_submitters
                .iter()
                .filter(|s| s.submission_id == submission.id)
                .cloned()
                .collect();
            let template_name = submission
                .template_id
                .and_then(|id| templates.iter().find(|t| t.id == id))
                .map(|t| t.name.clone());
            json!({
                "id": submission.id,
                "template_name": template_name,
                "status": build_status(submission, &submitters),
                "submitters": submitters.iter().map(|s| json!({
                    "email": s.email,
                    "name": s.name,
                    "phone": s.phone,
                    "status": s.status(),
                })).collect::<Vec<_>>(),
                "documents_url": format!("{origin}/submissions/{}", submission.id),
            })
        })
        .collect();
    Ok(ToolResult::Data(Value::Array(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_json_as_rails_renders_it() {
        let value = json!({ "a": "<b>&\u{2028}/\u{1}", "f": 1500.0, "g": 1e20, "i": -3 });
        assert_eq!(
            generate(&value, false),
            "{\"a\":\"<b>&\u{2028}/\\u0001\",\"f\":1500.0,\"g\":1e+20,\"i\":-3}"
        );
        assert_eq!(
            generate(&value, true),
            "{\"a\":\"\\u003cb\\u003e\\u0026\u{2028}/\\u0001\",\"f\":1500.0,\"g\":1e+20,\"i\":-3}"
        );
    }

    #[test]
    fn parses_bodies_as_the_json_gem_does() {
        assert!(matches!(
            parse_body(b"/* c */ {\"id\":1} // x"),
            ParsedBody::Parsed(v) if v == json!({ "id": 1 })
        ));
        assert!(matches!(
            parse_body(b"{\"a\":\"/* not a comment */\"}"),
            ParsedBody::Parsed(v) if v == json!({ "a": "/* not a comment */" })
        ));
        assert!(matches!(parse_body(b"/* open {}"), ParsedBody::ParseError));
        assert!(matches!(parse_body(b"{\"id\":1,}"), ParsedBody::ParseError));
        assert!(matches!(
            parse_body(b"{\"id\":12345678901234567890}"),
            ParsedBody::Parsed(_)
        ));
        assert!(matches!(
            parse_body(b"{\"id\":123456789012345678901}"),
            ParsedBody::Unsupported(_)
        ));
        assert!(matches!(
            parse_body(b"{\"id\":1.5e300}"),
            ParsedBody::Parsed(_)
        ));
    }

    #[test]
    fn casts_ids_and_limits_as_ruby() {
        assert_eq!(record_id(Some(&json!("58abc"))), Ok(Some(58)));
        assert_eq!(record_id(Some(&json!(" 58"))), Ok(Some(58)));
        assert_eq!(record_id(Some(&json!("5_8"))), Ok(Some(58)));
        assert_eq!(record_id(Some(&json!(58.9))), Ok(Some(58)));
        assert_eq!(record_id(Some(&json!(true))), Ok(Some(1)));
        assert_eq!(record_id(Some(&json!("abc"))), Ok(None));
        assert_eq!(record_id(Some(&json!("0x3a"))), Ok(Some(0)));
        assert_eq!(record_id(Some(&json!(""))), Ok(None));
        assert!(record_id(Some(&json!([58]))).is_err());

        let args = |v: Value| {
            json!({ "limit": v })
                .as_object()
                .cloned()
                .unwrap_or_default()
        };
        assert_eq!(limit(&Map::new()).ok(), Some(10));
        assert_eq!(limit(&args(json!("1_0"))).ok(), Some(10));
        assert_eq!(limit(&args(json!("3"))).ok(), Some(3));
        assert_eq!(limit(&args(json!(Value::Null))).ok(), Some(10));
        assert_eq!(limit(&args(json!(-5))).ok(), Some(10));
        assert_eq!(limit(&args(json!(1e30))).ok(), Some(100));
        assert_eq!(limit(&args(json!("999999999999999999999"))).ok(), Some(100));
        assert_eq!(limit(&args(json!(2.9))).ok(), Some(2));
        assert!(limit(&args(json!(false))).is_err());
    }
}
