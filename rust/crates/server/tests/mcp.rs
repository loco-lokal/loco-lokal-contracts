//! The MCP server at `/mcp` (`McpController`). `scripts/parity/mcp.py` compares it with
//! Rails; these tests cover the flow without the reference app.

use std::path::PathBuf;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use loco_server::{AppState, config::Config, router};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;

const TOKEN: &str = "TestMcpToken1234567890abcdefghijkmnopqrstuv";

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

/// An account with a user and an MCP token; MCP is enabled when `enabled`.
async fn seed(db: &PgPool, enabled: bool) -> (i64, i64) {
    let account_id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts (name, locale, timezone, uuid, created_at, updated_at)
         VALUES ('Loco', 'en-US', 'UTC', gen_random_uuid()::text, now(), now()) RETURNING id",
    )
    .fetch_one(db)
    .await
    .unwrap();
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (account_id, first_name, last_name, email, role, encrypted_password,
                            uuid, created_at, updated_at)
         VALUES ($1, 'Ana', 'Dev', 'ana@example.com', 'admin', 'x', gen_random_uuid()::text,
                 now(), now())
         RETURNING id",
    )
    .bind(account_id)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_tokens (user_id, name, sha256, token_prefix, created_at, updated_at)
         VALUES ($1, 'Test', $2, $3, now(), now())",
    )
    .bind(user_id)
    .bind(hex::encode(Sha256::digest(TOKEN.as_bytes())))
    .bind(&TOKEN[..5])
    .execute(db)
    .await
    .unwrap();
    if enabled {
        sqlx::query(
            "INSERT INTO account_configs (account_id, key, value, created_at, updated_at)
             VALUES ($1, 'enable_mcp', 'true', now(), now())",
        )
        .bind(account_id)
        .execute(db)
        .await
        .unwrap();
    }
    (account_id, user_id)
}

async fn post(app: &axum::Router, token: Option<&str>, body: &str) -> (StatusCode, String, String) {
    let mut request = Request::post("/mcp").header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        String::from_utf8_lossy(&body).into_owned(),
    )
}

fn call(name: &str, arguments: &Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
    .to_string()
}

