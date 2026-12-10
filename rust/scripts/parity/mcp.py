#!/usr/bin/env python3
"""Compares the MCP server (`/mcp`) and the MCP settings (`/settings/mcp`) of the Rails
reference app and the Rust server.

    rust/scripts/parity/mcp.py

Seeds over SQL: an account of its own with MCP enabled, whose admin has a known password,
another user and an archived user, MCP tokens (active, archived, of the archived user),
templates (two parties with fields, archived, without fields, a preserved order, unique
recipients), submissions in every state, and another account without MCP. One `rails
runner` indexes the seeded records for the full-text search and adds a webhook URL for
`template.created` and `submission.created`. The script compares:

1. the protocol, request by request (exact status, content type and body): the bearer
   token cases (missing, unknown, archived, of an archived user, MCP disabled), blank and
   invalid bodies, comments, the echoed ids, `initialize`, `ping`, `tools/list`,
   unknown methods and tools, and malformed params;
2. the read tools: `search_templates` and `search_documents` (keywords, limits,
   non-string arguments) and `load_template` (id casts, other accounts, missing);
3. the write tools, each run on Rails, then the created rows are removed and the same
   request runs on the Rust server: `create_template` and `send_documents` (prefilled
   fields, roles, phones, the submitters order, the template errors). The responses (new
   ids normalized), the stored rows, the search entries, the webhooks and the Mailpit
   messages are compared;
4. the settings: `/settings/mcp` (with and without tokens and the toggle), the new token
   modal as a page and in a Turbo frame, `POST /settings/mcp` (the page that shows the
   token once and the stored row), its error cases, and `DELETE /settings/mcp/:id`
   (own, another user's, missing) with the flash;
5. the branches the Rust server answers with 422.

The rows the script creates are removed at the end.
"""

import hashlib
import json
import os
import re
import shutil
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import HTTPServer

if "HOOK_HOST" not in os.environ and not shutil.which("ipconfig"):
    os.environ["HOOK_HOST"] = "127.0.0.1"

import builder  # noqa: E402
from builder import RAILS, RUST, Session, psql, psql_json, quote, rails_runner, report, same  # noqa: E402
import webhooks  # noqa: E402

DOMAIN = "parity-mcp.example.com"
OTHER_DOMAIN = "parity-mcp-other.example.com"
ADMIN = f"admin@{DOMAIN}"
PASSWORD = "parity-settings-password"
# Devise's bcrypt of PASSWORD (cost 10, `$2a$`), so the seed needs no Ruby.
PASSWORD_HASH = "$2a$10$v7HdqV1eJDpvKA28Y1x9WOLuDd0njsNnPXxo9crVeL3Lj8I39ZooS"
MAILPIT = os.environ.get("MAILPIT_URL", "http://127.0.0.1:8025")
TIME = "2025-01-02 03:04:05"
# Base58, 43 characters, as `SecureRandom.base58(McpToken::TOKEN_LENGTH)`.
TOKENS = {
    "admin": "ParityMcpAdminToken" + "x" * 24,
    "member": "ParityMcpMemberToken" + "x" * 23,
    "archived": "ParityMcpArchivedToken" + "x" * 21,
    "archived_user": "ParityMcpArchivedUser" + "x" * 22,
    "disabled": "ParityMcpDisabledToken" + "x" * 21,
}
TOKEN_RE = re.compile(r"\b[1-9A-HJ-NP-Za-km-z]{43}\b")
NATIVE = {"User-Agent": "Hotwire Native iOS"}


def sha256(text):
    return hashlib.sha256(text.encode()).hexdigest()


# -- seed -----------------------------------------------------------------------------------

def insert(sql):
    return int(psql(sql + " RETURNING id").splitlines()[0])


def insert_account(name):
    return insert("INSERT INTO accounts (name, timezone, locale, created_at, updated_at, uuid) VALUES "
                  f"({quote(name)}, 'Europe/Berlin', 'en-US', now(), now(), gen_random_uuid())")


def insert_user(account_id, email, archived=None):
    return insert(
        "INSERT INTO users (first_name, last_name, email, role, encrypted_password, account_id, created_at, "
        "updated_at, uuid, archived_at) VALUES "
        f"('Mia', 'Parity', {quote(email)}, 'admin', {quote(PASSWORD_HASH)}, {account_id}, "
        f"{quote(TIME)}, {quote(TIME)}, gen_random_uuid(), {quote(archived)})")


def insert_token(user_id, token, name, archived=None):
    return insert(
        "INSERT INTO mcp_tokens (user_id, name, sha256, token_prefix, archived_at, created_at, updated_at) VALUES "
        f"({user_id}, {quote(name)}, {quote(sha256(token))}, {quote(token[:5])}, {quote(archived)}, "
        f"{quote(TIME)}, {quote(TIME)})")


def insert_template(account_id, author_id, folder_id, name, submitters, fields, archived=None, preferences=None):
    return insert(
        "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id, created_at, "
        "updated_at, source, folder_id, preferences, archived_at) VALUES "
        f"(substr(md5(random()::text), 1, 14), {quote(name)}, '[]', {quote(json.dumps(fields))}, "
        f"{quote(json.dumps(submitters))}, {author_id}, {account_id}, {quote(TIME)}, {quote(TIME)}, 'native', "
        f"{folder_id}, {quote(json.dumps(preferences or {}))}, {quote(archived)})")


