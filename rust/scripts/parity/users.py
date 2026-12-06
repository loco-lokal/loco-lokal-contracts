#!/usr/bin/env python3
"""Compares users, the profile and the authentication settings of the Rails reference app
and the Rust server.

    rust/scripts/parity/users.py

Seeds over SQL (no `rails runner`): an account of its own whose admin has a known
password, with users in every state (named, nameless, two-factor, archived, embedding),
and another account for the authorization checks. Signed in as that admin on each
backend, the script compares:

1. the pages: `/settings/users` (active, `archived`, `integration`, another status,
   paginated, in German with a Rails time zone), the CSV download, `/users/new` and
   `/users/:id/edit` (as pages and in a Turbo frame), `/settings/profile` (with a saved
   signature and two-factor on), `/mfa_setup`, `/mfa_setup/new` and `/mfa_setup/edit`,
   `/settings/sso` and `/settings/sms`; another account's users, missing ids, other
   formats and signed out;
2. writes, each run on Rails, then the database is put back and the same request runs on
   the Rust server: `POST /users` (new users, taken and invalid emails, short passwords,
   re-inviting archived users), `PUT /users/:id` (names, emails, two-factor, roles,
   unarchiving, another account), `DELETE /users/:id`, `PUT
   /users/:id/send_reset_password`, `PATCH /settings/profile/update_contact` and
   `update_password`, `GET /mfa_setup/new` (the generated secret), `POST` and `DELETE
   /mfa_setup` (with codes computed from the stored secret, including one from 60 s ahead
   and its replay), outstanding reset links across password, email and re-invite changes,
   the rate limit, and `POST`/
   `DELETE /testing_account`. The responses (status, redirect, body), the flash, the stored
   rows, the email events and the Mailpit messages (by recipient, so other runs' messages
   are left alone) are compared;
3. the branches the Rust server answers with 422.

The rows the script creates are removed at the end.
"""

import base64
import hashlib
import hmac
import json
import os
import re
import struct
import sys
import time
import urllib.parse
import urllib.request

import ar_encryption
import builder
from builder import RAILS, RUST, Session, compare, psql, psql_json, quote, report, same

SECRET_KEY_BASE = os.environ.get(
    "SECRET_KEY_BASE",
    "rust-dev-secret-key-base-not-for-production-use-0123456789abcdef0123456789abcdef",
)
MAILPIT = os.environ.get("MAILPIT_URL", "http://127.0.0.1:8025")
DOMAIN = "parity-users.example.com"
OTHER_DOMAIN = "parity-users-other.example.com"
ADMIN = f"admin@{DOMAIN}"
PASSWORD = "parity-settings-password"
NEW_PASSWORD = "parity-new-password"
# Devise's bcrypt of PASSWORD (cost 10, `$2a$`), so the seed needs no Ruby.
PASSWORD_HASH = "$2a$10$v7HdqV1eJDpvKA28Y1x9WOLuDd0njsNnPXxo9crVeL3Lj8I39ZooS"
KEY = ar_encryption.key_from_secret_key_base(SECRET_KEY_BASE)
TURBO_STREAM = {"Accept": "text/vnd.turbo-stream.html, text/html, application/xhtml+xml"}
NATIVE = {"User-Agent": "Hotwire Native iOS"}
TOKEN = re.compile(r"reset_password_token=[A-Za-z0-9_-]+")
FILENAME_TIME = re.compile(r"users-\d{4}-\d\d-\d\dT\d\d(:|%3A)\d\d(:|%3A)\d\dZ")


# -- seed -----------------------------------------------------------------------------------

USERS = [
    # email, first, last, role, archived_at, current_sign_in_at, otp
    ("ann", "Ann", "O'Other <b>", "admin", None, "2026-03-04 05:06:07", False),
    ("noname", None, None, "admin", None, None, False),
    ("first", "Firstonly", "", "admin", None, None, False),
    ("otp", "Otp", "User", "admin", None, None, True),
    ("formula", "=1+2", "-x, \"quoted\"", "admin", None, None, False),
    ("limit", "Rate", "Limit", "admin", None, None, False),
    ("archived", "Arch", "Ived", "admin", "2026-01-01 00:00:00", None, False),
    ("integration", "Integ", "Ration", "integration", None, None, False),
]


def insert_user(account_id, email, first="Ada", last="Admin", role="admin", archived=None, sign_in=None,
                otp=False, created="2025-01-02 03:04:05"):
    return int(psql(
        "INSERT INTO users (first_name, last_name, email, role, encrypted_password, account_id, created_at, "
        "updated_at, uuid, archived_at, current_sign_in_at, otp_required_for_login) VALUES "
        f"({quote(first)}, {quote(last)}, {quote(email)}, {quote(role)}, {quote(PASSWORD_HASH)}, {account_id}, "
        f"{quote(created)}, {quote(created)}, gen_random_uuid(), {quote(archived)}, {quote(sign_in)}, "
        f"{'true' if otp else 'false'}) RETURNING id").splitlines()[0])