/// The JSON a tool returned as its text content.
fn tool_text(body: &str) -> Value {
    let value: Value = serde_json::from_str(body).unwrap();
    let text = value["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

#[sqlx::test(
    migrations = false,
    fixtures(path = "../../../schema", scripts("baseline"))
)]
async fn authenticates_with_an_mcp_token_of_an_enabled_account(db: PgPool) {
    seed(&db, false).await;
    let app = router(AppState::build(test_config(), db.clone()).await.unwrap());
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

    let (status, _, body) = post(&app, None, ping).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, r#"{"error":"Not authenticated"}"#);

    let (status, _, body) = post(&app, Some("unknown"), ping).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, r#"{"error":"Not authenticated"}"#);

    let (status, _, body) = post(&app, Some(TOKEN), ping).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, r#"{"error":"MCP is disabled"}"#);

    sqlx::query(
        "INSERT INTO account_configs (account_id, key, value, created_at, updated_at)
         SELECT id, 'enable_mcp', 'true', now(), now() FROM accounts",
    )
    .execute(&db)
    .await
    .unwrap();
    // No CSRF token: `McpController` is not protected.
    let (status, content_type, body) = post(&app, Some(TOKEN), ping).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "application/json; charset=utf-8");
    assert_eq!(body, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);

    sqlx::query("UPDATE mcp_tokens SET archived_at = now()")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        post(&app, Some(TOKEN), ping).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(
    migrations = false,
    fixtures(path = "../../../schema", scripts("baseline"))
)]
async fn answers_the_protocol_methods(db: PgPool) {
    seed(&db, true).await;
    let app = router(AppState::build(test_config(), db).await.unwrap());

    let (status, content_type, body) = post(&app, Some(TOKEN), " \n").await;
    assert_eq!(
        (status, content_type.as_str(), body.as_str()),
        (StatusCode::OK, "text/html", "")
    );

    let (status, _, body) = post(&app, Some(TOKEN), "{bad").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#
    );

    let (status, _, body) = post(
        &app,
        Some(TOKEN),
        r#"/* comment */ {"jsonrpc":"2.0","id":"<a>","method":"initialize"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["id"], "<a>");
    assert!(
        body.contains(r#""id":"<a>""#),
        "the id is not escaped: {body}"
    );
    assert_eq!(value["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(value["result"]["serverInfo"]["name"], "DocuSeal");

    let (status, _, body) = post(
        &app,
        Some(TOKEN),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    assert_eq!((status, body.as_str()), (StatusCode::ACCEPTED, ""));

    let (_, _, body) = post(&app, Some(TOKEN), r#"{"id":3,"method":"tools/list"}"#).await;
    let value: Value = serde_json::from_str(&body).unwrap();
    let names: Vec<&str> = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "search_templates",
            "load_template",
            "create_template",
            "send_documents",
            "search_documents"
        ]
    );

    let (_, _, body) = post(&app, Some(TOKEN), r#"{"id":4,"method":"resources/list"}"#).await;
    assert_eq!(
        body,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found: resources/list"}}"#
    );
    let (_, _, body) = post(&app, Some(TOKEN), &call("nope", &json!({}))).await;
    assert_eq!(
        body,
        r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"Unknown tool: nope"}}"#
    );
}

#[sqlx::test(
    migrations = false,
    fixtures(path = "../../../schema", scripts("baseline"))
)]
async fn creates_loads_and_searches_templates(db: PgPool) {
    let (account_id, user_id) = seed(&db, true).await;
    let app = router(AppState::build(test_config(), db.clone()).await.unwrap());

    let (status, _, body) = post(
        &app,
        Some(TOKEN),
        &call("create_template", &json!({ "name": " Lease <A> " })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let created = tool_text(&body);
    let id = created["id"].as_i64().unwrap();
    assert_eq!(created["name"], "Lease <A>");
    assert_eq!(
        created["edit_url"],
        format!("http://localhost:3000/templates/{id}/edit")
    );
    // The tool's text is escaped as `to_json` does.
    assert!(body.contains(r"Lease \\u003cA\\u003e"), "{body}");
    let (source, author, account, submitters): (String, i64, i64, String) = sqlx::query_as(
        "SELECT source, author_id, account_id, submitters FROM templates WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        (source.as_str(), author, account),
        ("mcp", user_id, account_id)
    );
    assert!(submitters.contains(r#""name":"First Party""#));

    let (_, _, body) = post(
        &app,
        Some(TOKEN),
        &call(
            "load_template",
            &json!({ "template_id": format!("{id}abc") }),
        ),
    )
    .await;
    assert_eq!(
        tool_text(&body),
        json!({ "id": id, "name": "Lease <A>", "roles": ["First Party"], "fields": [] })
    );

    let (_, _, body) = post(
        &app,
        Some(TOKEN),
        &call("load_template", &json!({ "template_id": 999_999 })),
    )
    .await;
    assert_eq!(
        body,
        r#"{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"Not found"}],"isError":true}}"#
    );

    let (_, _, body) = post(
        &app,
        Some(TOKEN),
        &call("search_templates", &json!({ "q": "lease", "limit": "5" })),
    )
    .await;
    assert_eq!(tool_text(&body), json!([{ "id": id, "name": "Lease <A>" }]));

    let (_, _, body) = post(
        &app,
        Some(TOKEN),
        &call(
            "send_documents",
            &json!({ "template_id": id, "submitters": [] }),
        ),
    )
    .await;
    assert_eq!(tool_text(&body), "Template has no fields");

    let (status, _, body) = post(
        &app,
        Some(TOKEN),
        &call(
            "create_template",
            &json!({ "name": "x", "url": "https://example.com/a.pdf" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.contains("not supported yet"), "{body}");
}