def insert_submission(account_id, user_id, template_id, submitters, completed=None, expire=None, archived=None):
    template = psql_json(f"SELECT row_to_json(t) FROM (SELECT fields, schema, submitters FROM templates "
                         f"WHERE id = {template_id}) t")
    submission_id = insert(
        "INSERT INTO submissions (template_id, created_by_user_id, account_id, slug, source, submitters_order, "
        "template_fields, template_schema, template_submitters, preferences, created_at, updated_at, "
        "completed_at, expire_at, archived_at) VALUES "
        f"({template_id}, {user_id}, {account_id}, substr(md5(random()::text), 1, 14), 'api', 'random', "
        f"{quote(template['fields'])}, {quote(template['schema'])}, {quote(template['submitters'])}, '{{}}', "
        f"{quote(TIME)}, {quote(TIME)}, {quote(completed)}, {quote(expire)}, {quote(archived)})")
    for uuid, email, name, phone, state in submitters:
        insert(
            "INSERT INTO submitters (submission_id, account_id, template_id, uuid, email, name, phone, slug, values, "
            "preferences, metadata, created_at, updated_at, sent_at, opened_at, completed_at, declined_at) VALUES "
            f"({submission_id}, {account_id}, {template_id}, {quote(uuid)}, {quote(email)}, {quote(name)}, "
            f"{quote(phone)}, substr(md5(random()::text), 1, 14), '{{}}', '{{}}', '{{}}', {quote(TIME)}, {quote(TIME)}, "
            f"{quote(TIME if state else None)}, {quote(TIME if state in ('opened', 'completed') else None)}, "
            f"{quote(TIME if state == 'completed' else None)}, {quote(TIME if state == 'declined' else None)})")
    return submission_id


def cleanup():
    accounts = psql(f"SELECT string_agg(account_id::text, ',') FROM users WHERE email LIKE '%@{DOMAIN}' "
                    f"OR email LIKE '%@{OTHER_DOMAIN}'")
    if not accounts:
        return
    users = psql(f"SELECT string_agg(id::text, ',') FROM users WHERE account_id IN ({accounts})")
    statements = [
        f"DELETE FROM webhook_attempts WHERE webhook_event_id IN (SELECT id FROM webhook_events "
        f"WHERE account_id IN ({accounts}))",
        f"DELETE FROM webhook_events WHERE account_id IN ({accounts})",
        f"DELETE FROM webhook_urls WHERE account_id IN ({accounts})",
        f"DELETE FROM search_entries WHERE account_id IN ({accounts})",
        f"DELETE FROM email_events WHERE account_id IN ({accounts})",
        f"DELETE FROM submission_events WHERE account_id IN ({accounts})",
        f"DELETE FROM submitters WHERE account_id IN ({accounts})",
        f"DELETE FROM submissions WHERE account_id IN ({accounts})",
        f"DELETE FROM templates WHERE account_id IN ({accounts})",
        f"DELETE FROM template_folders WHERE account_id IN ({accounts})",
        f"DELETE FROM email_messages WHERE account_id IN ({accounts})",
        f"DELETE FROM mcp_tokens WHERE user_id IN ({users})",
        f"DELETE FROM account_configs WHERE account_id IN ({accounts})",
        f"DELETE FROM users WHERE account_id IN ({accounts})",
        f"DELETE FROM accounts WHERE id IN ({accounts})",
    ]
    psql("; ".join(statements))


