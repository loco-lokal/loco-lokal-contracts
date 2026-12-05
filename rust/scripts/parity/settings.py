#!/usr/bin/env python3
"""Compares the account and personal settings of the Rails reference app and the Rust
server.

    rust/scripts/parity/settings.py

Seeds over SQL (no `rails runner`): an account of its own with a user whose password is
known, and another account with a user, for the authorization checks. Signed in as that
user on each backend, the script compares:

1. the pages: `/settings`, `/settings/account` (with `?reindex=true` and `?tour=true`),
   `/settings/personalization` (also with the first account's email templates as the
   fallback), `/settings/notifications`, `/settings/esign` and its upload modal,
   `/user_signature/edit` and `/user_initials/edit` (as pages and in a Turbo frame), with
   no configs, with configs set, in German with a Rails time zone and with an IANA one;
   signed out;
2. writes, each run on Rails, then the database is put back and the same request runs on
   the Rust server: `PATCH /settings/account` (the app URL cases, the locale of the
   notice), `DELETE /settings/account`, `POST`/`DELETE /account_configs`,
   `POST /account_custom_fields`, `POST /user_configs`, `DELETE /encrypted_user_configs/:id`,
   `POST /settings/personalization`, `POST /settings/notifications`, `POST`/`PUT`/`DELETE
   /settings/esign` (PKCS#12 uploads: good, wrong password, not PKCS#12, legacy RC2,
   without a password, duplicate names) and `PUT`/`DELETE /user_signature` and
   `/user_initials`. The responses (status, redirect, body), the flash, and the stored
   rows (encrypted configs decrypted, attachments and blobs) are compared;
3. the Hotwire Native pages answer 422 on the Rust server.

The rows the script creates are removed at the end. Needs `openssl` for the certificates.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

import ar_encryption
import builder
from builder import RAILS, RUST, Session, compare, location, psql, psql_json, quote, report, same
from uploads import multipart

SECRET_KEY_BASE = os.environ.get(
    "SECRET_KEY_BASE",
    "rust-dev-secret-key-base-not-for-production-use-0123456789abcdef0123456789abcdef",
)
EMAIL = "parity-settings@example.com"
OTHER_EMAIL = "parity-settings-other@example.com"
PASSWORD = "parity-settings-password"
# Devise's bcrypt of PASSWORD (cost 10, `$2a$`), so the seed needs no Ruby.
PASSWORD_HASH = "$2a$10$v7HdqV1eJDpvKA28Y1x9WOLuDd0njsNnPXxo9crVeL3Lj8I39ZooS"
KEY = ar_encryption.key_from_secret_key_base(SECRET_KEY_BASE)
TIME = re.compile(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d(:\d\d)?)?")
TURBO_STREAM = {"Accept": "text/vnd.turbo-stream.html, text/html, application/xhtml+xml"}
CERT_FORM = "esign_settings_controller_cert_form_record"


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
        f"updated_at, uuid) VALUES ('Set', 'Tings', {quote(email)}, 'admin', {quote(PASSWORD_HASH)}, {account_id}, "
        "now() - interval '1 year', now(), gen_random_uuid()) RETURNING id").splitlines()[0])
    return user_id, account_id


def reset_account(user_id, account_id):
    psql(f"UPDATE accounts SET name = 'Parity Settings', timezone = 'UTC', locale = 'en-US', archived_at = NULL "
         f"WHERE id = {account_id}")
    for table in ("account_configs", "encrypted_configs"):
        psql(f"DELETE FROM {table} WHERE account_id = {account_id}")
    for table in ("user_configs", "encrypted_user_configs"):
        psql(f"DELETE FROM {table} WHERE user_id = {user_id}")
    psql(f"DELETE FROM active_storage_attachments WHERE record_type = 'User' AND record_id = {user_id}")


# -- state ----------------------------------------------------------------------------------

TABLES = {
    "account_configs": "account_id = {a}",
    "encrypted_configs": "account_id = {a}",
    "user_configs": "user_id = {u}",
    "encrypted_user_configs": "user_id = {u}",
    "active_storage_attachments": "record_type = 'User' AND record_id = {u}",
}


def raw_state(ids):
    parts = [f"'{t}', COALESCE((SELECT json_agg(t) FROM {t} t WHERE {w.format(**ids)}), '[]')" for t, w in TABLES.items()]
    parts.append(f"'accounts', (SELECT json_agg(t) FROM accounts t WHERE id = {ids['a']})")
    parts.append(f"'users', (SELECT json_agg(t) FROM users t WHERE id = {ids['u']})")
    parts.append("'max_blob', (SELECT COALESCE(max(id), 0) FROM active_storage_blobs)")
    parts.append("'first_configs', COALESCE((SELECT json_agg(t) FROM account_configs t "
                 "WHERE account_id = (SELECT min(id) FROM accounts)), '[]')")
    return psql_json(f"SELECT json_build_object({', '.join(parts)})")


def restore(ids, raw):
    statements = []
    for table, where in TABLES.items():
        statements.append(f"DELETE FROM {table} WHERE {where.format(**ids)}")
        statements.append(f"INSERT INTO {table} SELECT * FROM json_populate_recordset(NULL::{table}, "
                          f"{quote(json.dumps(raw[table]))})")
    for table in ("accounts", "users"):
        cols = psql(f"SELECT string_agg(quote_ident(column_name), ',') FROM information_schema.columns "
                    f"WHERE table_name = '{table}' AND column_name <> 'id'")
        statements.append(f"UPDATE {table} t SET ({cols}) = (SELECT {cols} FROM json_populate_record(NULL::{table}, "
                          f"{quote(json.dumps(raw[table][0]))})) WHERE t.id = {raw[table][0]['id']}")
    first = psql("SELECT min(id) FROM accounts")
    statements.append(f"DELETE FROM account_configs WHERE account_id = {first}")
    statements.append("INSERT INTO account_configs SELECT * FROM json_populate_recordset(NULL::account_configs, "
                      f"{quote(json.dumps(raw['first_configs']))})")
    statements.append("DELETE FROM active_storage_blobs b WHERE b.id > " + str(raw["max_blob"]) +
                      " AND NOT EXISTS (SELECT 1 FROM active_storage_attachments a WHERE a.blob_id = b.id)")
    psql("; ".join(statements))


def decrypt(value):
    try:
        return json.loads(ar_encryption.decrypt(value, KEY))
    except Exception as err:  # noqa: BLE001
        return f"<undecryptable: {err}>"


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

    attachments = psql_json(
        "SELECT COALESCE(json_agg(t ORDER BY t.id), '[]') FROM (SELECT a.id, a.uuid, a.name, b.filename, "
        "b.content_type, b.byte_size, b.checksum, b.metadata, b.service_name FROM active_storage_attachments a "
        f"JOIN active_storage_blobs b ON b.id = a.blob_id WHERE a.record_type = 'User' AND a.record_id = {ids['u']}) t")
    uuids = {a["uuid"]: f"<attachment {i}>" for i, a in enumerate(attachments)}

    def value(text):
        parsed = json.loads(text)
        return uuids.get(parsed, parsed) if isinstance(parsed, str) else parsed

    account = raw["accounts"][0]
    user = raw["users"][0]
    prev_account = before["accounts"][0] if before else account
    prev_user = before["users"][0] if before else user
    return {
        "account": {
            "name": account["name"], "timezone": account["timezone"], "locale": account["locale"],
            "archived": account["archived_at"] is not None,
            "updated_at": "same" if account["updated_at"] == prev_account["updated_at"] else "changed",
        },
        "user": {
            "email": user["email"], "locked": user["locked_at"] is not None, "archived": user["archived_at"] is not None,
            "updated_at": "same" if user["updated_at"] == prev_user["updated_at"] else "changed",
        },
        "account_configs": sorted(
            ({"key": r["key"], "value": r["value"], "value_json": json.loads(r["value"]),
              **times("account_configs", r)} for r in raw["account_configs"]), key=lambda r: r["key"]),
        "first_account_configs": sorted(
            ({"key": r["key"], "value": r["value"]} for r in raw["first_configs"]), key=lambda r: r["key"]),
        "user_configs": sorted(
            ({"key": r["key"], "value": value(r["value"]), **times("user_configs", r)} for r in raw["user_configs"]),
            key=lambda r: r["key"]),
        "encrypted_configs": sorted(
            ({"key": r["key"], "value": decrypt(r["value"]), **times("encrypted_configs", r)}
             for r in raw["encrypted_configs"]), key=lambda r: r["key"]),
        "encrypted_user_configs": sorted(r["key"] for r in raw["encrypted_user_configs"]),
        "attachments": [{k: v for k, v in a.items() if k not in ("id", "uuid")} for a in attachments],
    }


# -- comparisons ----------------------------------------------------------------------------

def normalize(text):
    return builder.normalize(text)


def flash_text(session):
    _, body, _ = session.get("/settings")
    match = re.search(r'<flash-message.*?</flash-message>', body, re.S)
    if not match:
        return None
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(0))).strip()


def body_of(kind):
    if kind == "status":
        return None
    if kind == "json":
        return lambda text: json.dumps(json.loads(text), indent=1, ensure_ascii=False) if text.strip() else text
    return normalize


def write(label, sessions, ids, action, body="page", flash=True, content_type=True, setup=None):
    """Runs `action(session)` on Rails, puts the database back, runs it on Rust; compares
    the responses, the flash and the stored rows."""
    before = raw_state(ids)
    results, rows, flashes = {}, {}, {}
    for name, session in sessions.items():
        restore(ids, before)
        if setup:
            setup()
            start = raw_state(ids)
        else:
            start = before
        results[name] = action(session)
        rows[name] = state(ids, start)
        if flash:
            flashes[name] = flash_text(session)
    restore(ids, before)
    compare(label, results, body_of(body), content_type=content_type)
    same(f"  {label}: stored rows", rows["rails"], rows["rust"])
    if flash:
        same(f"  {label}: flash", flashes["rails"], flashes["rust"])


def pages(label, sessions, paths):
    for path in paths:
        headers = None
        if isinstance(path, tuple):
            path, headers = path
        results = {name: s.get(path, headers) for name, s in sessions.items()}
        compare(f"{label}: GET {path}{' (frame)' if headers else ''}", results, normalize)


def png(width=4, height=2):
    raw = b"".join(b"\x00" + b"\x00\x00\x00\xff" * width for _ in range(height))

    def chunk(kind, data):
        return (len(data).to_bytes(4, "big") + kind + data +
                (zlib.crc32(kind + data) & 0xffffffff).to_bytes(4, "big"))

    header = width.to_bytes(4, "big") + height.to_bytes(4, "big") + bytes([8, 6, 0, 0, 0])
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw)) +
            chunk(b"IEND", b""))


def certificates(directory):
    """PKCS#12 files: with a password, without one, legacy (RC2/3DES), with trailing bytes,
    truncated (`PKCS12_parse: parse error`) and text (`invalid null pkcs12 pointer`)."""
    def run(*args):
        subprocess.run(["openssl", *args], cwd=directory, check=True, capture_output=True)

    run("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "cert.pem",
        "-days", "400", "-subj", "/CN=Parity Settings")
    run("pkcs12", "-export", "-inkey", "key.pem", "-in", "cert.pem", "-out", "good.p12", "-passout", "pass:secret")
    run("pkcs12", "-export", "-inkey", "key.pem", "-in", "cert.pem", "-out", "nopass.p12", "-passout", "pass:")
    run("pkcs12", "-export", "-legacy", "-inkey", "key.pem", "-in", "cert.pem", "-out", "legacy.p12",
        "-passout", "pass:secret")
    files = {name: (Path(directory) / f"{name}.p12").read_bytes() for name in ("good", "nopass", "legacy")}
    files["text"] = b"not a certificate " * 20
    files["truncated"] = files["good"][:1000]
    files["trailing"] = files["good"] + b"\0\0"
    return files


def upload_cert(session, name, password, data, filename="cert.p12"):
    fields = [("authenticity_token", session.csrf)]
    if name is not None:
        fields.append((f"{CERT_FORM}[name]", name))
    if password is not None:
        fields.append((f"{CERT_FORM}[password]", password))
    files = [] if data is None else [(f"{CERT_FORM}[file]", filename, "application/x-pkcs12", data)]
    body, content_type = multipart(fields, files)
    return session.send("POST", "/settings/esign", body, content_type, TURBO_STREAM)


def upload_image(session, path, data, filename="signature.png", mime="image/png", method="put"):
    fields = [("authenticity_token", session.csrf), ("_method", method)]
    files = [] if data is None else [("file", filename, mime, data)]
    body, content_type = multipart(fields, files)
    response = session.send("POST", path, body, content_type)
    time.sleep(1.5)  # ActiveStorage::AnalyzeJob
    return response


def set_config(account_id, key, value):
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key = {quote(key)}")
    psql("INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({account_id}, {quote(key)}, {quote(json.dumps(value))}, now(), now())")


def set_user_config(user_id, key, value):
    psql(f"DELETE FROM user_configs WHERE user_id = {user_id} AND key = {quote(key)}")
    psql("INSERT INTO user_configs (user_id, key, value, created_at, updated_at) VALUES "
         f"({user_id}, {quote(key)}, {quote(json.dumps(value))}, now(), now())")


# -- checks ---------------------------------------------------------------------------------

PAGES = [
    "/settings", "/settings/account", "/settings/account?reindex=true", "/settings/account?tour=true",
    "/settings/personalization", "/settings/notifications", "/settings/esign", "/settings/esign/new",
    ("/settings/esign/new", {"Turbo-Frame": "modal"}), "/user_signature/edit", "/user_initials/edit",
    ("/user_signature/edit", {"Turbo-Frame": "modal"}), ("/user_initials/edit", {"Turbo-Frame": "modal"}),
]


def configure(ids, sessions):
    a, u = ids["a"], ids["u"]
    for key, value in [
        ("force_mfa", True), ("allow_typed_signature", False), ("allow_to_delegate", True),
        ("download_links_expire", False), ("with_file_links", True),
        ("document_filename_format", "{document.name} - {submission.status}"),
        ("esigning_preference", "multiple"), ("flatten_result_pdf", False), ("form_with_confetti", True),
        ("bcc_emails", "bcc@example.com, other@example.com"),
        ("submitter_reminders", {"first_duration": "two_days", "second_duration": "", "third_duration": "seven_days"}),
        ("submitter_invitation_email", {"subject": "Sign <{template.name}>", "body": "Hi & \"welcome\"\n{submitter.link}"}),
        ("submitter_documents_copy_email", {"subject": "Copy", "body": "Here", "attach_audit_log": False,
                                            "bcc_recipients": True, "enabled": False}),
        ("form_completed_message", {"title": "Done <b>", "body": "Line 1\nLine 2"}),
        ("form_completed_button", {"title": "Back", "url": "https://example.com/back"}),
        ("policy_links", "[Privacy](https://example.com/privacy)"),
    ]:
        set_config(a, key, value)
    set_user_config(u, "receive_completed_email", False)
    set_user_config(u, "show_app_tour", False)
    # The timestamp server URL, stored through Rails (its controller is not part of this check).
    sessions["rails"].form("POST", "/timestamp_server", [("encrypted_config[value]", "http://tsa.example.com/")])
    flash_text(sessions["rails"])


def main():
    user_id, account_id = seed_user(EMAIL, "Parity Settings")
    other_user_id, other_account_id = seed_user(OTHER_EMAIL, "Parity Settings Other")
    reset_account(user_id, account_id)
    ids = {"a": account_id, "u": user_id}
    first_account = int(psql("SELECT min(id) FROM accounts"))
    sessions = {"rails": Session(RAILS, EMAIL, PASSWORD), "rust": Session(RUST, EMAIL, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}

    # 1. Pages.
    pages("signed out", signed_out, ["/settings", "/settings/account", "/settings/esign", "/user_signature/edit"])
    pages("new account", sessions, PAGES)
    configure(ids, sessions)
    pages("configured", sessions, PAGES)
    psql(f"UPDATE accounts SET locale = 'de-DE', timezone = 'Berlin' WHERE id = {account_id}")
    pages("de-DE, Berlin", sessions, PAGES[:8])
    psql(f"UPDATE accounts SET locale = 'en-GB', timezone = 'America/Boise' WHERE id = {account_id}")
    pages("en-GB, America/Boise", sessions, ["/settings/account", "/settings/esign"])
    psql(f"UPDATE accounts SET locale = 'en-US', timezone = 'UTC' WHERE id = {account_id}")
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key LIKE 'submitter_%email'")
    first_before = raw_state(ids)
    set_config(first_account, "submitter_completed_email", {"subject": "First account {template.name}", "body": "B"})
    pages("first account's email templates", sessions, ["/settings/personalization"])
    restore(ids, first_before)

    for name, session in sessions.items():
        status, body, _ = session.get("/settings/account", {"User-Agent": "Hotwire Native iOS"})
        if name == "rust":
            report(status == 422 and "not supported yet" in body, f"Hotwire Native: /settings/account answers 422 [{status}]")

    # 2. Writes.
    referer = lambda s: {"Referer": s.base + "/settings/personalization"}  # noqa: E731

    write("PATCH /settings/account without an app URL", sessions, ids,
          lambda s: s.form("PATCH", "/settings/account", [("account[name]", "Renamed"), ("account[timezone]", "Berlin"),
                                                          ("account[locale]", "en-US")]))
    write("PATCH /settings/account with an app URL", sessions, ids,
          lambda s: s.form("PATCH", "/settings/account", [("account[name]", "Renamed & Co"), ("account[locale]", "de-DE"),
                                                          ("encrypted_config[value]", "https://sign.example.com")]))
    write("PATCH /settings/account with a non-HTTP app URL", sessions, ids,
          lambda s: s.form("PATCH", "/settings/account", [("account[name]", "Renamed"),
                                                          ("encrypted_config[value]", "ftp://example.com")]))
    write("PATCH /settings/account with an unparsable app URL", sessions, ids,
          lambda s: s.form("PATCH", "/settings/account", [("account[name]", "Renamed"),
                                                          ("encrypted_config[value]", "http://exa mple.com")]),
          body="status", flash=False, content_type=False)
    write("PATCH /settings/account without account", sessions, ids,
          lambda s: s.form("PATCH", "/settings/account", [("other", "1")]), body="status", flash=False,
          content_type=False)
    write("DELETE /settings/account", sessions, ids,
          lambda s: s.form("DELETE", "/settings/account", [], TURBO_STREAM), body="status", flash=False,
          content_type=False)

    for key, value in [("force_mfa", "1"), ("force_mfa", "0"), ("allow_typed_signature", "0"),
                       ("esigning_preference", "multiple"), ("document_filename_format", "{document.name}"),
                       ("enable_mcp", "true")]:
        write(f"POST /account_configs {key}={value}", sessions, ids,
              lambda s, k=key, v=value: s.form("POST", "/account_configs",
                                               [("account_config[key]", k), ("account_config[value]", v)]))
    write("POST /account_configs (same value again)", sessions, ids,
          lambda s: s.form("POST", "/account_configs", [("account_config[key]", "force_mfa"), ("account_config[value]", "1")]),
          setup=lambda: set_config(account_id, "force_mfa", True))
    write("POST /account_configs with a key that is not allowed", sessions, ids,
          lambda s: s.form("POST", "/account_configs", [("account_config[key]", "bcc_emails"), ("account_config[value]", "x")]),
          body="status", flash=False, content_type=False)
    write("POST /account_configs without account_config", sessions, ids,
          lambda s: s.form("POST", "/account_configs", [("x", "1")]), body="status", flash=False, content_type=False)

    def config_id(account, key):
        return psql(f"SELECT id FROM account_configs WHERE account_id = {account} AND key = {quote(key)}")

    write("DELETE /account_configs/:id", sessions, ids,
          lambda s: s.form("DELETE", f"/account_configs/{config_id(account_id, 'force_mfa')}", [], referer(s)),
          setup=lambda: set_config(account_id, "force_mfa", True))
    write("DELETE /account_configs/:id with a key that is not allowed", sessions, ids,
          lambda s: s.form("DELETE", f"/account_configs/{config_id(account_id, 'bcc_emails')}", []),
          setup=lambda: set_config(account_id, "bcc_emails", "a@example.com"), body="status", flash=False,
          content_type=False)
    set_config(other_account_id, "force_mfa", True)
    write("DELETE /account_configs/:id of another account", sessions, ids,
          lambda s: s.form("DELETE", f"/account_configs/{config_id(other_account_id, 'force_mfa')}", []))
    write("DELETE /account_configs/:id missing", sessions, ids,
          lambda s: s.form("DELETE", "/account_configs/0", []), body="status", flash=False, content_type=False)

    fields_value = {"value": [
        {"uuid": "f1", "name": "Custom", "type": "text", "required": True, "default_value": "x", "unknown": 1,
         "preferences": {"font_size": 12, "nested": {"a": [1, 2]}}, "validation": {"pattern": "\\d+", "bad": 1},
         "areas": [{"x": 0.1, "y": 0.25, "w": 0.3, "h": 0.04, "page": 1}],
         "options": [{"value": "A", "uuid": "o1", "extra": True}], "title": "T <b>", "description": None},
        {"uuid": "f2", "name": "Multi", "type": "multiple", "default_value": ["A", "B"]},
    ]}
    write("POST /account_custom_fields", sessions, ids,
          lambda s: s.json("POST", "/account_custom_fields", fields_value), body="json", flash=False)
    write("POST /account_custom_fields without value", sessions, ids,
          lambda s: s.json("POST", "/account_custom_fields", {}), body="status", flash=False, content_type=False)

    for key, value in [("receive_completed_email", "0"), ("show_app_tour", "true"), ("show_app_tour", "false")]:
        write(f"POST /user_configs {key}={value}", sessions, ids,
              lambda s, k=key, v=value: s.form("POST", "/user_configs", [("user_config[key]", k), ("user_config[value]", v)]))
    write("POST /user_configs with a key that is not allowed", sessions, ids,
          lambda s: s.form("POST", "/user_configs", [("user_config[key]", "signature"), ("user_config[value]", "x")]),
          body="status", flash=False, content_type=False)

    def encrypted_user_config(user):
        return psql("INSERT INTO encrypted_user_configs (user_id, key, value, created_at, updated_at) VALUES "
                    f"({user}, 'parity', '{{}}', now(), now()) RETURNING id").splitlines()[0]

    write("DELETE /encrypted_user_configs/:id", sessions, ids,
          lambda s: s.form("DELETE", f"/encrypted_user_configs/{encrypted_user_config(user_id)}", [], referer(s)))
    other_config = encrypted_user_config(other_user_id)
    write("DELETE /encrypted_user_configs/:id of another user", sessions, ids,
          lambda s: s.form("DELETE", f"/encrypted_user_configs/{other_config}", []))
    write("DELETE /encrypted_user_configs/:id missing", sessions, ids,
          lambda s: s.form("DELETE", "/encrypted_user_configs/0", []), body="status", flash=False, content_type=False)

    personalization = [
        ("invitation email", [("account_config[key]", "submitter_invitation_email"),
                              ("account_config[value][subject]", "Please sign {template.name}"),
                              ("account_config[value][body]", "Hello\n{submitter.link}"),
                              ("account_config[value][reply_to]", "")]),
        ("completed email toggles", [("account_config[key]", "submitter_completed_email"),
                                     ("account_config[value][subject]", "Done"), ("account_config[value][body]", "B"),
                                     ("account_config[value][attach_documents]", "false"),
                                     ("account_config[value][attach_audit_log]", "true")]),
        ("button", [("account_config[key]", "form_completed_button"), ("account_config[value][title]", "Go"),
                    ("account_config[value][url]", "https://example.com")]),
        ("blank message", [("account_config[key]", "form_completed_message"), ("account_config[value][title]", ""),
                           ("account_config[value][body]", " ")]),
        ("policy links", [("account_config[key]", "policy_links"), ("account_config[value]", "[Terms](https://example.com/t)")]),
        ("blank policy links", [("account_config[key]", "policy_links"), ("account_config[value]", "")]),
        ("reminder email", [("account_config[key]", "submitter_invitation_reminder_email"),
                            ("account_config[value][subject]", "Reminder")]),
    ]
    for label, fields in personalization:
        write(f"POST /settings/personalization ({label})", sessions, ids,
              lambda s, f=fields: s.form("POST", "/settings/personalization", f, referer(s)))
    write("POST /settings/personalization (blank policy links, existing)", sessions, ids,
          lambda s: s.form("POST", "/settings/personalization",
                           [("account_config[key]", "policy_links"), ("account_config[value]", "")]),
          setup=lambda: set_config(account_id, "policy_links", "[A](https://a.example.com)"))
    write("POST /settings/personalization with a key that is not allowed", sessions, ids,
          lambda s: s.form("POST", "/settings/personalization", [("account_config[key]", "force_mfa"),
                                                                 ("account_config[value]", "1")]),
          body="status", flash=False, content_type=False)
    write("POST /settings/personalization with an array value", sessions, ids,
          lambda s: s.form("POST", "/settings/personalization", [("account_config[key]", "policy_links"),
                                                                 ("account_config[value][]", "a")]),
          body="status", flash=False, content_type=False)

    notifications = [
        ("bcc", [("account_config[key]", "bcc_emails"), ("account_config[value]", "a@example.com,b@example.com")]),
        ("blank bcc", [("account_config[key]", "bcc_emails"), ("account_config[value]", "")]),
        ("reminders", [("account_config[key]", "submitter_reminders"),
                       ("account_config[value][first_duration]", "one_hour"),
                       ("account_config[value][second_duration]", ""),
                       ("account_config[value][third_duration]", "thirty_days")]),
        ("other key, blank", [("account_config[key]", "force_mfa"), ("account_config[value]", "")]),
    ]
    for label, fields in notifications:
        write(f"POST /settings/notifications ({label})", sessions, ids,
              lambda s, f=fields: s.form("POST", "/settings/notifications", f, referer(s)))
    write("POST /settings/notifications (blank bcc, existing)", sessions, ids,
          lambda s: s.form("POST", "/settings/notifications", [("account_config[key]", "bcc_emails"),
                                                               ("account_config[value]", "")]),
          setup=lambda: set_config(account_id, "bcc_emails", "x@example.com"))
    write("POST /settings/notifications (other key with a value)", sessions, ids,
          lambda s: s.form("POST", "/settings/notifications", [("account_config[key]", "force_mfa"),
                                                               ("account_config[value]", "1")]),
          body="status", flash=False, content_type=False)

    with tempfile.TemporaryDirectory() as directory:
        certs = certificates(directory)
    for label, name, password, data in [
        ("good", "Good", "secret", certs["good"]),
        ("wrong password", "Good", "wrong", certs["good"]),
        ("not PKCS#12", "Text", "", certs["text"]),
        ("truncated", "Truncated", "secret", certs["truncated"]),
        ("trailing bytes", "Trailing", "secret", certs["trailing"]),
        ("without a password", "No password", "", certs["nopass"]),
        ("legacy", "Legacy", "secret", certs["legacy"]),
        ("default name", "DocuSeal Self-Host Autogenerated", "secret", certs["good"]),
    ]:
        write(f"POST /settings/esign ({label})", sessions, ids,
              lambda s, n=name, p=password, d=data: upload_cert(s, n, p, d))
    write("POST /settings/esign without a file", sessions, ids, lambda s: upload_cert(s, "No file", "x", None),
          body="status", flash=False, content_type=False)

    # Certificates stored through Rails for the next checks.
    for name, password, data in [("Good", "secret", certs["good"]), ("Legacy", "secret", certs["legacy"])]:
        upload_cert(sessions["rails"], name, password, data)
        flash_text(sessions["rails"])
    pages("with certificates", sessions, ["/settings/esign"])
    write("POST /settings/esign (taken name)", sessions, ids, lambda s: upload_cert(s, "Good", "secret", certs["good"]))
    write("PUT /settings/esign (make default)", sessions, ids, lambda s: s.form("PUT", "/settings/esign", [("name", "Good")]))
    write("PUT /settings/esign (docuseal_aatl)", sessions, ids,
          lambda s: s.form("PUT", "/settings/esign", [("name", "docuseal_aatl")]))
    write("PUT /settings/esign (unknown name)", sessions, ids,
          lambda s: s.form("PUT", "/settings/esign", [("name", "Nope")]))
    write("DELETE /settings/esign", sessions, ids, lambda s: s.form("DELETE", "/settings/esign", [("name", "Legacy")]))
    sessions["rails"].form("PUT", "/settings/esign", [("name", "Legacy")])
    flash_text(sessions["rails"])
    pages("with a custom default certificate", sessions, ["/settings/esign"])
    psql(f"DELETE FROM encrypted_configs WHERE account_id = {account_id} AND key = 'esign_certs'")
    write("PUT /settings/esign without certificates", sessions, ids,
          lambda s: s.form("PUT", "/settings/esign", [("name", "Good")]), body="status", flash=False, content_type=False)
    write("DELETE /settings/esign without certificates", sessions, ids,
          lambda s: s.form("DELETE", "/settings/esign", [("name", "Good")]), body="status", flash=False,
          content_type=False)

    image = png()
    for path, key in (("/user_signature", "signature"), ("/user_initials", "initials")):
        write(f"PUT {path}", sessions, ids, lambda s, p=path: upload_image(s, p, image))
        write(f"PUT {path} again", sessions, ids, lambda s, p=path: upload_image(s, p, image, "drawn.png"),
              setup=lambda p=path: (upload_image(sessions["rails"], p, image), flash_text(sessions["rails"])))
        write(f"PUT {path} without a file", sessions, ids, lambda s, p=path: upload_image(s, p, None))
        write(f"PUT {path} with a dangerous extension", sessions, ids,
              lambda s, p=path: upload_image(s, p, image, "signature.exe", "application/octet-stream"),
              body="status", flash=False, content_type=False)
        write(f"DELETE {path}", sessions, ids, lambda s, p=path: s.form("DELETE", p, []),
              setup=lambda k=key: set_user_config(user_id, k, "uuid"))
        upload_image(sessions["rails"], path, image)
        flash_text(sessions["rails"])
        pages(f"with a saved {key}", sessions, [f"{path}/edit"])

    reset_account(user_id, account_id)
    psql(f"DELETE FROM account_configs WHERE account_id = {other_account_id}")
    psql(f"DELETE FROM encrypted_user_configs WHERE user_id = {other_user_id}")
    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


if __name__ == "__main__":
    main()
