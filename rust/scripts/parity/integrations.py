#!/usr/bin/env python3
"""Compares the integration settings of the Rails reference app and the Rust server.

    rust/scripts/parity/integrations.py

Seeds over SQL and through Rails' own endpoints (the encrypted rows): an account of its own
with a user whose password is known, a template, a completed party, and another account
for the authorization checks. Signed in as that user on each backend, the script compares:

1. `/settings/api` (testing and production account, rotating the token,
   `/settings/reveal_access_token` with a right and a wrong password and its rate limit)
   and `/testing_api_settings`;
2. the webhooks: `/settings/webhooks` (none, one with and without events, several,
   paginated and filtered event logs, the example payload), `/settings/webhooks/new`,
   creating, updating and deleting, `/webhook_secret/:id` and `/webhook_hmac/:id` with
   their saves, `/webhook_preferences/:id`, the event drawer
   (`/settings/webhooks/:id/events/:uuid`) for each kind of record, its resend and refresh
   streams, and the test webhook (`SendTestWebhookRequestJob`) as a capture server
   receives it;
3. `/settings/email` (the page, saving with the `SettingsMailer` email through Mailpit,
   the errors), `/settings/storage` (each service), `/settings/search_entries_reindex`,
   `/timestamp_server` (the request a test timestamp server receives, its failures) and
   `/verify_pdf_signature` (signed, unsigned and broken PDFs);
4. other accounts' records, missing ids, signed out, and the Hotwire Native pages.

Each write runs on Rails, the database is put back, and the same request runs on the Rust
server; the responses (status, redirect, body), the flash, the stored rows (encrypted
columns decrypted) and the captured requests are compared. The rows the script creates
are removed at the end.
"""

import base64
import hashlib
import hmac
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import ar_encryption
import builder
from builder import RAILS, RUST, Session, compare, location, psql, psql_json, quote, report, same
from uploads import multipart

SECRET_KEY_BASE = os.environ.get(
    "SECRET_KEY_BASE",
    "rust-dev-secret-key-base-not-for-production-use-0123456789abcdef0123456789abcdef",
)
EMAIL = "parity-integrations@example.com"
OTHER_EMAIL = "parity-integrations-other@example.com"
PASSWORD = "parity-settings-password"
# Devise's bcrypt of PASSWORD (cost 10, `$2a$`), as in settings.py.
PASSWORD_HASH = "$2a$10$v7HdqV1eJDpvKA28Y1x9WOLuDd0njsNnPXxo9crVeL3Lj8I39ZooS"
KEY = ar_encryption.key_from_secret_key_base(SECRET_KEY_BASE)
TURBO_STREAM = {"Accept": "text/vnd.turbo-stream.html, text/html, application/xhtml+xml"}
FRAME = {"Turbo-Frame": "modal"}
DRAWER = {"Turbo-Frame": "drawer"}
HOOK_HOST = os.environ.get("HOOK_HOST", "127.0.0.1")
HOOK_PORT = int(os.environ.get("INTEGRATIONS_HOOK_PORT", "4601"))
MAILPIT = os.environ.get("MAILPIT_URL", "http://127.0.0.1:8025")
SAMPLES = Path(__file__).resolve().parents[2] / "crates/pdf/tests/fixtures"


def decrypt(value):
    try:
        return json.loads(ar_encryption.decrypt(value, KEY))
    except ValueError:
        return ar_encryption.decrypt(value, KEY)
    except Exception as err:  # noqa: BLE001
        return f"<undecryptable: {err}>"


# -- seed -----------------------------------------------------------------------------------

def seed_user(email, account_name):
    user = psql_json(f"SELECT row_to_json(u) FROM (SELECT id, account_id FROM users WHERE email = {quote(email)}) u")
    if user:
        psql(f"UPDATE users SET encrypted_password = {quote(PASSWORD_HASH)}, archived_at = NULL, locked_at = NULL, "
             f"failed_attempts = 0, created_at = now() - interval '1 year' WHERE id = {user['id']}")
        return user["id"], user["account_id"]
    account_id = int(psql(
        "INSERT INTO accounts (name, timezone, locale, created_at, updated_at, uuid) VALUES "
        f"({quote(account_name)}, 'UTC', 'en-US', now(), now(), gen_random_uuid()) RETURNING id").splitlines()[0])
    user_id = int(psql(
        "INSERT INTO users (first_name, last_name, email, role, encrypted_password, account_id, created_at, "
        f"updated_at, uuid) VALUES ('Inte', 'Grations', {quote(email)}, 'admin', {quote(PASSWORD_HASH)}, {account_id}, "
        "now() - interval '1 year', now(), gen_random_uuid()) RETURNING id").splitlines()[0])
    return user_id, account_id


def reset_account(user_id, account_id):
    psql(f"UPDATE accounts SET name = 'Parity Integrations', timezone = 'UTC', locale = 'en-US' WHERE id = {account_id}")
    psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN (SELECT id FROM webhook_events "
         f"WHERE account_id = {account_id})")
    for table in ("webhook_events", "webhook_urls", "encrypted_configs", "account_configs"):
        psql(f"DELETE FROM {table} WHERE account_id = {account_id}")