def seed():
    cleanup()
    a = insert_account("Parity MCP")
    admin = insert_user(a, ADMIN)
    member = insert_user(a, f"member@{DOMAIN}")
    archived_user = insert_user(a, f"archived@{DOMAIN}", archived=TIME)
    b = insert_account("Parity MCP Other")
    other = insert_user(b, f"other@{OTHER_DOMAIN}")
    psql(f"INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({a}, 'enable_mcp', 'true', now(), now())")
    tokens = {
        "admin": insert_token(admin, TOKENS["admin"], "Claude <Desktop>"),
        "admin_old": insert_token(admin, "ParityMcpAdminOldToken" + "x" * 21, "Old", archived=TIME),
        "member": insert_token(member, TOKENS["member"], "Member"),
        "archived": insert_token(admin, TOKENS["archived"], "Archived", archived=TIME),
        "archived_user": insert_token(archived_user, TOKENS["archived_user"], "Gone"),
        "disabled": insert_token(other, TOKENS["disabled"], "Other"),
    }
    folder = insert("INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at) VALUES "
                    f"('Default', {admin}, {a}, now(), now())")
    other_folder = insert("INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at) "
                          f"VALUES ('Default', {other}, {b}, now(), now())")
    parties = [{"name": "First Party", "uuid": "11111111-1111-4111-8111-111111111111"},
               {"name": "Second Party", "uuid": "22222222-2222-4222-8222-222222222222"}]
    s1, s2 = parties[0]["uuid"], parties[1]["uuid"]
    fields = [
        {"uuid": "f1000000-0000-4000-8000-000000000001", "submitter_uuid": s1, "name": "Full Name",
         "type": "text", "required": True, "areas": []},
        {"uuid": "f1000000-0000-4000-8000-000000000002", "submitter_uuid": s1, "name": "",
         "type": "signature", "required": True, "areas": []},
        {"uuid": "f1000000-0000-4000-8000-000000000003", "submitter_uuid": s2, "name": "Company <Inc> & Co",
         "type": "text", "required": False, "areas": []},
        {"uuid": "f1000000-0000-4000-8000-000000000004", "submitter_uuid": s2, "name": "Agree",
         "type": "checkbox", "areas": []},
        {"uuid": "f1000000-0000-4000-8000-000000000005", "submitter_uuid": "33333333-3333-4333-8333-333333333333",
         "name": "Orphan", "type": "date", "areas": []},
    ]
    t = {
        "nda": insert_template(a, admin, folder, "Parity MCP NDA <b>&", parties, fields),
        "archived": insert_template(a, admin, folder, "Parity MCP Archived NDA", parties, fields, archived=TIME),
        "empty": insert_template(a, admin, folder, "Parity MCP Empty", parties, []),
        "preserved": insert_template(a, admin, folder, "Parity MCP Preserved", parties, fields,
                                     preferences={"submitters_order": "preserved"}),
        "unique": insert_template(a, admin, folder, "Parity MCP Unique", parties, fields,
                                  preferences={"validate_unique_submitters": True}),
        "other": insert_template(b, other, other_folder, "Parity MCP Other Account", parties, fields),
    }
    subs = {
        "pending": insert_submission(a, admin, t["nda"], [
            (s1, f"alice@{DOMAIN}", "Alice Smith", "+15551234567", "sent"),
            (s2, f"bob@{DOMAIN}", "Bob Jones", None, None)]),
        "completed": insert_submission(a, admin, t["nda"], [
            (s1, f"carol@{DOMAIN}", "Carol King", None, "completed"),
            (s2, f"dave@{DOMAIN}", "Dave Lee", "+4915112345678", "completed")], completed=TIME),
        "declined": insert_submission(a, admin, t["preserved"], [
            (s1, f"erin@{DOMAIN}", "Erin Stone", None, "declined"),
            (s2, f"alice@{DOMAIN}", "Alice Smith", None, "opened")]),
        "expired": insert_submission(a, admin, t["nda"], [
            (s1, f"frank@{DOMAIN}", "Frank Moss", None, "opened")], expire="2025-02-01 00:00:00"),
        "archived": insert_submission(a, admin, t["nda"], [
            (s1, f"alice@{DOMAIN}", "Alice Smith", None, "sent")], archived=TIME),
        "other": insert_submission(b, other, t["other"], [
            (s1, f"alice@{OTHER_DOMAIN}", "Alice Smith", None, "sent")]),
    }
    hook = setup_rails(a, b)
    return {"a": a, "b": b, "admin": admin, "member": member, "tokens": tokens, "templates": t,
            "submissions": subs, "folder": folder, "hook": hook}


def setup_rails(a, b):
    """The search entries of the seeded records and a webhook URL, through Rails."""
    out = rails_runner(
        f"Template.where(account_id: [{a}, {b}]).each {{ |r| SearchEntries.reindex_record(r) }}; "
        f"Submission.where(account_id: [{a}, {b}]).each {{ |r| SearchEntries.reindex_record(r) }}; "
        f"w = WebhookUrl.create!(account: Account.find({a}), "
        f"url: 'http://{webhooks.HOST}:{webhooks.PORT}/hook', "
        "events: %w[template.created submission.created]); puts [w.id, w.hmac_secret].join(' ')")
    url_id, secret = out.split(" ")
    return {"id": int(url_id), "secret": secret}


# -- requests -------------------------------------------------------------------------------

def request(base, method, path, body=None, headers=None):
    req = urllib.request.Request(base + path, data=body, method=method)
    for key, value in (headers or {}).items():
        req.add_header(key, value)
    try:
        with urllib.request.urlopen(req) as response:
            return response.status, response.headers.get("Content-Type"), response.read().decode()
    except urllib.error.HTTPError as err:
        return err.code, err.headers.get("Content-Type"), err.read().decode()


def mcp(base, body, token="admin", method="POST", headers=None):
    all_headers = {"Content-Type": "application/json"}
    if token in TOKENS:
        all_headers["Authorization"] = f"Bearer {TOKENS[token]}"
    elif token is not None:
        all_headers["Authorization"] = token
    all_headers.update(headers or {})
    raw = body if isinstance(body, (bytes, type(None))) else (
        body.encode() if isinstance(body, str) else json.dumps(body).encode())
    return request(base, method, "/mcp", raw, all_headers)


def tool(name, arguments=None, rpc_id=1, omit_arguments=False):
    params = {"name": name}
    if not omit_arguments:
        params["arguments"] = arguments if arguments is not None else {}
    return {"jsonrpc": "2.0", "id": rpc_id, "method": "tools/call", "params": params}


def compare_mcp(label, body, token="admin", method="POST", headers=None, normalize=None):
    results = {name: mcp(base, body, token, method, headers) for name, base in (("rails", RAILS), ("rust", RUST))}
    a, b = results["rails"], results["rust"]
    if normalize:
        a, b = (a[0], a[1], normalize(a[2])), (b[0], b[1], normalize(b[2]))
    ok = a == b
    report(ok, f"{label} [{a[0]}]", None if ok else f"  rails {a}\n  rust  {b}")
    return results