def insert_account(name):
    return int(psql(
        "INSERT INTO accounts (name, timezone, locale, created_at, updated_at, uuid) VALUES "
        f"({quote(name)}, 'UTC', 'en-US', now(), now(), gen_random_uuid()) RETURNING id").splitlines()[0])


def cleanup():
    """Removes the accounts, users and rows of earlier runs."""
    accounts = psql(f"SELECT string_agg(account_id::text, ',') FROM users WHERE email LIKE '%@{DOMAIN}' "
                    f"OR email LIKE '%@{OTHER_DOMAIN}' OR email LIKE '%+test%@{DOMAIN}'")
    if not accounts:
        return
    linked = psql(f"SELECT string_agg(linked_account_id::text, ',') FROM account_linked_accounts "
                  f"WHERE account_id IN ({accounts})")
    ids = ",".join(x for x in (accounts, linked) if x)
    users = psql(f"SELECT string_agg(id::text, ',') FROM users WHERE account_id IN ({ids})")
    statements = []
    if users:
        statements += [
            f"DELETE FROM email_events WHERE emailable_type = 'User' AND emailable_id IN ({users})",
            f"DELETE FROM user_configs WHERE user_id IN ({users})",
            f"DELETE FROM active_storage_attachments WHERE record_type = 'User' AND record_id IN ({users})",
            f"DELETE FROM access_tokens WHERE user_id IN ({users})",
            f"DELETE FROM mcp_tokens WHERE user_id IN ({users})",
            f"DELETE FROM encrypted_user_configs WHERE user_id IN ({users})",
        ]
    statements += [f"DELETE FROM {table} WHERE account_id IN ({ids})" for table in (
        "template_folders", "account_configs", "encrypted_configs", "account_accesses", "webhook_urls")]
    statements += [
        f"DELETE FROM users WHERE account_id IN ({ids})",
        f"DELETE FROM account_linked_accounts WHERE account_id IN ({ids}) OR linked_account_id IN ({ids})",
        f"DELETE FROM email_events WHERE account_id IN ({ids})",
        f"DELETE FROM accounts WHERE id IN ({ids})",
    ]
    psql("; ".join(statements))


def seed():
    cleanup()
    account_id = insert_account("Parity Users")
    admin_id = insert_user(account_id, ADMIN, created="2025-06-01 00:00:00")
    ids = {"admin": admin_id}
    for name, first, last, role, archived, sign_in, otp in USERS:
        ids[name] = insert_user(account_id, f"{name}@{DOMAIN}", first, last, role, archived, sign_in, otp)
    other_account = insert_account("Parity Users Other")
    ids["other"] = insert_user(other_account, f"other@{OTHER_DOMAIN}", "Oth", "Er")
    return account_id, other_account, ids


# -- state ----------------------------------------------------------------------------------

def raw_state(account_id):
    return psql_json(
        "SELECT json_build_object("
        f"'users', COALESCE((SELECT json_agg(u ORDER BY u.id) FROM users u WHERE u.account_id = {account_id} "
        f"OR u.email LIKE '%@{OTHER_DOMAIN}'), '[]'), "
        f"'linked', COALESCE((SELECT json_agg(l) FROM account_linked_accounts l WHERE l.account_id = {account_id}), "
        "'[]'), "
        f"'events', (SELECT COALESCE(max(id), 0) FROM email_events), "
        f"'accounts', (SELECT COALESCE(max(id), 0) FROM accounts), "
        f"'all_users', (SELECT COALESCE(max(id), 0) FROM users))")


def restore(account_id, raw):
    cols = psql("SELECT string_agg(quote_ident(column_name), ',') FROM information_schema.columns "
                "WHERE table_name = 'users' AND column_name <> 'id'")
    kept = ",".join(str(u["id"]) for u in raw["users"]) or "0"
    statements = [
        f"DELETE FROM email_events WHERE id > {raw['events']}",
        f"DELETE FROM account_linked_accounts WHERE account_id = {account_id}",
        f"DELETE FROM users WHERE id > {raw['all_users']}",
        f"DELETE FROM users WHERE account_id = {account_id} AND id NOT IN ({kept})",
        f"DELETE FROM accounts WHERE id > {raw['accounts']}",
    ]
    for user in raw["users"]:
        statements.append(f"UPDATE users t SET ({cols}) = (SELECT {cols} FROM json_populate_record(NULL::users, "
                          f"{quote(json.dumps(user))})) WHERE t.id = {user['id']}")
    if raw["linked"]:
        statements.append("INSERT INTO account_linked_accounts SELECT * FROM json_populate_recordset("
                          f"NULL::account_linked_accounts, {quote(json.dumps(raw['linked']))})")
    psql("; ".join(statements))