def seed_records(account_id, user_id):
    """A template with two parties and a submission whose first party completed it."""
    folder = psql(f"SELECT id FROM template_folders WHERE account_id = {account_id} ORDER BY id LIMIT 1")
    if not folder:
        folder = psql("INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at) VALUES "
                      f"('Default', {user_id}, {account_id}, now(), now()) RETURNING id").splitlines()[0]
    template = psql(f"SELECT id FROM templates WHERE account_id = {account_id} ORDER BY id DESC LIMIT 1")
    submitters = [{"name": "Signer & <Co>", "uuid": "a7c2b9a0-1e1c-4a52-9f0d-6e0c9c2a1b01"},
                  {"name": "Second Party", "uuid": "a7c2b9a0-1e1c-4a52-9f0d-6e0c9c2a1b02"}]
    fields = [{"uuid": "f1c2b9a0-1e1c-4a52-9f0d-6e0c9c2a1b03", "submitter_uuid": submitters[0]["uuid"],
               "name": "Full Name", "type": "text", "required": True, "areas": []}]
    if not template:
        template = psql(
            "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id, folder_id, "
            "created_at, updated_at, source, preferences, shared_link, variables_schema) VALUES "
            f"('parityIntegr01', 'Integrations \"NDA\"', '[]', {quote(json.dumps(fields))}, "
            f"{quote(json.dumps(submitters))}, {user_id}, {account_id}, {folder}, now(), now(), 'native', '{{}}', "
            "false, NULL) RETURNING id").splitlines()[0]
    submission = psql(f"SELECT id FROM submissions WHERE account_id = {account_id} ORDER BY id LIMIT 1")
    if not submission:
        submission = psql(
            "INSERT INTO submissions (template_id, created_by_user_id, slug, source, submitters_order, "
            "template_fields, template_schema, template_submitters, preferences, account_id, created_at, updated_at) "
            f"VALUES ({template}, {user_id}, 'parityIntSub01', 'invite', 'random', {quote(json.dumps(fields))}, '[]', "
            f"{quote(json.dumps(submitters))}, '{{}}', {account_id}, now() - interval '2 days', "
            "now() - interval '2 days') RETURNING id").splitlines()[0]
        for i, (party, email) in enumerate([(submitters[0], "signer@example.com"),
                                            (submitters[1], "second@example.com")]):
            completed = "now() - interval '1 day'" if i == 0 else "NULL"
            values = {fields[0]["uuid"]: "Jane <Doe> & \"Co\""} if i == 0 else {}
            psql("INSERT INTO submitters (submission_id, uuid, email, slug, values, preferences, metadata, account_id, "
                 "sent_at, opened_at, completed_at, name, created_at, updated_at) VALUES "
                 f"({submission}, {quote(party['uuid'])}, {quote(email)}, 'parityIntSbr0{i}', "
                 f"{quote(json.dumps(values))}, '{{}}', '{{}}', {account_id}, now() - interval '2 days', "
                 f"{completed}, {completed}, {'NULL' if i else quote('Jane Doe')}, now() - interval '2 days', "
                 "now() - interval '2 days')")
    submitter = psql(f"SELECT id FROM submitters WHERE submission_id = {submission} ORDER BY id LIMIT 1")
    return int(template), int(submission), int(submitter)


# -- state ----------------------------------------------------------------------------------

TABLES = {
    "webhook_urls": "account_id = {a}",
    "webhook_events": "account_id = {a}",
    "webhook_attempts": "webhook_event_id IN (SELECT id FROM webhook_events WHERE account_id = {a})",
    "encrypted_configs": "account_id = {a}",
    "account_configs": "account_id = {a}",
    "access_tokens": "user_id = {u}",
}


def raw_state(ids):
    parts = [f"'{t}', COALESCE((SELECT json_agg(t ORDER BY t.id) FROM {t} t WHERE {w.format(**ids)}), '[]')"
             for t, w in TABLES.items()]
    parts.append("'first_configs', COALESCE((SELECT json_agg(t ORDER BY t.id) FROM account_configs t "
                 "WHERE account_id = (SELECT min(id) FROM accounts) AND key = 'fulltext_search'), '[]')")
    return psql_json(f"SELECT json_build_object({', '.join(parts)})")


def restore(ids, raw):
    statements = []
    # Attempts first: their rows go by the events' ids.
    statements.append(f"DELETE FROM webhook_attempts WHERE {TABLES['webhook_attempts'].format(**ids)}")
    for table, where in TABLES.items():
        if table != "webhook_attempts":
            statements.append(f"DELETE FROM {table} WHERE {where.format(**ids)}")
    for table in TABLES:
        statements.append(f"INSERT INTO {table} SELECT * FROM json_populate_recordset(NULL::{table}, "
                          f"{quote(json.dumps(raw[table]))})")
    statements.append("DELETE FROM account_configs WHERE account_id = (SELECT min(id) FROM accounts) "
                      "AND key = 'fulltext_search'")
    statements.append("INSERT INTO account_configs SELECT * FROM json_populate_recordset(NULL::account_configs, "
                      f"{quote(json.dumps(raw['first_configs']))})")
    psql("; ".join(statements))


def state(ids, before):
    """The rows a write may change, with ids dropped and times as same/changed/new."""
    raw = raw_state(ids)
    old = {t: {r["id"]: r for r in before[t]} for t in TABLES} if before else {}

    def times(table, row):
        prev = old.get(table, {}).get(row["id"])
        out = {}
        for col in ("created_at", "updated_at"):
            if col in row:
                out[col] = "new" if prev is None else ("same" if prev[col] == row[col] else "changed")
        return out

    def known(table, row):
        return "existing" if row["id"] in old.get(table, {}) else "new"

    token_rows = []
    for r in raw["access_tokens"]:
        token = decrypt(r["token"])
        prev = old.get("access_tokens", {}).get(r["id"])
        token_rows.append({
            "token": "same" if prev and decrypt(prev["token"]) == token else "changed",
            "length": len(token), "base58": bool(re.fullmatch(r"[1-9A-HJ-NP-Za-km-z]+", token)),
            "sha256_ok": r["sha256"] == hashlib.sha256(token.encode()).hexdigest(), **times("access_tokens", r),
        })
    urls = []
    for r in raw["webhook_urls"]:
        url = decrypt(r["url"])
        hmac = decrypt(r["hmac_secret"])
        prev = old.get("webhook_urls", {}).get(r["id"])
        urls.append({
            "row": known("webhook_urls", r), "url": url, "events": json.loads(r["events"]),
            "events_text": r["events"], "secret": decrypt(r["secret"]),
            "sha1_ok": r["sha1"] == hashlib.sha1(url.encode()).hexdigest(),
            "hmac": ("same" if prev and decrypt(prev["hmac_secret"]) == hmac else
                     ("whsec" if str(hmac).startswith("whsec_") else hmac)),
            **times("webhook_urls", r),
        })
    event_ids = {r["id"]: r["uuid"] for r in raw["webhook_events"]}
    return {
        "access_tokens": token_rows,
        "webhook_urls": urls,
        "webhook_events": [{k: v for k, v in r.items() if k not in ("id", "webhook_url_id", "account_id",
                                                                     "created_at", "updated_at")}
                           | {"row": known("webhook_events", r), **times("webhook_events", r)}
                           for r in raw["webhook_events"]],
        "webhook_attempts": [{"event": event_ids.get(r["webhook_event_id"]), "status": r["response_status_code"],
                              "body": r["response_body"], "attempt": r["attempt"],
                              "row": known("webhook_attempts", r)} for r in raw["webhook_attempts"]],
        "encrypted_configs": sorted(({"key": r["key"], "value": decrypt(r["value"]),
                                      **times("encrypted_configs", r)} for r in raw["encrypted_configs"]),
                                    key=lambda r: r["key"]),
        "account_configs": sorted(({"key": r["key"], "value": r["value"], **times("account_configs", r)}
                                   for r in raw["account_configs"]), key=lambda r: r["key"]),
        "first_fulltext_search": [{"value": r["value"], **times("account_configs", r)} for r in raw["first_configs"]],
    }