def rust_422(label, body, token="admin"):
    status, _, text = mcp(RUST, body, token)
    report(status == 422 and "not supported yet" in text, f"{label} answers 422 on the Rust server [{status}]",
           None if status == 422 else text[:300])


# -- writes ---------------------------------------------------------------------------------

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def mailpit(method, path, body=None):
    req = urllib.request.Request(MAILPIT + path, method=method,
                                 data=json.dumps(body).encode() if body is not None else None)
    if body is not None:
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req) as response:
        text = response.read().decode()
        return json.loads(text) if text.strip().startswith(("{", "[")) else text


def ours(summary):
    return any(DOMAIN in (a.get("Address") or "") for a in summary.get("To") or [])


def clear_mail():
    ids = [m["ID"] for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]
    if ids:
        mailpit("DELETE", "/api/v1/messages", {"IDs": ids})


def collect_mail(expected):
    deadline = time.time() + 20
    while expected and time.time() < deadline:
        if len([m for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]) >= expected:
            break
        time.sleep(0.5)
    result = []
    for summary in [m for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]:
        message = mailpit("GET", f"/api/v1/message/{summary['ID']}")
        text = re.sub(r"https?://(localhost|127\.0\.0\.1):\d+", "ORIGIN", message["Text"] or "")
        text = re.sub(r"/s/[A-Za-z0-9]{14}(\?t=[A-Za-z0-9_-]+)?", "/s/SLUG", text)
        result.append({"subject": message["Subject"], "to": message["To"], "from": message["From"],
                       "reply_to": message["ReplyTo"], "text": re.sub(r"\s+", " ", text).strip()})
    clear_mail()
    return sorted(result, key=lambda m: json.dumps(m["to"]))


def created_state(ids, max_template, max_submission):
    a = ids["a"]
    templates = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.id), '[]') FROM (SELECT id, name, schema, fields, submitters, "
        "author_id, account_id, folder_id, source, preferences, shared_link, external_id, variables_schema, "
        "archived_at, length(slug) AS slug_length, (SELECT tsvector::text FROM search_entries e WHERE "
        "e.record_type = 'Template' AND e.record_id = templates.id) AS search_entry FROM templates "
        f"WHERE account_id = {a} AND id > {max_template}) t")
    submissions = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.id), '[]') FROM (SELECT id, template_id, created_by_user_id, "
        "source, submitters_order, preferences, template_fields, template_schema, template_submitters, "
        "variables_schema, variables, name, expire_at, completed_at, archived_at, length(slug) AS slug_length, "
        "(SELECT tsvector::text FROM search_entries e WHERE e.record_type = 'Submission' "
        "AND e.record_id = submissions.id) AS search_entry FROM submissions "
        f"WHERE account_id = {a} AND id > {max_submission}) t")
    submission_ids = [s["id"] for s in submissions] or [0]
    submitters = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.id), '[]') FROM (SELECT id, uuid, email, name, phone, \"values\", "
        "preferences, metadata, external_id, sent_at IS NOT NULL AS sent, opened_at, completed_at, declined_at, "
        "length(slug) AS slug_length, (SELECT tsvector::text FROM search_entries e WHERE "
        "e.record_type = 'Submitter' AND e.record_id = submitters.id) AS search_entry FROM submitters "
        f"WHERE submission_id IN ({','.join(map(str, submission_ids))})) t")
    events = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.event_type), '[]') FROM (SELECT event_type, data FROM "
        f"submission_events WHERE submission_id IN ({','.join(map(str, submission_ids))})) t")
    email_events = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.email), '[]') FROM (SELECT event_type, tag, email, emailable_type "
        f"FROM email_events WHERE account_id = {a} AND emailable_type = 'Submitter' AND emailable_id IN "
        f"(SELECT id FROM submitters WHERE submission_id IN ({','.join(map(str, submission_ids))}))) t")
    for t in templates:
        for key in ("schema", "fields", "submitters", "preferences", "variables_schema"):
            if isinstance(t.get(key), str):
                t[key] = json.loads(t[key])
    for s in submissions:
        for key in ("preferences", "template_fields", "template_schema", "template_submitters",
                    "variables_schema", "variables"):
            if isinstance(s.get(key), str):
                s[key] = json.loads(s[key])
    submitter_ids = [{"id": s.pop("id")} for s in submitters]
    for s in submitters:
        for key in ("values", "preferences", "metadata"):
            if isinstance(s.get(key), str):
                s[key] = json.loads(s[key])
    for e in events:
        e["data"] = json.loads(e["data"]) if isinstance(e["data"], str) else e["data"]
    state = {"templates": templates, "submissions": submissions, "submitters": submitters,
             "submission_events": events, "email_events": email_events, "submitter_ids": submitter_ids}
    return state