def decrypt(value):
    if value is None:
        return None
    try:
        return ar_encryption.decrypt(value, KEY)
    except Exception as err:  # noqa: BLE001
        return f"<undecryptable: {err}>"


def state(account_id, before):
    """The rows a write may change, with ids dropped and times as same/changed/new."""
    raw = raw_state(account_id)
    old = {u["id"]: u for u in before["users"]}

    def moved(user, column):
        prev = old.get(user["id"])
        if prev is None:
            return "new" if user[column] else None
        if prev[column] == user[column]:
            return "same"
        return "set" if prev[column] is None else ("cleared" if user[column] is None else "changed")

    users = []
    for user in raw["users"]:
        prev = old.get(user["id"], {})
        users.append({
            "email": user["email"], "first_name": user["first_name"], "last_name": user["last_name"],
            "role": user["role"], "archived": user["archived_at"] is not None,
            "archived_at": moved(user, "archived_at"),
            "otp_required_for_login": user["otp_required_for_login"],
            "otp_secret": "same" if prev.get("otp_secret") == user["otp_secret"] and prev else (
                decrypt(user["otp_secret"]) and "set" if user["otp_secret"] else None),
            "consumed_timestep": moved(user, "consumed_timestep"),
            "failed_attempts": user["failed_attempts"], "locked": user["locked_at"] is not None,
            "reset_password_token": moved(user, "reset_password_token"),
            "reset_password_sent_at": moved(user, "reset_password_sent_at"),
            "encrypted_password": moved(user, "encrypted_password"),
            "current_sign_in_at": moved(user, "current_sign_in_at"),
            "updated_at": moved(user, "updated_at"), "new": user["id"] not in old,
            "account": "same" if user["account_id"] == prev.get("account_id", user["account_id"]) else "changed",
        })
    events = psql_json(
        "SELECT COALESCE(json_agg(json_build_object('tag', tag, 'type', emailable_type, 'event', event_type, "
        f"'email', email, 'data', data) ORDER BY id), '[]') FROM email_events WHERE id > {before['events']}")
    accounts = psql_json(
        "SELECT COALESCE(json_agg(json_build_object('name', a.name, 'timezone', a.timezone, 'locale', a.locale, "
        "'users', (SELECT json_agg(json_build_object('email', u.email, 'first_name', u.first_name, "
        "'last_name', u.last_name, 'role', u.role)) FROM users u WHERE u.account_id = a.id)) ORDER BY a.id), '[]') "
        f"FROM accounts a WHERE a.id > {before['accounts']}")
    linked = sorted(l["account_type"] for l in raw["linked"])
    return {"users": users, "email_events": events, "new_accounts": accounts, "linked": linked}


# -- mail -----------------------------------------------------------------------------------

def mailpit(method, path, body=None):
    request = urllib.request.Request(MAILPIT + path, method=method,
                                     data=json.dumps(body).encode() if body is not None else None)
    if body is not None:
        request.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(request) as response:
        text = response.read().decode()
        return json.loads(text) if text.strip().startswith(("{", "[")) else text


def ours(summary):
    return any(DOMAIN in (a.get("Address") or "") or OTHER_DOMAIN in (a.get("Address") or "")
               for a in summary.get("To") or [])


def clear_mail():
    ids = [m["ID"] for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]
    if ids:
        mailpit("DELETE", "/api/v1/messages", {"IDs": ids})


def mail_text(text):
    text = TOKEN.sub("reset_password_token=TOKEN", text or "")
    text = re.sub(r"https?://(localhost|127\.0\.0\.1):\d+", "ORIGIN", text)
    return re.sub(r"\s+", " ", text).strip()


def collect_mail(expected):
    deadline = time.time() + 15
    while expected and time.time() < deadline:
        found = [m for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]
        if len(found) >= expected:
            break
        time.sleep(0.5)
    time.sleep(1)  # anything unexpected
    result = []
    for summary in [m for m in mailpit("GET", "/api/v1/messages?limit=500")["messages"] if ours(m)]:
        message = mailpit("GET", f"/api/v1/message/{summary['ID']}")
        headers = mailpit("GET", f"/api/v1/message/{summary['ID']}/headers")
        result.append({
            "subject": message["Subject"], "from": message["From"], "to": message["To"],
            "cc": message["Cc"], "bcc": message["Bcc"], "reply_to": message["ReplyTo"],
            "html": mail_text(message["HTML"]), "text": mail_text(message["Text"]),
            "has_message_uuid": "X-Message-Uuid" in headers,
        })
    clear_mail()
    return sorted(result, key=lambda m: json.dumps(m["to"]))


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
    if kind == "new user":
        # Each backend creates the user after the database is put back, so their ids differ.
        return lambda text: re.sub(r"edit_user_\d+", "edit_user_ID", normalize(text))
    return normalize