# -- capture servers ------------------------------------------------------------------------

class Capture:
    """An HTTP server that records requests and answers with a configurable status."""

    def __init__(self, port):
        self.requests = []
        self.status = 200
        self.body = b"ok"
        capture = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802
                length = int(self.headers.get("Content-Length") or 0)
                capture.requests.append({"path": self.path, "headers": {k.lower(): v for k, v in self.headers.items()},
                                         "body": self.rfile.read(length)})
                self.send_response(capture.status)
                self.send_header("Content-Length", str(len(capture.body)))
                self.end_headers()
                self.wfile.write(capture.body)

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer(("0.0.0.0", port), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def take(self, count=1, timeout=20):
        deadline = time.time() + timeout
        while len(self.requests) < count and time.time() < deadline:
            time.sleep(0.2)
        out, self.requests = self.requests, []
        return out


# -- comparisons ----------------------------------------------------------------------------

def normalize(text):
    text = builder.normalize(text)
    # The time zone-less timestamps of the example payloads (`Time.current.iso8601`).
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "TIME", text)
    text = re.sub(r"(api_key\" type=\"text\" value=\"|data-token=\"|data-text=\")[1-9A-HJ-NP-Za-km-z]{43}\"",
                  r'\1TOKEN"', text)
    text = re.sub(r"(value=\"|data-token=\"|data-text=\")[1-9A-HJ-NP-Za-km-z]{5}\*{38}\"", r'\1TOKEN*"', text)
    return text


def flash_text(session):
    _, body, _ = session.get("/settings")
    match = re.search(r'<flash-message.*?</flash-message>', body, re.S)
    if not match:
        return None
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(0))).strip()


def body_of(kind):
    if kind == "status":
        return None
    return normalize


def write(label, sessions, ids, action, body="page", flash=True, content_type=True, setup=None, after=None):
    """Runs `action(session)` on Rails, puts the database back, runs it on Rust; compares
    the responses, the flash, the stored rows and what `after(name)` returns."""
    before = raw_state(ids)
    results, rows, flashes, extra = {}, {}, {}, {}
    for name, session in sessions.items():
        restore(ids, before)
        if setup:
            setup()
            start = raw_state(ids)
        else:
            start = before
        results[name] = action(session)
        if after:
            extra[name] = after(name)
        rows[name] = state(ids, start)
        if flash:
            flashes[name] = flash_text(session)
    restore(ids, before)
    compare(label, results, body_of(body), content_type=content_type)
    same(f"  {label}: stored rows", rows["rails"], rows["rust"])
    if flash:
        same(f"  {label}: flash", flashes["rails"], flashes["rust"])
    if after:
        same(f"  {label}: captured", extra["rails"], extra["rust"])
    return results


def pages(label, sessions, paths):
    for path in paths:
        headers = None
        if isinstance(path, tuple):
            path, headers = path
        results = {name: s.get(path, headers) for name, s in sessions.items()}
        compare(f"{label}: GET {path}{' (frame)' if headers else ''}", results, normalize)


def dump(session, paths, directory="/tmp/integrations-ref"):
    """Saves pages, for writing templates."""
    Path(directory).mkdir(exist_ok=True)
    for path in paths:
        headers = None
        if isinstance(path, tuple):
            path, headers = path
        status, body, _ = session.get(path, headers)
        name = re.sub(r"[^A-Za-z0-9]+", "_", path).strip("_") + ("_frame" if headers else "")
        Path(directory, f"{name}.html").write_text(body)
        print(status, path, name)


def add_events(webhook_id, account_id, submission_id, submitter_id, template_id):
    """Events of each kind with attempts: succeeded, failed (retry pending, given up),
    pending, a manual resend, and one whose record is gone."""
    rows = [
        ("form.completed", "Submitter", submitter_id, "success", [(0, 200, None, "2 hours")]),
        ("form.viewed", "Submitter", submitter_id, "error",
         [(0, 500, "Internal <b>error</b>", "3 minutes"), (1, 0, "ConnectionFailed", "1 minute")]),
        ("submission.created", "Submission", submission_id, "error",
         [(0, 422, "", "3 days"), (1, 404, None, "2 days"), (99999, 410, "gone", "1 day")]),
        ("submission.completed", "Submission", submission_id, "pending", []),
        ("submission.archived", "Submission", submission_id, "success", [(0, 302, None, "5 hours")]),
        ("template.created", "Template", template_id, "success", [(0, 201, None, "6 hours")]),
        ("template.archived", "Template", template_id, "success", [(0, 204, None, "7 hours")]),
        ("form.started", "Submitter", 0, "error", [(0, 503, "busy", "8 hours")]),
    ]
    uuids = []
    for i, (event_type, record_type, record_id, status, attempts) in enumerate(rows):
        uuid = f"00000000-0000-4000-8000-{i:012d}"
        event_id = psql(
            "INSERT INTO webhook_events (uuid, webhook_url_id, account_id, record_id, record_type, event_type, "
            f"status, created_at, updated_at) VALUES ('{uuid}', {webhook_id}, {account_id}, {record_id}, "
            f"'{record_type}', '{event_type}', '{status}', '2026-11-20 10:{i:02d}:00', now()) RETURNING id").splitlines()[0]
        for attempt, code, body, ago in attempts:
            psql("INSERT INTO webhook_attempts (webhook_event_id, response_body, response_status_code, attempt, "
                 f"created_at, updated_at) VALUES ({event_id}, {quote(body)}, {code}, {attempt}, "
                 f"now() - interval '{ago}', now())")
        uuids.append(uuid)
    return uuids