def remove_created(ids, max_template, max_submission):
    a = ids["a"]
    subs = f"SELECT id FROM submissions WHERE account_id = {a} AND id > {max_submission}"
    psql("; ".join([
        f"DELETE FROM search_entries WHERE record_type = 'Submitter' AND record_id IN "
        f"(SELECT id FROM submitters WHERE submission_id IN ({subs}))",
        f"DELETE FROM search_entries WHERE record_type = 'Submission' AND record_id IN ({subs})",
        f"DELETE FROM email_events WHERE emailable_type = 'Submitter' AND emailable_id IN "
        f"(SELECT id FROM submitters WHERE submission_id IN ({subs}))",
        f"DELETE FROM submission_events WHERE submission_id IN ({subs})",
        f"DELETE FROM submitters WHERE submission_id IN ({subs})",
        f"DELETE FROM submissions WHERE id IN ({subs})",
        f"DELETE FROM search_entries WHERE record_type = 'Template' AND record_id IN "
        f"(SELECT id FROM templates WHERE account_id = {a} AND id > {max_template})",
        f"DELETE FROM templates WHERE account_id = {a} AND id > {max_template}",
        f"DELETE FROM webhook_attempts WHERE webhook_event_id IN (SELECT id FROM webhook_events "
        f"WHERE account_id = {a})",
        f"DELETE FROM webhook_events WHERE account_id = {a}",
    ]))


def normalize_created(value, state):
    """New ids as <template N>/<submission N>, uuids, slugs and times."""
    names = {t["id"]: f"<template {i}>" for i, t in enumerate(state["templates"])}
    names.update({s["id"]: f"<submission {i}>" for i, s in enumerate(state["submissions"])})
    names.update({s["id"]: f"<submitter {i}>" for i, s in enumerate(state["submitter_ids"])})

    def text(string):
        for record_id, name in names.items():
            string = re.sub(rf"\b{record_id}\b", name, string)
        string = UUID.sub(lambda m: m.group(0) if m.group(0)[:8] in (
            "11111111", "22222222", "33333333", "f1000000") else "UUID", string)
        string = builder.TIME.sub("<time>", string)
        return re.sub(r"/s/[A-Za-z0-9]{14}", "/s/SLUG", string)

    def walk(item, key=None):
        if isinstance(item, dict):
            return {k: walk(v, k) for k, v in item.items()}
        if isinstance(item, list):
            return [walk(v) for v in item]
        if isinstance(item, bool) or item is None:
            return item
        if isinstance(item, int):
            return names.get(item, item)
        if isinstance(item, str):
            return "SLUG" if key == "slug" else text(item)
        return item

    return walk(value)


def write_case(label, ids, body, expected_hooks=0, expected_mail=0):
    max_template = int(psql("SELECT COALESCE(max(id), 0) FROM templates"))
    max_submission = int(psql("SELECT COALESCE(max(id), 0) FROM submissions"))
    out = {}
    for name, base in (("rails", RAILS), ("rust", RUST)):
        webhooks.wait_for(0, timeout=0)
        clear_mail()
        response = mcp(base, body)
        hooks = webhooks.summarize(webhooks.wait_for(expected_hooks), ids["hook"]["secret"])
        for hook in hooks:
            # The webhook and the invitation run as separate jobs on both backends, so the
            # invitation's `send_email` event may or may not be in the payload yet.
            data = hook["body"].get("data")
            if hook["body"].get("event_type") == "submission.created" and isinstance(data, dict):
                data["submission_events"] = "<racy>"
        mail = collect_mail(expected_mail)
        time.sleep(1)  # the reindex and email jobs
        state = created_state(ids, max_template, max_submission)
        out[name] = normalize_created({
            "response": list(response), "state": {k: v for k, v in state.items() if k != "submitter_ids"},
            "webhooks": builder.scrub_hooks(hooks), "mail": mail,
        }, state)
        remove_created(ids, max_template, max_submission)
    for key in ("response", "state", "webhooks", "mail"):
        same(f"{label}: {key}" if key == "response" else f"  {label}: {key}", out["rails"][key], out["rust"][key])


# -- settings -------------------------------------------------------------------------------

def page(text):
    text = TOKEN_RE.sub("TOKEN", text)
    text = re.sub(r"/settings/mcp/\d+", "/settings/mcp/ID", text)
    text = re.sub(r"edit_account_config_\d+", "edit_account_config_ID", text)
    return builder.normalize(text)


def flash_text(session):
    _, body, _ = session.get("/settings")
    match = re.search(r'<flash-message.*?</flash-message>', body, re.S)
    if not match:
        return None
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(0))).strip()


def token_rows(user_id):
    return psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.id), '[]') FROM (SELECT id, name, sha256, token_prefix, "
        f"archived_at, updated_at FROM mcp_tokens WHERE user_id = {user_id}) t")


def settings_write(label, sessions, user_id, action, body=page):
    """Runs `action` on Rails, puts the user's tokens back, then runs it on Rust."""
    before = token_rows(user_id)
    known = {r["id"]: r for r in before}
    results, rows, flashes = {}, {}, {}
    for name, session in sessions.items():
        results[name] = action(session)
        after = token_rows(user_id)
        token = TOKEN_RE.search(results[name][1] or "")
        rows[name] = {
            "created": [{"name": r["name"], "archived": r["archived_at"] is not None,
                         "prefix_matches": bool(token) and r["token_prefix"] == token.group(0)[:5],
                         "sha256_matches": bool(token) and r["sha256"] == sha256(token.group(0))}
                        for r in after if r["id"] not in known],
            "existing": [{"name": r["name"],
                          "archived_at": "same" if r["archived_at"] == known[r["id"]]["archived_at"] else "changed",
                          "updated_at": "same" if r["updated_at"] == known[r["id"]]["updated_at"] else "changed"}
                         for r in after if r["id"] in known],
        }
        flashes[name] = flash_text(session)
        psql(f"DELETE FROM mcp_tokens WHERE user_id = {user_id} AND id NOT IN ({','.join(map(str, known)) or '0'})")
        for r in before:
            psql(f"UPDATE mcp_tokens SET archived_at = {quote(r['archived_at'])}, updated_at = {quote(r['updated_at'])} "
                 f"WHERE id = {r['id']}")
    builder.compare(label, results, body)
    same(f"  {label}: stored rows", rows["rails"], rows["rust"])
    same(f"  {label}: flash", flashes["rails"], flashes["rust"])