class Run:
    def __init__(self, account_id, sessions):
        self.account_id = account_id
        self.sessions = sessions

    def write(self, label, action, body="page", flash=True, content_type=True, setup=None, mails=0):
        """Runs `action(session)` on Rails, puts the database back, runs it on Rust; compares
        the responses, the flash, the stored rows and the emails."""
        before = raw_state(self.account_id)
        results, rows, flashes, sent = {}, {}, {}, {}
        for name, session in self.sessions.items():
            restore(self.account_id, before)
            clear_mail()
            if setup:
                setup()
            start = raw_state(self.account_id)
            results[name] = action(session)
            sent[name] = collect_mail(mails)
            rows[name] = state(self.account_id, start)
            if flash:
                flashes[name] = flash_text(session)
        restore(self.account_id, before)
        compare(label, results, body_of(body), content_type=content_type)
        same(f"  {label}: stored rows", rows["rails"], rows["rust"])
        same(f"  {label}: emails", sent["rails"], sent["rust"])
        if flash:
            same(f"  {label}: flash", flashes["rails"], flashes["rust"])

    def pages(self, label, paths):
        for path in paths:
            headers = None
            if isinstance(path, tuple):
                path, headers = path
            results = {name: s.get(path, headers) for name, s in self.sessions.items()}
            compare(f"{label}: GET {path}{' ' + str(headers) if headers else ''}", results, normalize)


def csv_body(text):
    return text


