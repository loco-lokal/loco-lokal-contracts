//! `McpSettingsController` (`/settings/mcp`): the user's MCP tokens, creating and removing
//! them, and the account's `enable_mcp` toggle.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use loco_db::{mcp, settings as db};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    configs::{ACCESS_DENIED, require_hash, stored},
    native_unsupported, render,
    users::strip_attribute,
};
use crate::{
    api::{self, Params, templates::cast_string},
    auth::{Auth, RequireAuth},
    errors::AppError,
    l10n,
    session::Session,
    signing::actions::redirect_to,
    state::AppState,
    templates::{builder::redirect_back, folders::render_modal},
};

/// `McpToken::TOKEN_LENGTH`.
const TOKEN_LENGTH: usize = 43;

/// The token shown once after it is created.
struct NewToken {
    id: i64,
    token: String,
}

/// `HighlightCode.call(text, 'JSON', theme: 'base16.dark')`: Rouge's JSON lexer and
/// inline HTML formatter, with the theme's background removed. Keys and whitespace keep
/// the `;` left behind by that removal.
fn highlight_json(text: &str) -> String {
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    const PUNCTUATION: &str = "<span style=\"color: #d8d8d8\">";
    const TEXT: &str = "<span style=\"color: #d8d8d8;\">";
    const STRING: &str = "<span style=\"color: #a1b56c\">";
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            let start = i;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let ws: String = chars[start..i].iter().collect();
            out.push_str(TEXT);
            out.push_str(&ws);
            out.push_str("</span>");
        } else if c == '"' {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            let string: String = chars[start..i].iter().collect();
            // A key (`Name::Tag`) when a colon follows.
            let key = chars[i..]
                .iter()
                .find(|c| !c.is_whitespace())
                .is_some_and(|c| *c == ':');
            out.push_str(if key { TEXT } else { STRING });
            out.push_str(&escape(&string));
            out.push_str("</span>");
        } else {
            out.push_str(PUNCTUATION);
            out.push_str(&escape(&c.to_string()));
            out.push_str("</span>");
            i += 1;
        }
    }
    out
}

/// `GET /settings/mcp`.
pub async fn index(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The MCP settings page") {
        return Ok(response);
    }
    let tokens = mcp::active_tokens(&state.db, auth.user.id).await?;
    render_index(&state, &session, &auth, StatusCode::OK, &tokens, None).await
}

async fn render_index(
    state: &AppState,
    session: &Session,
    auth: &Auth,
    status: StatusCode,
    tokens: &[mcp::McpToken],
    new_token: Option<&NewToken>,
) -> Result<Response, AppError> {
    let tokens: Vec<Value> = tokens
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "token_prefix": t.token_prefix,
                "created_at": l10n::time(
                    state,
                    &auth.account.locale,
                    t.created_at,
                    &auth.account.timezone,
                    "short",
                ),
            })
        })
        .collect();
    let new_token = new_token.map(|t| {
        // `JSON.pretty_generate` of the client configuration.
        let config = serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "docuseal": {
                    "type": "http",
                    "url": format!("{}/mcp", state.default_url()),
                    "headers": { "Authorization": format!("Bearer {}", t.token) },
                },
            },
        }))
        .unwrap_or_default();
        json!({
            "id": t.id,
            "token": t.token,
            "config_html": highlight_json(&config),
            "config": config,
        })
    });
    let config = db::find_account_config(&state.db, auth.account.id, "enable_mcp").await?;
    render(
        state,
        session,
        auth,
        status,
        "mcp_settings/index.html",
        json!({
            "tokens": tokens,
            "new_token": new_token,
            "enable_mcp": {
                "id": config.as_ref().map(|r| r.id),
                "checked": config.as_ref().map(stored) == Some(Value::Bool(true)),
            },
        }),
    )
}

/// `GET /settings/mcp/new`: the new token modal.
pub async fn new(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The new MCP token modal") {
        return Ok(response);
    }
    render_modal(
        &state,
        &session,
        &auth,
        &headers,
        "mcp_settings/new.html",
        json!({}),
    )
}

/// `POST /settings/mcp`: creates a token and shows it once (201). `McpToken` has no
/// validations, so the form is never rendered again with errors; a blank name fails
/// the `NOT NULL` constraint.
pub async fn create(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    params: Params,
) -> Result<Response, AppError> {
    if let Some(response) = native_unsupported(&headers, "The MCP settings page") {
        return Ok(response);
    }
    let attrs = require_hash(&params, "mcp_token")?;
    // `permit(:name)` keeps scalars only.
    // `strip_attributes`: a blank name is `nil`.
    let name = match attrs.get("name") {
        Some(Value::Array(_) | Value::Object(_)) | None => None,
        Some(value) => strip_attribute(cast_string(value).as_deref()),
    };
    let Some(name) = name else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "PG::NotNullViolation: null value in column \"name\" of relation \"mcp_tokens\""
        )));
    };
    let token = loco_rails_compat::base58(TOKEN_LENGTH);
    let sha256 = hex::encode(Sha256::digest(token.as_bytes()));
    let prefix: String = token.chars().take(5).collect();
    let row = mcp::insert_token(&state.db, auth.user.id, &name, &sha256, &prefix).await?;
    let new_token = NewToken { id: row.id, token };
    render_index(
        &state,
        &session,
        &auth,
        StatusCode::CREATED,
        std::slice::from_ref(&row),
        Some(&new_token),
    )
    .await
}

/// `DELETE /settings/mcp/:id`: archives the token, then back.
pub async fn destroy(
    State(state): State<AppState>,
    RequireAuth(auth): RequireAuth,
    session: Session,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let Some(token) = mcp::find_token(&state.db, api::params::to_i(&id)).await? else {
        return Err(AppError::Status(StatusCode::NOT_FOUND));
    };
    if !auth.ability().can_user_record(token.user_id) {
        session.flash_alert(ACCESS_DENIED);
        return Ok(redirect_to(&state, &headers, "/").into_response());
    }
    mcp::archive_token(&state.db, token.id).await?;
    let locale = crate::locale::app_locale(&state, Some(&auth), None);
    session.flash_notice(state.views.t(&locale, "mcp_token_has_been_removed", &[]));
    Ok(redirect_back(&state, &headers, "/settings/mcp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_json_as_rouge_does() {
        let html = highlight_json("{\n  \"a\": \"b<\"\n}");
        assert_eq!(
            html,
            "<span style=\"color: #d8d8d8\">{</span><span style=\"color: #d8d8d8;\">\n  </span>\
             <span style=\"color: #d8d8d8;\">\"a\"</span><span style=\"color: #d8d8d8\">:</span>\
             <span style=\"color: #d8d8d8;\"> </span><span style=\"color: #a1b56c\">\"b&lt;\"</span>\
             <span style=\"color: #d8d8d8;\">\n</span><span style=\"color: #d8d8d8\">}</span>"
        );
    }
}