# -- checks ---------------------------------------------------------------------------------

def protocol_checks(ids):
    ping = {"jsonrpc": "2.0", "id": 1, "method": "ping"}
    compare_mcp("auth: no token", ping, token=None)
    compare_mcp("auth: unknown token", ping, token="Bearer nope")
    compare_mcp("auth: not a bearer", ping, token=f"Token {TOKENS['admin']}")
    compare_mcp("auth: lowercase bearer", ping, token=f"bearer {TOKENS['admin']}")
    compare_mcp("auth: bearer without space", ping, token=f"Bearer{TOKENS['admin']}")
    compare_mcp("auth: bearer with tabs", ping, token=f"Bearer \t {TOKENS['admin']}")
    compare_mcp("auth: archived token", ping, token="archived")
    compare_mcp("auth: archived user", ping, token="archived_user")
    compare_mcp("auth: MCP disabled", ping, token="disabled")
    compare_mcp("auth: no token, parse error", "{", token=None)
    compare_mcp("auth: member", ping, token="member")

    compare_mcp("GET", None, method="GET")
    compare_mcp("GET with a body", ping, method="GET")
    compare_mcp("blank body", "  \n\t ")
    compare_mcp("empty body", b"")
    compare_mcp("parse error", "{bad")
    compare_mcp("parse error: trailing comma", '{"id":1,"method":"ping",}')
    compare_mcp("parse error: trailing garbage", '{"id":1,"method":"ping"} x')
    compare_mcp("parse error: unterminated comment", '/* {"id":1}')
    compare_mcp("parse error: lone surrogate", '{"id":"\\ud800","method":"ping"}')
    compare_mcp("parse error: control character", '{"id":"a\x01","method":"ping"}')
    compare_mcp("comments", '/* c */ {"id": 1, // x\n "method": "ping"} // end')
    compare_mcp("not an object: array", "[1]")
    compare_mcp("not an object: string", '"x"')
    compare_mcp("not an object: null", "null")
    for rpc_id in ('"x"', "12345678901234567890", "1.5e3", "1e20", "1.0e-7", "-0", "-0.0", '"<a>&\\u2028/\\u0001"',
                   '[1,{"a":null}]', "null", "true", "{}"):
        compare_mcp(f"ping: id {rpc_id}", f'{{"jsonrpc":"2.0","id":{rpc_id},"method":"ping"}}')
    compare_mcp("ping: no id", {"method": "ping"})
    compare_mcp("initialize", {"jsonrpc": "2.0", "id": 0, "method": "initialize",
                               "params": {"protocolVersion": "2025-06-18", "capabilities": {}}})
    compare_mcp("notifications/initialized", {"jsonrpc": "2.0", "method": "notifications/initialized"})
    compare_mcp("tools/list", {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    compare_mcp("unknown method", {"jsonrpc": "2.0", "id": 3, "method": "resources/list"})
    compare_mcp("method not a string", {"jsonrpc": "2.0", "id": 3, "method": ["ping"]})
    compare_mcp("method missing", {"jsonrpc": "2.0", "id": 3})
    compare_mcp("unknown tool", tool("delete_everything"))
    compare_mcp("tool name missing", {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {}})
    compare_mcp("tool name not a string", {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                                           "params": {"name": {"a": [1, "b"]}}})
    compare_mcp("tools/call without params", {"jsonrpc": "2.0", "id": 4, "method": "tools/call"})
    compare_mcp("tools/call with string params", {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                                                  "params": "search_templates"})
    compare_mcp("tools/call with array params", {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                                                 "params": ["search_templates"]})
    compare_mcp("tool arguments: number", tool("search_templates", 5))
    compare_mcp("tool arguments: false", tool("search_templates", False))
    compare_mcp("tool arguments: missing", tool("search_templates", omit_arguments=True))
    compare_mcp("form encoded body", "method=ping&id=1", headers={"Content-Type": "application/x-www-form-urlencoded"})


def read_checks(ids):
    t = ids["templates"]
    for args in ({}, {"q": ""}, {"q": " "}, {"q": "parity"}, {"q": "Parity MCP NDA"}, {"q": "nda"},
                 {"q": "archived"}, {"q": "other account"}, {"q": "pa"}, {"q": "<b>"}, {"q": "parity", "limit": 2},
                 {"q": "parity", "limit": "2"}, {"q": "parity", "limit": "1_0"}, {"q": "parity", "limit": 0},
                 {"q": "parity", "limit": -1}, {"q": "parity", "limit": 2.9}, {"q": "parity", "limit": None},
                 {"q": "parity", "limit": 1e30}, {"q": "", "limit": "999999999999999999999"}, {"q": None},
                 {"q": []}, {"q": {}}, {"q": 5}, {"q": True}, {"q": ["a"]}, {"q": "a\u0000"},
                 {"q": "parity", "limit": False}, {"q": "parity", "limit": [1]}, {"q": "2025"}):
        compare_mcp(f"search_templates {json.dumps(args)}", tool("search_templates", args))

    for value in (t["nda"], str(t["nda"]), f"{t['nda']}abc", f" {t['nda']}", f"+{t['nda']}", float(t["nda"]) + 0.9,
                  f"{t['nda']}.9", t["archived"], t["empty"], t["other"], 999999999, "abc", "", None, True, False,
                  {}, "0x3a", -t["nda"]):
        compare_mcp(f"load_template {json.dumps(value)}", tool("load_template", {"template_id": value}))
    compare_mcp("load_template without arguments", tool("load_template"))
    compare_mcp("load_template as another user", tool("load_template", {"template_id": t["nda"]}), token="member")

    for args in ({}, {"q": ""}, {"q": "alice"}, {"q": f"alice@{DOMAIN}"}, {"q": "Alice Smith"}, {"q": "smith"},
                 {"q": "bob"}, {"q": "carol"}, {"q": "erin"}, {"q": "frank"}, {"q": "Parity MCP NDA"},
                 {"q": "preserved"}, {"q": "other"}, {"q": "15551234567"}, {"q": "+1 555"}, {"q": "49151"},
                 {"q": "al"}, {"q": "nobody"}, {"q": "parity", "limit": 2}, {"q": "alice", "limit": "1"},
                 {"q": 5}, {"q": None}, {"q": "alice", "limit": True}, {"q": "a\u0000"}):
        compare_mcp(f"search_documents {json.dumps(args)}", tool("search_documents", args))


def write_checks(ids):
    t = ids["templates"]
    # create_template: a template with one party and the `template.created` webhook.
    write_case("create_template: named", ids, tool("create_template", {"name": "Parity MCP Created <x>"}), 1)
    write_case("create_template: blank name", ids, tool("create_template", {"name": "  "}), 1)
    write_case("create_template: no name", ids, tool("create_template", {}), 1)
    write_case("create_template: numeric name", ids, tool("create_template", {"name": 12.5}), 1)
    write_case("create_template: array name", ids, tool("create_template", {"name": ["a", None]}), 1)
    write_case("create_template: blank url", ids, tool("create_template", {"name": "Parity MCP Url", "url": ""}), 1)
    write_case("create_template: padded name", ids, tool("create_template", {"name": " \u3000Padded\t"}), 1)
    write_case("create_template: zero-width name", ids, tool("create_template", {"name": "\u200b"}))

    # send_documents
    alice, bob = f"alice@{DOMAIN}", f"bob@{DOMAIN}"
    write_case("send_documents: both parties with fields", ids, tool("send_documents", {
        "template_id": t["nda"],
        "submitters": [
            {"email": alice, "name": "Alice Smith", "role": "First Party",
             "fields": [{"name": "Full Name", "value": "Alice Smith"}, {"name": "", "value": "x"},
                        {"name": "Unknown", "value": 1}]},
            {"email": bob, "role": "Second Party", "phone": "+1 (555) 123-4567",
             "fields": {"name": "Agree", "value": True}},
        ]}), 1, 2)
    write_case("send_documents: by position, no roles", ids, tool("send_documents", {
        "template_id": str(t["nda"]), "submitters": [{"email": alice}, {"email": bob, "name": ""}]}), 1, 2)
    write_case("send_documents: one party", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"email": "ALICE@" + DOMAIN.upper(), "role": "Second Party"}]}), 1, 1)
    write_case("send_documents: name only", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"name": "Nameless"}]}), 1, 0)
    write_case("send_documents: preserved order", ids, tool("send_documents", {
        "template_id": t["preserved"], "submitters": [{"email": alice}, {"email": bob}]}), 1, 1)
    write_case("send_documents: no valid submitters", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"email": ""}, {"role": "First Party"}]}))
    write_case("send_documents: empty submitters", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": []}))
    write_case("send_documents: no submitters", ids, tool("send_documents", {"template_id": t["nda"]}))
    write_case("send_documents: unknown role", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"email": alice, "role": "Witness"}]}))
    write_case("send_documents: too many parties", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"email": alice}, {"email": bob}, {"email": f"c@{DOMAIN}"}]}))
    write_case("send_documents: same emails", ids, tool("send_documents", {
        "template_id": t["unique"], "submitters": [{"email": alice}, {"email": alice}]}))
    write_case("send_documents: archived template", ids, tool("send_documents", {
        "template_id": t["archived"], "submitters": [{"email": alice}]}))
    write_case("send_documents: template without fields", ids, tool("send_documents", {
        "template_id": t["empty"], "submitters": [{"email": alice}]}))
    write_case("send_documents: another account's template", ids, tool("send_documents", {
        "template_id": t["other"], "submitters": [{"email": alice}]}))
    write_case("send_documents: missing template", ids, tool("send_documents", {"submitters": [{"email": alice}]}))
    write_case("send_documents: submitters not a list", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": "alice"}))
    write_case("send_documents: a submitter not an object", ids, tool("send_documents", {
        "template_id": t["nda"], "submitters": ["alice"]}))


def settings_checks(ids):
    sessions = {"rails": Session(RAILS, ADMIN, PASSWORD), "rust": Session(RUST, ADMIN, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    admin, a = ids["admin"], ids["a"]

    def get(label, path, headers=None, who=sessions):
        builder.compare(label, {n: s.get(path, headers) for n, s in who.items()}, page)

    get("settings: tokens, MCP on", "/settings/mcp")
    get("settings: new token modal", "/settings/mcp/new")
    get("settings: new token modal in a frame", "/settings/mcp/new", {"Turbo-Frame": "modal"})
    get("settings: signed out", "/settings/mcp", who=signed_out)
    get("settings: unrouted show", f"/settings/mcp/{ids['tokens']['admin']}")
    psql(f"UPDATE account_configs SET value = 'false' WHERE account_id = {a} AND key = 'enable_mcp'")
    get("settings: MCP off", "/settings/mcp")
    psql(f"DELETE FROM account_configs WHERE account_id = {a} AND key = 'enable_mcp'")
    psql(f"UPDATE mcp_tokens SET archived_at = now() WHERE user_id = {admin} AND archived_at IS NULL")
    get("settings: no config, no tokens", "/settings/mcp")
    psql(f"UPDATE mcp_tokens SET archived_at = NULL WHERE id = {ids['tokens']['admin']}")
    psql(f"INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({a}, 'enable_mcp', 'true', now(), now())")
    psql(f"UPDATE accounts SET locale = 'de-DE', timezone = 'America/New_York' WHERE id = {a}")
    get("settings: German account locale, New York", "/settings/mcp")
    psql(f"UPDATE accounts SET locale = 'en-US', timezone = 'Europe/Berlin' WHERE id = {a}")

    turbo = {"Accept": "text/vnd.turbo-stream.html, text/html, application/xhtml+xml"}
    settings_write("create token", sessions, admin,
                   lambda s: s.form("POST", "/settings/mcp", [("mcp_token[name]", "Cursor <&>")], turbo))
    settings_write("create token: blank name", sessions, admin,
                   lambda s: s.form("POST", "/settings/mcp", [("mcp_token[name]", "")]))
    settings_write("create token: JSON", sessions, admin,
                   lambda s: s.json("POST", "/settings/mcp", {"mcp_token": {"name": 5, "other": "x"}}))
    settings_write("create token: no params", sessions, admin,
                   lambda s: s.form("POST", "/settings/mcp", [("other", "x")]), None)
    settings_write("create token: no name", sessions, admin,
                   lambda s: s.form("POST", "/settings/mcp", [("mcp_token[other]", "x")]), None)
    settings_write("create token: params not a hash", sessions, admin,
                   lambda s: s.form("POST", "/settings/mcp", [("mcp_token", "x")]), None)

    def destroy(token_id, referer=None):
        headers = {"Referer": referer} if referer else None
        return lambda s: s.form("DELETE", f"/settings/mcp/{token_id}", [], headers)

    settings_write("remove token", sessions, admin, destroy(ids["tokens"]["admin"]))
    settings_write("remove token: back to the referer", sessions, admin,
                   destroy(ids["tokens"]["admin"], "http://localhost:3000/settings/profile"))
    settings_write("remove token: archived", sessions, admin, destroy(ids["tokens"]["archived"]))
    settings_write("remove token: another user's", sessions, admin, destroy(ids["tokens"]["member"]))
    settings_write("remove token: missing", sessions, admin, destroy(999999999))

    for label, method, path in (("settings page", "GET", "/settings/mcp"),
                                ("new token modal", "GET", "/settings/mcp/new")):
        status, body, _ = sessions["rust"].get(path, NATIVE) if method == "GET" else (None, "", None)
        report(status == 422 and "not supported yet" in body,
               f"{label} in the Hotwire Native apps answers 422 on the Rust server [{status}]")


def unsupported_checks(ids):
    t = ids["templates"]
    rust_422("create_template from a URL", tool("create_template", {"name": "x", "url": "https://example.com/a.pdf"}))
    rust_422("load_template with an array id", tool("load_template", {"template_id": [t["nda"]]}))
    rust_422("string tool arguments", tool("search_templates", "abc"))
    rust_422("integers beyond 64 bits", '{"jsonrpc":"2.0","id":123456789012345678901234,"method":"ping"}')
    rust_422("template ids beyond 64 bits", tool("load_template", {"template_id": 99999999999999999999}))
    rust_422("template ids that are hashes", tool("load_template", {"template_id": {"id": t["nda"]}}))
    rust_422("submitter fields that are not objects", tool("send_documents", {
        "template_id": t["nda"], "submitters": [{"email": f"alice@{DOMAIN}", "fields": ["Full Name"]}]}))


def main():
    ids = seed()
    server = HTTPServer(("0.0.0.0", webhooks.PORT), webhooks.Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        protocol_checks(ids)
        read_checks(ids)
        write_checks(ids)
        settings_checks(ids)
        unsupported_checks(ids)
    finally:
        server.shutdown()
        clear_mail()
        if not os.environ.get("MCP_KEEP"):
            cleanup()
    print(f"\n{'all ok' if not builder.FAILURES else f'{builder.FAILURES} failure(s)'}")
    sys.exit(1 if builder.FAILURES else 0)


if __name__ == "__main__":
    main()