def csv_compare(label, sessions, path, headers=None):
    results = {name: s.get(path, headers) for name, s in sessions.items()}
    (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
    d1 = FILENAME_TIME.sub("users-TIME", h1.get("Content-Disposition") or "")
    d2 = FILENAME_TIME.sub("users-TIME", h2.get("Content-Disposition") or "")
    ok = (s1, b1, h1.get("Content-Type"), d1) == (s2, b2, h2.get("Content-Type"), d2)
    report(ok, f"{label}: GET {path} [{s1}]",
           None if ok else f"  rails {s1} {h1.get('Content-Type')} {d1}\n{b1}\n  rust  {s2} "
                           f"{h2.get('Content-Type')} {d2}\n{b2}")


def totp(secret, at=None):
    """ROTP's `TOTP#at` for the Base32 secret."""
    key = base64.b32decode(secret + "=" * (-len(secret) % 8))
    counter = int((at or time.time()) // 30)
    digest = hmac.new(key, struct.pack(">Q", counter), hashlib.sha1).digest()
    offset = digest[-1] & 0x0F
    code = (struct.unpack(">I", digest[offset:offset + 4])[0] & 0x7FFFFFFF) % 1_000_000
    return f"{code:06d}"


def otp_secret(user_id):
    return decrypt(psql(f"SELECT otp_secret FROM users WHERE id = {user_id}") or None)


def rust_422(label, session, method, path, fields=None, headers=None):
    if method == "GET":
        status, body, _ = session.get(path, headers)
    else:
        status, body, _ = session.form(method, path, fields or [], headers)
    report(status == 422 and "not supported yet" in body, f"{label} answers 422 on the Rust server [{status}]",
           None if status == 422 else body[:300])


# -- checks ---------------------------------------------------------------------------------

def main():
    account_id, other_account, ids = seed()
    sessions = {"rails": Session(RAILS, ADMIN, PASSWORD), "rust": Session(RUST, ADMIN, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    run = Run(account_id, sessions)
    clear_mail()

    # 1. Pages.
    edit = lambda key: f"/users/{ids[key]}/edit"  # noqa: E731
    frame = {"Turbo-Frame": "modal"}
    pages = [
        "/settings/users", "/settings/users/archived", "/settings/users/integration", "/settings/users/other",
        "/settings/users.html", "/users/new", ("/users/new", frame),
        "/users/new?user[first_name]=Pre&user[email]=pre%40example.com&user[role]=admin",
        edit("ann"), (edit("ann"), frame), (edit("otp"), frame), (edit("admin"), frame), (edit("noname"), frame),
        (edit("first"), frame), (edit("archived"), frame), (edit("integration"), frame),
        "/settings/profile", "/settings/sso", "/settings/sms", "/mfa_setup/edit", ("/mfa_setup/edit", frame),
    ]
    run.pages("seeded", pages)
    for path in ["/settings/users.csv", "/settings/users/archived.csv", "/settings/users/integration.csv"]:
        csv_compare("CSV", sessions, path)
    csv_compare("CSV by Accept", sessions, "/settings/users", {"Accept": "text/csv"})
    run.pages("formats", ["/settings/users.json", ("/settings/users", {"Accept": "application/json"})])
    run.pages("another account", [f"/users/{ids['other']}/edit", "/users/0/edit"])
    for label, path in [("signed out", p) for p in [
            "/settings/users", "/settings/users/archived", "/users/new", "/settings/profile", "/mfa_setup/new",
            "/settings/sso", "/settings/sms", edit("ann")]]:
        results = {name: s.get(path) for name, s in signed_out.items()}
        compare(f"{label}: GET {path}", results, normalize)
    for path in ["/settings/users.csv", "/settings/users.json"]:
        results = {name: s.get(path) for name, s in signed_out.items()}
        compare(f"signed out: GET {path}", results, lambda t: t)
    psql(f"UPDATE accounts SET locale = 'de-DE', timezone = 'Berlin' WHERE id = {account_id}")
    run.pages("de-DE, Berlin", ["/settings/users", "/settings/users/archived", ("/users/new", frame),
                                (edit("otp"), frame), "/settings/profile", "/settings/sso"])
    psql(f"UPDATE accounts SET locale = 'en-US', timezone = 'UTC' WHERE id = {account_id}")

    bulk = [insert_user(account_id, f"bulk{i:02d}@{DOMAIN}", f"Bulk{i}", "User", archived=(
        "2026-02-02 00:00:00" if i < 11 else None)) for i in range(22)]
    run.pages("paginated", ["/settings/users", "/settings/users?page=2", "/settings/users?page=3",
                            "/settings/users?page=9", "/settings/users?limit=4&page=2",
                            "/settings/users/archived?page=2"])
    csv_compare("paginated CSV", sessions, "/settings/users.csv?page=2")
    psql(f"DELETE FROM users WHERE id IN ({','.join(map(str, bulk))})")

    for name, session in sessions.items():
        if name == "rust":
            for path in ["/settings/users", "/users/new", edit("ann"), "/settings/profile", "/mfa_setup/new",
                         "/mfa_setup/edit", "/settings/sso", "/settings/sms"]:
                rust_422(f"Hotwire Native: GET {path}", session, "GET", path, headers=NATIVE)

    # 2. Writes.
    users_referer = lambda s: {"Referer": s.base + "/settings/users"}  # noqa: E731

    def with_reset(key):
        """An outstanding reset link, for Recoverable's `clear_reset_password_token`."""
        return lambda: psql(f"UPDATE users SET reset_password_token = 'parity-reset-digest', "
                            f"reset_password_sent_at = now() - interval '1 minute' WHERE id = {ids[key]}")

    def create(fields):
        return lambda s: s.form("POST", "/users", fields, {**users_referer(s), **TURBO_STREAM})

    def user_fields(first="New", last="Person", email=f"new@{DOMAIN}", password=None, role="admin"):
        fields = [("user[first_name]", first), ("user[last_name]", last), ("user[email]", email),
                  ("user[role]", role)]
        if password is not None:
            fields.append(("user[password]", password))
        return fields

    run.write("POST /users", create(user_fields()), mails=1)
    run.write("POST /users with a password", create(user_fields(password="secret123")), mails=1)
    run.write("POST /users without names, mixed case email", create(
        user_fields(first="", last="", email=f"  MiXed@{DOMAIN.upper()} ")), mails=1)
    run.write("POST /users with an invalid role", create(user_fields(role="editor")), mails=1)
    run.write("POST /users with an existing email", create(user_fields(email=f"ann@{DOMAIN}")), flash=False)
    run.write("POST /users with a taken email in another case", create(user_fields(email=f"ANN@{DOMAIN}")),
              flash=False)
    run.write("POST /users with another account's email", create(user_fields(email=f"other@{OTHER_DOMAIN}")),
              flash=False)
    run.write("POST /users with a blank email", create(user_fields(email=" ")), flash=False)
    run.write("POST /users without an email", create([("user[first_name]", "No"), ("user[last_name]", "Email")]),
              flash=False)
    run.write("POST /users with an invalid email", create(user_fields(email="bad email@x")), flash=False)
    run.write("POST /users with a host-only email", create(user_fields(email="new@localhost")), flash=False)
    run.write("POST /users with a short password", create(user_fields(password="abc", email="bad")), flash=False)
    run.write("POST /users re-inviting an archived user", create(
        user_fields(first="Back", last="Again", email=f"archived@{DOMAIN}", password="ignored1")), mails=1)
    run.write("POST /users re-inviting without names", create(
        [("user[email]", f"archived@{DOMAIN}")]), mails=1)
    run.write("POST /users re-inviting an archived user with a reset sent", create(
        user_fields(first="Back", last="Again", email=f"archived@{DOMAIN}")), mails=1, setup=with_reset("archived"))
    run.write("POST /users without user", lambda s: s.form("POST", "/users", [("x", "1")]), body="status",
              flash=False, content_type=False)
    run.write("POST /users with user as a string", lambda s: s.form("POST", "/users", [("user", "x")]),
              body="status", flash=False, content_type=False)

    def update(key, fields, headers=None):
        return lambda s: s.form("PATCH", f"/users/{ids[key]}", fields, {**users_referer(s), **TURBO_STREAM,
                                                                         **(headers or {})})

    run.write("PATCH /users/:id", update("ann", [("user[first_name]", "Anna"), ("user[last_name]", "New"),
                                                  ("user[email]", f" Anna@{DOMAIN} "), ("user[role]", "admin")]))
    run.write("PATCH /users/:id changing the email with a reset sent", update(
        "ann", [("user[email]", f"ann.new@{DOMAIN}")]), setup=with_reset("ann"))
    run.write("PATCH /users/:id keeping the email with a reset sent", update(
        "ann", [("user[first_name]", "Annie"), ("user[email]", f" ANN@{DOMAIN} ")]), setup=with_reset("ann"))
    run.write("PATCH /users/:id with blank values", update("ann", [("user[first_name]", ""),
                                                                    ("user[last_name]", " "), ("user[email]", "")]))
    run.write("PATCH /users/:id with the same values", update("ann", [("user[first_name]", "Ann"),
                                                                       ("user[email]", f"ann@{DOMAIN}")]))
    run.write("PATCH /users/:id with a taken email", update("ann", [("user[first_name]", "Changed"),
                                                                     ("user[email]", f"otp@{DOMAIN}")]), flash=False)
    run.write("PATCH /users/:id with an invalid email", update("otp", [("user[email]", "nope@x"),
                                                                        ("user[otp_required_for_login]", "false")]),
              flash=False)
    run.write("PATCH /users/:id turning two-factor off", update("otp", [("user[otp_required_for_login]", "false")]))
    run.write("PATCH /users/:id turning two-factor on", update("ann", [("user[otp_required_for_login]", "1")]))
    run.write("PATCH /users/:id (self: two-factor and role ignored)", update(
        "admin", [("user[first_name]", "Self"), ("user[otp_required_for_login]", "true"), ("user[role]", "admin")]))
    run.write("PATCH /users/:id with role admin for an embedding user", update(
        "integration", [("user[role]", "admin")]))
    run.write("PATCH /users/:id with an invalid role", update("integration", [("user[role]", "editor")]))
    run.write("PATCH /users/:id with a password (ignored)", update("ann", [("user[password]", "something1")]))
    run.write("PUT /users/:id unarchiving", lambda s: s.form(
        "PUT", f"/users/{ids['archived']}", [("user[archived_at]", "")], users_referer(s)))
    run.write("PUT /users/:id unarchiving an active user", lambda s: s.form(
        "PUT", f"/users/{ids['ann']}", [("user[archived_at]", "")], users_referer(s)))
    run.write("PATCH /users/:id with the own account", update("ann", [("user[account_id]", str(account_id)),
                                                                       ("user[first_name]", "Moved")]))
    run.write("PATCH /users/:id with another account", update("ann", [("user[account_id]", str(other_account))]),
              body="status", flash=False, content_type=False)
    run.write("PATCH /users/:id without user", update("ann", [("x", "1")]))
    run.write("PATCH /users/:id of another account", update("other", [("user[first_name]", "X")]))
    run.write("PATCH /users/0", lambda s: s.form("PATCH", "/users/0", [("user[first_name]", "X")]), body="status",
              flash=False, content_type=False)

    run.write("DELETE /users/:id", lambda s: s.form("DELETE", f"/users/{ids['ann']}", [], users_referer(s)))
    run.write("DELETE /users/:id without a referer", lambda s: s.form("DELETE", f"/users/{ids['noname']}", []))
    run.write("DELETE /users/:id of an archived user", lambda s: s.form("DELETE", f"/users/{ids['archived']}", []))
    run.write("DELETE /users/:id (self)", lambda s: s.form("DELETE", f"/users/{ids['admin']}", [], users_referer(s)))
    run.write("DELETE /users/:id of another account", lambda s: s.form("DELETE", f"/users/{ids['other']}", []))
    run.write("DELETE /users/0", lambda s: s.form("DELETE", "/users/0", []), body="status", flash=False,
              content_type=False)

    def reset(key):
        return lambda s: s.form("PUT", f"/users/{ids[key]}/send_reset_password", [], users_referer(s))

    run.write("PUT /users/:id/send_reset_password", reset("ann"), mails=1)
    run.write("PUT /users/:id/send_reset_password (self, no first name)", reset("noname"), mails=1)
    run.write("PUT /users/:id/send_reset_password (sent recently)", reset("ann"),
              setup=lambda: psql(f"UPDATE users SET reset_password_sent_at = now() - interval '5 minutes' "
                                 f"WHERE id = {ids['ann']}"))
    run.write("PUT /users/:id/send_reset_password (sent a while ago)", reset("ann"), mails=1,
              setup=lambda: psql(f"UPDATE users SET reset_password_sent_at = now() - interval '11 minutes' "
                                 f"WHERE id = {ids['ann']}"))
    run.write("PUT /users/:id/send_reset_password of another account", reset("other"))
    run.write("PUT /users/0/send_reset_password", lambda s: s.form("PUT", "/users/0/send_reset_password", []),
              body="status", flash=False, content_type=False)

    def contact(fields):
        return lambda s: s.form("PATCH", "/settings/profile/update_contact", fields)

    run.write("PATCH update_contact", contact([("user[first_name]", "Adda"), ("user[last_name]", ""),
                                               ("user[email]", f"ADA@{DOMAIN}")]))
    run.write("PATCH update_contact (unchanged)", contact([("user[first_name]", "Ada"),
                                                           ("user[email]", ADMIN)]))
    run.write("PATCH update_contact changing the email with a reset sent", contact(
        [("user[email]", f"ada.new@{DOMAIN}")]), setup=with_reset("admin"))
    run.write("PATCH update_contact keeping the email with a reset sent", contact(
        [("user[first_name]", "Adda"), ("user[email]", f"ADA@{DOMAIN}")]), setup=with_reset("admin"))
    run.write("PATCH update_contact with a taken email", contact([("user[first_name]", "Shown"),
                                                                  ("user[email]", f"ann@{DOMAIN}")]))
    run.write("PATCH update_contact with an invalid email", contact([("user[email]", "a b@c")]))
    run.write("PATCH update_contact with a blank email", contact([("user[last_name]", "<i>x</i>"),
                                                                  ("user[email]", "")]))
    run.write("PATCH update_contact without user", contact([("x", "1")]), body="status", flash=False,
              content_type=False)

    def password(fields):
        return lambda s: s.form("PATCH", "/settings/profile/update_password", fields)

    for label, fields in [
        ("wrong current password", [("user[password]", NEW_PASSWORD), ("user[password_confirmation]", NEW_PASSWORD),
                                    ("user[current_password]", "wrong")]),
        ("blank current password", [("user[password]", NEW_PASSWORD), ("user[current_password]", "")]),
        ("mismatch", [("user[password]", NEW_PASSWORD), ("user[password_confirmation]", "other"),
                      ("user[current_password]", PASSWORD)]),
        ("too short", [("user[password]", "abc"), ("user[password_confirmation]", "abc"),
                       ("user[current_password]", PASSWORD)]),
        ("only a confirmation", [("user[password]", ""), ("user[password_confirmation]", "abcdef"),
                                 ("user[current_password]", PASSWORD)]),
        ("nothing", [("user[password]", ""), ("user[password_confirmation]", ""),
                     ("user[current_password]", PASSWORD)]),
        ("too short and wrong", [("user[password]", "abc"), ("user[current_password]", "nope")]),
    ]:
        run.write(f"PATCH update_password ({label})", password(fields))
    run.write("PATCH update_password without user", password([("x", "1")]), body="status", flash=False,
              content_type=False)

    def change_password(s):
        response = s.form("PATCH", "/settings/profile/update_password", [
            ("user[password]", NEW_PASSWORD), ("user[password_confirmation]", NEW_PASSWORD),
            ("user[current_password]", PASSWORD)])
        status, _, _ = s.get("/settings/profile")
        return response[0], f"{response[1]}\nprofile afterwards: {status}", response[2]

    run.write("PATCH update_password", change_password)
    sessions = {"rails": Session(RAILS, ADMIN, PASSWORD), "rust": Session(RUST, ADMIN, PASSWORD)}
    run.sessions = sessions
    run.write("PATCH update_password with a reset sent", change_password, setup=with_reset("admin"))
    run.write("PATCH update_password (wrong current password) with a reset sent", password(
        [("user[password]", NEW_PASSWORD), ("user[password_confirmation]", NEW_PASSWORD),
         ("user[current_password]", "wrong")]), setup=with_reset("admin"))
    # The restored password hash signs both sessions out.
    sessions = {"rails": Session(RAILS, ADMIN, PASSWORD), "rust": Session(RUST, ADMIN, PASSWORD)}
    run.sessions = sessions

    # Two-factor setup: Rails generates the secret, then both backends use it.
    run.write("GET /mfa_setup/new (generates a secret)", lambda s: s.get("/mfa_setup/new", frame), body="status")
    sessions["rails"].get("/mfa_setup/new")
    secret = otp_secret(ids["admin"])
    report(secret is not None and len(secret) == 32, "the secret Rails generated is readable")
    run.pages("with a secret", ["/mfa_setup", "/mfa_setup/new", ("/mfa_setup/new", frame), "/settings/profile"])

    def mfa(method, code):
        return lambda s: s.form(method, "/mfa_setup", [("otp_attempt", code() if callable(code) else code)],
                                {**TURBO_STREAM, "Referer": s.base + "/settings/profile"})

    run.write("POST /mfa_setup with a wrong code", mfa("POST", "000000"), flash=False)
    run.write("POST /mfa_setup", mfa("POST", lambda: totp(secret)))

    # devise-two-factor stores the step that matched (`consume_otp!(totp, timestamp)`), so a
    # code from 60 s ahead consumes that step, and replaying it fails.
    def consumed_offset(at):
        step = psql(f"SELECT consumed_timestep FROM users WHERE id = {ids['admin']}")
        return int(step) - int(at) // 30 if step else None

    def replayed(s):
        at = time.time() + 60
        code = totp(secret, at)
        first = mfa("POST", code)(s)
        offset = consumed_offset(at)
        again = mfa("POST", code)(s)
        return again[0], (f"first: {first[0]} {first[2].get('Location')}\nconsumed step vs. the code's: "
                          f"{offset}\nreplayed: {again[1]}"), again[2]

    run.write("POST /mfa_setup with a code from 60 s ahead, then replaying it", replayed, flash=False)
    psql(f"UPDATE users SET otp_required_for_login = true WHERE id = {ids['admin']}")
    run.pages("two-factor on", ["/settings/profile", "/mfa_setup/edit"])
    run.write("GET /mfa_setup/new with two-factor on", lambda s: s.get("/mfa_setup/new", frame))
    run.write("GET /mfa_setup with two-factor on", lambda s: s.get("/mfa_setup"))
    run.write("DELETE /mfa_setup with a wrong code", mfa("DELETE", "123456"), flash=False)
    run.write("DELETE /mfa_setup", mfa("DELETE", lambda: totp(secret)))
    run.write("DELETE /mfa_setup replaying a consumed code from 60 s ahead",
              mfa("DELETE", lambda: totp(secret, time.time() + 60)), flash=False,
              setup=lambda: psql(f"UPDATE users SET consumed_timestep = {int(time.time() + 60) // 30} "
                                 f"WHERE id = {ids['admin']}"))
    run.write("DELETE /mfa_setup with an expired lock", mfa("DELETE", "123456"), flash=False,
              setup=lambda: psql(f"UPDATE users SET failed_attempts = 15, locked_at = now() - interval '24 hours' "
                                 f"WHERE id = {ids['admin']}"))
    # Signing in resets `failed_attempts`, so the counter is set afterwards.
    locking = Session(RUST, f"first@{DOMAIN}", PASSWORD)
    psql(f"UPDATE users SET failed_attempts = 14 WHERE id = {ids['first']}")
    rust_422("DELETE /mfa_setup locking the account", locking, "DELETE",
             "/mfa_setup", [("otp_attempt", "123456")], TURBO_STREAM)
    psql(f"UPDATE users SET failed_attempts = 0 WHERE id = {ids['first']}")
    psql(f"UPDATE users SET otp_required_for_login = false, otp_secret = NULL, failed_attempts = 0, "
         f"consumed_timestep = NULL WHERE id = {ids['admin']}")

    limited = {"rails": Session(RAILS, f"limit@{DOMAIN}", PASSWORD), "rust": Session(RUST, f"limit@{DOMAIN}", PASSWORD)}
    results = {}
    for name, session in limited.items():
        for _ in range(5):
            session.form("POST", "/mfa_setup", [("otp_attempt", "1")], TURBO_STREAM)
        results[name] = session.form("POST", "/mfa_setup", [("otp_attempt", "1")],
                                     {"Referer": session.base + "/settings/profile"})
    compare("POST /mfa_setup over the rate limit", results, normalize)
    same("  POST /mfa_setup over the rate limit: flash", flash_text(limited["rails"]), flash_text(limited["rust"]))
    rust_422("POST /mfa_setup without a secret", Session(RUST, f"first@{DOMAIN}", PASSWORD), "POST", "/mfa_setup",
             [("otp_attempt", "1")], TURBO_STREAM)

    # Test mode: the response, then the profile page as the testing user, then back.
    def testing(s):
        response = s.form("POST", "/testing_account", [("testing_toggle", "1")],
                          {"Referer": s.base + "/settings/profile"})
        _, profile, _ = s.get("/settings/profile")
        back = s.form("DELETE", "/testing_account", [], {"Referer": s.base + "/settings/users"})
        _, after, _ = s.get("/settings/profile")
        return response[0], "\n".join([response[1], profile, str(back[0]), back[2].get("Location") or "", after]), \
            response[2]

    run.write("POST /testing_account (creates the testing account)", testing, body="new user")
    sessions["rails"].form("POST", "/testing_account", [])
    sessions["rails"].form("DELETE", "/testing_account", [])
    run.write("POST /testing_account (existing testing account)", testing)
    run.write("DELETE /testing_account without impersonating", lambda s: s.form("DELETE", "/testing_account", []))
    for path in ["/testing_account"]:
        results = {name: s.form("POST", path, []) for name, s in signed_out.items()}
        compare(f"signed out: POST {path}", results, normalize)

    # 3. Branches the Rust server does not port.
    rust = sessions["rust"]
    rust_422("PUT /users/:id with an archived_at time", rust, "PUT", f"/users/{ids['ann']}",
             [("user[archived_at]", "2024-01-01 10:00")])
    rust_422("GET /settings/users.xml", rust, "GET", "/settings/users/archived.xml")

    cleanup()
    clear_mail()
    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


if __name__ == "__main__":
    main()