def create_webhook(session, url, events=None):
    fields = [("webhook_url[url]", url)]
    for event in events or []:
        fields.append(("webhook_url[events][]", event))
    session.form("POST", "/settings/webhooks", fields)
    flash_text(session)


def main():
    user_id, account_id = seed_user(EMAIL, "Parity Integrations")
    other_user_id, other_account_id = seed_user(OTHER_EMAIL, "Parity Integrations Other")
    reset_account(user_id, account_id)
    reset_account(other_user_id, other_account_id)
    template_id, submission_id, submitter_id = seed_records(account_id, user_id)
    ids = {"a": account_id, "u": user_id}
    sessions = {"rails": Session(RAILS, EMAIL, PASSWORD), "rust": Session(RUST, EMAIL, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    only = set(sys.argv[1:])

    def wanted(name):
        return not only or name in only

    if wanted("pages"):
        pages("signed out", signed_out, ["/settings/api", "/settings/webhooks", "/settings/email",
                                         "/settings/storage", "/testing_api_settings", "/webhook_hmac/1"])
        # The access token is created on first view; then both servers show the same one.
        sessions["rails"].get("/settings/api")
        pages("no webhooks", sessions, [
            "/settings/api", "/settings/reveal_access_token", ("/settings/reveal_access_token", FRAME),
            "/settings/webhooks", "/settings/webhooks/new", ("/settings/webhooks/new", FRAME),
            "/settings/email", "/settings/storage", "/testing_api_settings",
        ])
    if wanted("webhook_pages"):
        webhook_pages(sessions, ids, account_id, other_account_id, template_id, submission_id, submitter_id)
    if wanted("api"):
        api_writes(sessions, ids)
    if wanted("webhooks"):
        webhook_writes(sessions, ids, account_id, other_account_id, template_id, submission_id, submitter_id)
    if wanted("email"):
        email_writes(sessions, ids)
    if wanted("storage"):
        storage_writes(sessions, ids)
    if wanted("reindex"):
        reindex_writes(sessions, ids, template_id)
    if wanted("timestamp"):
        timestamp_writes(sessions, ids)
    if wanted("verify"):
        verify_writes(sessions)
    if wanted("native"):
        for path in ("/settings/api", "/settings/webhooks", "/settings/email", "/settings/storage",
                     "/settings/reveal_access_token", "/settings/webhooks/new"):
            status, body, _ = sessions["rust"].get(path, {"User-Agent": "Hotwire Native iOS"})
            report(status == 422 and "not supported yet" in body, f"Hotwire Native: {path} answers 422 [{status}]")

    reset_account(user_id, account_id)
    reset_account(other_user_id, other_account_id)
    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


def webhook_id_of(account_id, offset=0):
    return int(psql(f"SELECT id FROM webhook_urls WHERE account_id = {account_id} ORDER BY id LIMIT 1 OFFSET {offset}"))


def webhook_pages(sessions, ids, account_id, other_account_id, template_id, submission_id, submitter_id):
    reset_account(ids["u"], account_id)
    # The "pages" section leaves the same flash in both sessions (`/testing_api_settings`); only the
    # Rails session makes the next requests, so read it in both.
    for session in sessions.values():
        flash_text(session)
    rails = sessions["rails"]
    # One webhook without events: the example payload, without the test button.
    create_webhook(rails, "https://example.com/hook?a=1&b=<2>")
    hook = webhook_id_of(account_id)
    pages("webhook without events", sessions, ["/settings/webhooks", f"/settings/webhooks/{hook}"])
    rails.form("PUT", f"/webhook_preferences/{hook}", [("webhook_url[events][form.completed]", "1")])
    pages("webhook with form.completed", sessions, ["/settings/webhooks", f"/settings/webhooks/{hook}",
                                                    f"/webhook_secret/{hook}", (f"/webhook_secret/{hook}", FRAME),
                                                    f"/webhook_hmac/{hook}", (f"/webhook_hmac/{hook}", FRAME)])
    rails.form("PUT", f"/webhook_secret/{hook}", [("webhook_url[secret][key]", "X-Token"),
                                                  ("webhook_url[secret][value]", "s3cr\"et <&>")])
    flash_text(rails)
    pages("webhook with a secret header", sessions, [(f"/webhook_secret/{hook}", FRAME)])
    uuids = add_events(hook, account_id, submission_id, submitter_id, template_id)
    base = f"/settings/webhooks/{hook}"
    pages("event log", sessions, [
        "/settings/webhooks", base, f"{base}?status=error", f"{base}?status=success", f"{base}?status=pending",
        f"{base}?status=error&page=2", f"{base}?page=1&limit=3", f"{base}?page=2&limit=3", f"{base}?page=3&limit=3",
        f"{base}?page=9&limit=3", f"{base}?page=2+5&limit=3&x[]=1", "/settings/webhooks?status=error&q=x",
    ])
    pages("event drawers", sessions, [(f"{base}/events/{u}", DRAWER) for u in uuids] + [f"{base}/events/{uuids[0]}"])
    for locale, timezone in (("de-DE", "Berlin"), ("en-GB", "America/Boise")):
        psql(f"UPDATE accounts SET locale = '{locale}', timezone = '{timezone}' WHERE id = {account_id}")
        pages(f"{locale}, {timezone}", sessions, [base, (f"{base}/events/{uuids[1]}", DRAWER),
                                                  (f"{base}/events/{uuids[2]}", DRAWER)])
    psql(f"UPDATE accounts SET locale = 'en-US', timezone = 'UTC' WHERE id = {account_id}")
    # Several webhooks: the list.
    create_webhook(rails, "https://example.com/second", ["form.viewed", "template.created", "submission.archived"])
    pages("two webhooks", sessions, ["/settings/webhooks", f"/settings/webhooks/{webhook_id_of(account_id, 1)}"])
    # Other accounts' webhooks and missing records.
    create_webhook(Session(RAILS, OTHER_EMAIL, PASSWORD), "https://example.com/other")
    other = webhook_id_of(other_account_id)
    for path in (f"/settings/webhooks/{other}", f"/webhook_secret/{other}", f"/webhook_hmac/{other}",
                 f"/settings/webhooks/{other}/events/{uuids[0]}", "/settings/webhooks/0", "/webhook_secret/0",
                 f"{base}/events/00000000-0000-4000-8000-999999999999", "/settings/webhooks/abc"):
        results = {name: s.get(path) for name, s in sessions.items()}
        compare(f"GET {path}", results, normalize)
        same(f"  GET {path}: flash", flash_text(sessions["rails"]), flash_text(sessions["rust"]))


def referer(session, path):
    return {"Referer": session.base + path}


def api_writes(sessions, ids):
    for session in sessions.values():
        session.get("/settings/api")
    write("POST /settings/api (rotate)", sessions, ids,
          lambda s: s.form("POST", "/settings/api", [], referer(s, "/settings/api")))
    write("POST /settings/api (rotate, no referer)", sessions, ids, lambda s: s.form("POST", "/settings/api", []))
    # Four tries a minute per user: right, wrong, missing, wrong, then "too many attempts".
    for label, fields in [("right password", [("password", PASSWORD)]), ("wrong password", [("password", "nope")]),
                          ("no password", []), ("wrong again", [("password", "x")]),
                          ("over the limit", [("password", PASSWORD)])]:
        write(f"POST /settings/reveal_access_token ({label})", sessions, ids,
              lambda s, f=fields: s.form("POST", "/settings/reveal_access_token", f, TURBO_STREAM), flash=False)
    # Test mode: the testing account's API page and the test mode modal.
    for session in sessions.values():
        session.form("POST", "/testing_account", [])
    pages("test mode", sessions, ["/settings/api", "/testing_api_settings", ("/testing_api_settings", FRAME),
                                  "/settings/webhooks"])
    testing = int(psql(f"SELECT linked_account_id FROM account_linked_accounts WHERE account_id = {ids['a']} "
                       "AND account_type = 'testing' ORDER BY id LIMIT 1"))
    testing_user = int(psql(f"SELECT id FROM users WHERE account_id = {testing} ORDER BY id LIMIT 1"))
    testing_ids = {"a": testing, "u": testing_user}
    reset_account(testing_user, testing)
    write("POST /settings/webhooks from the test mode modal", sessions, testing_ids,
          lambda s: s.form("POST", "/settings/webhooks", [("webhook_url[url]", "https://example.com/test")]))
    create_webhook(sessions["rails"], "https://example.com/test")
    pages("test mode with a webhook", sessions, [("/testing_api_settings", FRAME), "/settings/webhooks"])
    hook = webhook_id_of(testing)
    write("PUT /settings/webhooks/:id from the test mode modal", sessions, testing_ids,
          lambda s: s.form("PUT", f"/settings/webhooks/{hook}", [("webhook_url[url]", "https://example.com/t2")]))
    reset_account(testing_user, testing)
    for session in sessions.values():
        session.form("DELETE", "/testing_account", [])
        flash_text(session)
    results = {name: s.get("/testing_api_settings") for name, s in sessions.items()}
    compare("GET /testing_api_settings outside test mode", results, normalize)
    same("  GET /testing_api_settings outside test mode: flash", flash_text(sessions["rails"]),
         flash_text(sessions["rust"]))


def captured_hooks(capture, secret_of, count=1):
    """The requests a webhook capture server received, with the signature checked."""
    out = []
    for request in capture.take(count):
        body = request["body"].decode()
        headers = request["headers"]
        signature = headers.get("x-docuseal-signature", "")
        ts, _, digest = signature.partition(".")
        expected = hmac.new(secret_of().encode(), f"{ts}.{body}".encode(), hashlib.sha256).hexdigest()
        valid = bool(ts) and expected == digest
        parsed = json.loads(body)
        parsed["timestamp"] = "TIME" if parsed.get("timestamp") else parsed.get("timestamp")
        out.append({
            "path": request["path"], "content_type": headers.get("content-type"),
            "user_agent": headers.get("user-agent"), "x_token": headers.get("x-token"),
            "signature": "valid" if valid else signature,
            # Signed file URLs expire a fixed time after the payload is built, so they differ by the
            # seconds between the two runs (as `builder.scrub_hooks` does for webhooks.py).
            "body": json.loads(builder.FILE_URL.sub("/file/SIGNED/", normalize(json.dumps(parsed)))),
        })
    return out


def webhook_writes(sessions, ids, account_id, other_account_id, template_id, submission_id, submitter_id):
    reset_account(ids["u"], account_id)
    capture = Capture(HOOK_PORT)
    hook_url = f"http://{HOOK_HOST}:{HOOK_PORT}/hook?x=1"
    write("POST /settings/webhooks", sessions, ids,
          lambda s: s.form("POST", "/settings/webhooks", [("webhook_url[url]", hook_url),
                                                          ("webhook_url[events][]", "form.completed"),
                                                          ("webhook_url[events][]", "template.<b>")]))
    write("POST /settings/webhooks without events", sessions, ids,
          lambda s: s.form("POST", "/settings/webhooks", [("webhook_url[url]", "https://example.com/a")]))
    write("POST /settings/webhooks with a blank URL", sessions, ids,
          lambda s: s.form("POST", "/settings/webhooks", [("webhook_url[url]", " ")], referer(s, "/settings/api")))
    write("POST /settings/webhooks without webhook_url", sessions, ids,
          lambda s: s.form("POST", "/settings/webhooks", [("x", "1")]), body="status", flash=False, content_type=False)
    create_webhook(sessions["rails"], hook_url, ["form.completed", "submission.archived", "template.created"])
    hook = webhook_id_of(account_id)
    base = f"/settings/webhooks/{hook}"
    write("PUT /settings/webhooks/:id", sessions, ids,
          lambda s: s.form("PUT", base, [("webhook_url[url]", hook_url + "&y=<2>")], referer(s, base)))
    write("PATCH /settings/webhooks/:id with the same URL", sessions, ids,
          lambda s: s.form("PATCH", base, [("webhook_url[url]", hook_url)]))
    write("PUT /settings/webhooks/:id without a URL", sessions, ids,
          lambda s: s.form("PUT", base, [("webhook_url[other]", "1")]))
    write("PUT /settings/webhooks/:id with a blank URL", sessions, ids,
          lambda s: s.form("PUT", base, [("webhook_url[url]", "")]))
    write("DELETE /settings/webhooks/:id", sessions, ids, lambda s: s.form("DELETE", base, []))
    for label, fields in [("key and value", [("webhook_url[secret][key]", "X-Token"),
                                             ("webhook_url[secret][value]", "tok <&> \"1\"")]),
                          ("invalid key", [("webhook_url[secret][key]", "X Token"), ("webhook_url[secret][value]", "v")]),
                          ("blank value", [("webhook_url[secret][key]", "X-Token"), ("webhook_url[secret][value]", "")]),
                          ("blank key", [("webhook_url[secret][key]", " "), ("webhook_url[secret][value]", "v")]),
                          ("no key", [("webhook_url[secret][value]", "v")]),
                          ("no secret", [("webhook_url[other]", "1")])]:
        write(f"PATCH /webhook_secret/:id ({label})", sessions, ids,
              lambda s, f=fields: s.form("PATCH", f"/webhook_secret/{hook}", f, referer(s, base)))
    write("PATCH /webhook_secret/:id without webhook_url", sessions, ids,
          lambda s: s.form("PATCH", f"/webhook_secret/{hook}", [("x", "1")]), body="status", flash=False,
          content_type=False)
    for label, fields in [("on and off", [("webhook_url[events][form.viewed]", "1"),
                                          ("webhook_url[events][form.completed]", "0")]),
                          ("already on", [("webhook_url[events][form.completed]", "1")]),
                          ("unknown event", [("webhook_url[events][custom.event]", "1"),
                                             ("webhook_url[events][template.created]", "2")])]:
        write(f"PUT /webhook_preferences/:id ({label})", sessions, ids,
              lambda s, f=fields: s.form("PUT", f"/webhook_preferences/{hook}", f), flash=False)
    write("PUT /webhook_preferences/:id without events", sessions, ids,
          lambda s: s.form("PUT", f"/webhook_preferences/{hook}", [("webhook_url[other]", "1")]),
          body="status", flash=False, content_type=False)

    # The test webhook, with the secret header.
    sessions["rails"].form("PATCH", f"/webhook_secret/{hook}", [("webhook_url[secret][key]", "X-Token"),
                                                                ("webhook_url[secret][value]", "tok")])
    flash_text(sessions["rails"])

    def hmac_secret():
        return decrypt(psql(f"SELECT hmac_secret FROM webhook_urls WHERE id = {hook}"))

    write("POST /settings/webhooks/:id/resend (test webhook)", sessions, ids,
          lambda s: s.form("POST", f"{base}/resend", [], referer(s, base)),
          after=lambda name: captured_hooks(capture, hmac_secret))
    other_sessions = {"rails": Session(RAILS, OTHER_EMAIL, PASSWORD), "rust": Session(RUST, OTHER_EMAIL, PASSWORD)}
    create_webhook(other_sessions["rails"], "https://example.com/other")
    other = webhook_id_of(other_account_id)
    write("POST /settings/webhooks/:id/resend without a completed party", other_sessions,
          {"a": other_account_id, "u": int(psql(f"SELECT id FROM users WHERE email = {quote(OTHER_EMAIL)}"))},
          lambda s: s.form("POST", f"/settings/webhooks/{other}/resend", []))
    for path in (f"/settings/webhooks/{other}", f"/webhook_secret/{other}", f"/webhook_preferences/{other}"):
        write(f"PUT {path} of another account", sessions, ids,
              lambda s, p=path: s.form("PUT", p, [("webhook_url[url]", "https://evil.example.com"),
                                                  ("webhook_url[events][x]", "1")]))
    write("DELETE /settings/webhooks/0", sessions, ids, lambda s: s.form("DELETE", "/settings/webhooks/0", []),
          body="status", flash=False)

    # Resending events, and the refresh streams.
    uuids = add_events(hook, account_id, submission_id, submitter_id, template_id)
    for index in (4, 5, 0, 2):
        uuid = uuids[index]
        event = f"{base}/events/{uuid}"
        last = psql(f"SELECT max(a.id) FROM webhook_attempts a JOIN webhook_events e ON e.id = a.webhook_event_id "
                    f"WHERE e.uuid = '{uuid}'")
        write(f"POST events/:uuid/resend ({uuid[-1]})", sessions, ids,
              lambda s, e=event: s.form("POST", f"{e}/resend", [("button_id", "button-1")], TURBO_STREAM),
              flash=False, after=lambda name: (captured_hooks(capture, hmac_secret), time.sleep(1))[0])
        write(f"POST events/:uuid/refresh, no new attempt ({uuid[-1]})", sessions, ids,
              lambda s, e=event, l=last: s.form("POST", f"{e}/refresh", [("last_attempt_id", l or "")], TURBO_STREAM),
              flash=False)
        write(f"POST events/:uuid/refresh, a new attempt ({uuid[-1]})", sessions, ids,
              lambda s, e=event: s.form("POST", f"{e}/refresh", [("last_attempt_id", "1")], TURBO_STREAM),
              flash=False)
    write("POST events/:uuid/resend of a missing event", sessions, ids,
          lambda s: s.form("POST", f"{base}/events/00000000-0000-4000-8000-999999999999/resend", []),
          body="status", flash=False)
    capture.server.shutdown()


def mail_messages(subject):
    deadline = time.time() + 15
    found = []
    while time.time() < deadline:
        listing = urllib.request.urlopen(MAILPIT + "/api/v1/messages?limit=200").read()
        found = [m for m in json.loads(listing)["messages"] if m["Subject"] == subject]
        if found:
            break
        time.sleep(0.5)
    time.sleep(0.5)
    out = []
    for summary in found:
        message = json.loads(urllib.request.urlopen(f"{MAILPIT}/api/v1/message/{summary['ID']}").read())
        out.append({"from": message["From"], "to": message["To"], "subject": message["Subject"],
                    "html": re.sub(r"\s+", " ", message["HTML"]).strip(), "text": message["Text"].strip()})
        request = urllib.request.Request(MAILPIT + "/api/v1/messages", method="DELETE",
                                         data=json.dumps({"IDs": [summary["ID"]]}).encode(),
                                         headers={"Content-Type": "application/json"})
        urllib.request.urlopen(request)
    return out


def email_writes(sessions, ids):
    subject = "SMTP has been configured"
    mail_messages(subject)
    config = [("encrypted_config[value][host]", "localhost"), ("encrypted_config[value][port]", "1025"),
              ("encrypted_config[value][username]", ""), ("encrypted_config[value][password]", ""),
              ("encrypted_config[value][domain]", "example.com"),
              ("encrypted_config[value][authentication]", "login"),
              ("encrypted_config[value][security]", "noverify"),
              ("encrypted_config[value][from_email]", "smtp-parity@example.com")]
    write("POST /settings/email", sessions, ids, lambda s: s.form("POST", "/settings/email", config),
          after=lambda name: mail_messages(subject))
    write("POST /settings/email without from_email", sessions, ids,
          lambda s: s.form("POST", "/settings/email", config[:-1]), after=lambda name: mail_messages(subject))
    write("POST /settings/email without encrypted_config", sessions, ids,
          lambda s: s.form("POST", "/settings/email", [("x", "1")]))
    write("POST /settings/email without value", sessions, ids,
          lambda s: s.form("POST", "/settings/email", [("encrypted_config[other]", "1")]))
    write("POST /settings/email with a string", sessions, ids,
          lambda s: s.form("POST", "/settings/email", [("encrypted_config", "x")]))
    sessions["rails"].form("POST", "/settings/email", config[:3] + [("encrypted_config[value][password]", "pw")]
                           + config[4:])
    flash_text(sessions["rails"])
    mail_messages(subject)
    pages("saved SMTP settings", sessions, ["/settings/email"])
    write("POST /settings/email (same settings)", sessions, ids,
          lambda s: s.form("POST", "/settings/email", config[:3] + [("encrypted_config[value][password]", "pw")]
                           + config[4:]), after=lambda name: mail_messages(subject))
    write("DELETE /settings/email/:id", sessions, ids, lambda s: s.form("DELETE", "/settings/email/1", []))
    psql(f"DELETE FROM encrypted_configs WHERE account_id = {ids['a']} AND key = 'action_mailer_smtp'")
    write("DELETE /settings/email/:id without settings", sessions, ids,
          lambda s: s.form("DELETE", "/settings/email/1", []))


def storage_writes(sessions, ids):
    disk = [("encrypted_config[selected]", "disk"), ("encrypted_config[value][service]", "disk")]
    aws = [("encrypted_config[selected]", "aws_s3"), ("encrypted_config[value][service]", "aws_s3"),
           ("encrypted_config[value][configs][access_key_id]", "AKIAPARITY"),
           ("encrypted_config[value][configs][secret_access_key]", "secret <&>"),
           ("encrypted_config[value][configs][region]", "eu-central-1"),
           ("encrypted_config[value][configs][bucket]", "parity-bucket"),
           ("encrypted_config[value][configs][endpoint]", "")]
    azure = [("encrypted_config[value][service]", "azure"),
             ("encrypted_config[value][configs][storage_account_name]", "parity"),
             ("encrypted_config[value][configs][container]", "files"),
             ("encrypted_config[value][configs][storage_access_key]", "a2V5")]
    google = [("encrypted_config[value][service]", "google"),
              ("encrypted_config[value][configs][project]", "parity"),
              ("encrypted_config[value][configs][bucket]", "files"),
              ("encrypted_config[value][configs][credentials]", "")]
    try:
        write("POST /settings/storage (disk)", sessions, ids, lambda s: s.form("POST", "/settings/storage", disk))
        for label, fields in (("AWS", aws), ("Azure", azure), ("GCP without credentials", google)):
            write(f"POST /settings/storage ({label})", sessions, ids,
                  lambda s, f=fields: s.form("POST", "/settings/storage", f),
                  # Rails then stores new files there: back to disk.
                  after=lambda name: sessions["rails"].form("POST", "/settings/storage", disk) and None)
        write("POST /settings/storage without encrypted_config", sessions, ids,
              lambda s: s.form("POST", "/settings/storage", [("x", "1")]), body="status", flash=False,
              content_type=False)
        write("POST /settings/storage without value", sessions, ids,
              lambda s: s.form("POST", "/settings/storage", [("encrypted_config[selected]", "disk")]), body="status",
              flash=False, content_type=False)
        # The `after` hooks above saved disk again in the Rails session; read that flash.
        flash_text(sessions["rails"])
        sessions["rust"].form("POST", "/settings/storage", aws)
        flash_text(sessions["rust"])
        pages("saved storage settings (AWS)", sessions, ["/settings/storage"])
        sessions["rust"].form("POST", "/settings/storage", azure)
        flash_text(sessions["rust"])
        pages("saved storage settings (Azure)", sessions, ["/settings/storage"])
        sessions["rust"].form("POST", "/settings/storage", google[:-1] + [
            ("encrypted_config[value][configs][credentials]", '{"type": "service_account"}')])
        flash_text(sessions["rust"])
        pages("saved storage settings (GCP)", sessions, ["/settings/storage"])
    finally:
        sessions["rails"].form("POST", "/settings/storage", disk)
        flash_text(sessions["rails"])
        psql(f"DELETE FROM encrypted_configs WHERE account_id = {ids['a']} AND key = 'active_storage'")


def reindex_writes(sessions, ids, template_id):
    def entry():
        time.sleep(3)
        return psql_json("SELECT row_to_json(e) FROM (SELECT tsvector, ngram FROM search_entries "
                         f"WHERE record_type = 'Template' AND record_id = {template_id}) e")

    write("POST /settings/search_entries_reindex", sessions, ids,
          lambda s: s.form("POST", "/settings/search_entries_reindex", [], referer(s, "/settings/account?reindex=true")),
          setup=lambda: psql(f"DELETE FROM search_entries WHERE record_type = 'Template' AND record_id = {template_id}"),
          after=lambda name: entry())
    write("POST /settings/search_entries_reindex (no referer)", sessions, ids,
          lambda s: s.form("POST", "/settings/search_entries_reindex", []))


def timestamp_writes(sessions, ids):
    port = HOOK_PORT + 1
    capture = Capture(port)

    def received(name):
        out = []
        for request in capture.take(1, timeout=5):
            out.append({"path": request["path"], "content_type": request["headers"].get("content-type"),
                        "authorization": request["headers"].get("authorization"),
                        "body": base64.b64encode(request["body"]).decode()})
        return out

    url = f"http://user:p%40ss@{HOOK_HOST}:{port}/tsa/path?query=1"
    try:
        write("POST /timestamp_server", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[value]", url)],
                               referer(s, "/settings/esign")), after=received)
        write("POST /timestamp_server without credentials or a path", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[value]", f"http://{HOOK_HOST}:{port}")]),
              after=received)
        capture.status, capture.body = 500, b"no"
        write("POST /timestamp_server (500)", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[value]", url)]), after=received)
        capture.status, capture.body = 200, b""
        write("POST /timestamp_server (empty body)", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[value]", url)]), after=received)
        capture.status, capture.body = 200, b"ok"
        sessions["rails"].form("POST", "/timestamp_server", [("encrypted_config[value]", url)])
        flash_text(sessions["rails"])
        capture.take(1, timeout=5)
        write("POST /timestamp_server (blank removes it)", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[value]", "")]))
        write("POST /timestamp_server without a value (tests the saved URL)", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("encrypted_config[other]", "1")]), after=received)
        write("POST /timestamp_server without encrypted_config", sessions, ids,
              lambda s: s.form("POST", "/timestamp_server", [("x", "1")]), body="status", flash=False,
              content_type=False)
    finally:
        capture.server.shutdown()
        psql(f"DELETE FROM encrypted_configs WHERE account_id = {ids['a']} AND key = 'timestamp_server_url'")


def signed_pdf(directory):
    """A one-page PDF with an `adbe.pkcs7.detached` signature by a self-signed certificate."""
    def run(*args):
        subprocess.run(["openssl", *args], cwd=directory, check=True, capture_output=True)

    run("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "cert.pem", "-days", "400",
        "-subj", "/CN=Parity Signer")
    contents = b"0" * 8192 * 2
    placeholder = b"[0 0000000000 0000000000 0000000000]"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>",
        b"<< /Type /Annot /Subtype /Widget /FT /Sig /Rect [0 0 0 0] /T (Signature1) /F 132 /P 3 0 R /V 5 0 R >>",
        b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /Reason (Parity <check>) "
        b"/M (D:20261115100000+01'00') /ByteRange " + placeholder + b" /Contents <" + contents + b"> >>",
    ]
    out = b"%PDF-1.7\n"
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    start = out.index(b"/Contents <") + len(b"/Contents ")
    end = start + len(contents) + 2
    byte_range = f"[0 {start:010d} {end:010d} {len(out) - end:010d}]".encode()
    out = out.replace(placeholder, byte_range)
    Path(directory, "data.bin").write_bytes(out[:start] + out[end:])
    run("cms", "-sign", "-binary", "-in", "data.bin", "-signer", "cert.pem", "-inkey", "key.pem", "-md", "sha256",
        "-outform", "DER", "-out", "sig.der")
    signature = Path(directory, "sig.der").read_bytes().hex().encode()
    return out[:start + 1] + signature + contents[len(signature):] + out[end - 1:]


def verify_writes(sessions):
    pdf = (Path(__file__).resolve().parents[3] / "spec/fixtures/sample-document.pdf").read_bytes()
    with tempfile.TemporaryDirectory() as directory:
        signed = signed_pdf(directory)
    tampered = bytearray(signed)
    tampered[signed.index(b"/MediaBox") + 12] ^= 1
    cases = [
        ("unsigned", [("files[]", "sample.pdf", "application/pdf", pdf)]),
        ("signed", [("files[]", "signed <1>.pdf", "application/pdf", signed)]),
        ("signed and unsigned", [("files[]", "a.pdf", "application/pdf", signed),
                                 ("files[]", "b.pdf", "application/pdf", pdf)]),
        ("tampered", [("files[]", "tampered.pdf", "application/pdf", bytes(tampered))]),
        ("with appended data", [("files[]", "appended.pdf", "application/pdf", signed + b"\nunsigned")]),
        ("not a PDF", [("files[]", "a.pdf", "application/pdf", pdf), ("files[]", "x.txt", "text/plain", b"nope")]),
    ]
    account = psql(f"SELECT account_id FROM users WHERE email = {quote(EMAIL)}")
    for locale, timezone in (("en-US", "UTC"), ("de-DE", "Berlin")):
        psql(f"UPDATE accounts SET locale = '{locale}', timezone = '{timezone}' WHERE id = {account}")
        for label, files in cases:
            results = {}
            for name, session in sessions.items():
                body, content_type = multipart([("authenticity_token", session.csrf)], files)
                results[name] = session.send("POST", "/verify_pdf_signature", body, content_type, TURBO_STREAM)
            compare(f"POST /verify_pdf_signature ({label}, {locale})", results, normalize)
    psql(f"UPDATE accounts SET locale = 'en-US', timezone = 'UTC' WHERE id = {account}")
    results = {}
    for name, session in sessions.items():
        body, content_type = multipart([("authenticity_token", session.csrf)], [])
        results[name] = session.send("POST", "/verify_pdf_signature", body, content_type, TURBO_STREAM)
    compare("POST /verify_pdf_signature without files", results, None, content_type=False)


if __name__ == "__main__" and len(sys.argv) > 1 and sys.argv[1] == "dump":
    uid, aid = seed_user(EMAIL, "Parity Integrations")
    seed_records(aid, uid)
    s = Session(RAILS, EMAIL, PASSWORD)
    dump(s, sys.argv[2:])
    sys.exit(0)
elif __name__ == "__main__":
    main()
