#!/usr/bin/env python3
"""Checks the cutover: the Rust server taking over a database and files Rails produced.

    rust/scripts/parity/cutover.py seed TOKEN TEMPLATE_ID   # dev only, before the Rust server boots
    rust/scripts/parity/cutover.py check                    # after the Rust server took over

Run `check` against a copy of production: restore a `pg_dump` of the production database
and a copy of its `$WORKDIR` (or point both servers at the same storage service), start
the Rails image on it (`RUN_MIGRATIONS=false`), then start the Rust server once on the
copy, which takes it over (`loco_db::migrate`). Both servers need the production
`SECRET_KEY_BASE` (and `ENCRYPTION_SECRET` if it is set), and this script needs them too,
with `DATABASE_URL` pointing at the copy. `check` only reads, except for the sign-ins.

`seed` fills a database that only Rails has used with what a production database has:
submissions completed (result documents, audit trail), in progress, opened, declined,
archived, expired and expiring later, a template share link and the seed's second user. Start the Rust
server only after it.

`check` covers:

- The takeover: `_sqlx_migrations` records every file in `rust/migrations` (the Rails
  schema baseline without running it), Rails' `schema_migrations` is unchanged, and every
  submission that can still expire has its `process_submission_expired` job. Rails still
  boots on the database (`/up`), which keeps rolling back possible.
- Logins (`CUTOVER_LOGINS`, `email:password` pairs separated by spaces; default: the
  seed's `parity-viewer@example.com`): a wrong password, then the right one, and the
  pages behind it, on both servers. Rails' sessions are not carried over: users sign in
  again after the cutover.
- API tokens: every token in `access_tokens` (up to `CUTOVER_LIMIT`, default 25) is
  decrypted and used on both servers for `/api/user`, `/api/templates` and
  `/api/submissions`; a bogus token is refused alike.
- Signer links: `/s/:slug` of every party (up to `CUTOVER_LIMIT` per state: pending,
  opened, completed, declined, archived, expired) and `/d/:slug` of every shared
  template, compared as pages.
- Stored files: each file link of those API responses (documents, result documents,
  audit trails, attachments), fetched from both servers: same status and bytes.

Rails pages and responses that the Rust server does not port answer 422 "not supported
yet"; they are counted, not failed.
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import ar_encryption
from compare import RAILS, RUST, SIGNED, diff, fetch
from signing import Browser, page

FAILURES = 0
UNSUPPORTED = 0
DB = os.environ.get("DATABASE_URL", "postgres://docuseal:docuseal_dev@127.0.0.1:5435/docuseal")
SECRET_KEY_BASE = os.environ.get(
    "SECRET_KEY_BASE",
    "rust-dev-secret-key-base-not-for-production-use-0123456789abcdef0123456789abcdef",
)
LIMIT = int(os.environ.get("CUTOVER_LIMIT", "25"))
LOGINS = os.environ.get("CUTOVER_LOGINS", "parity-viewer@example.com:parity-viewer-password")
MIGRATIONS = Path(__file__).resolve().parents[2] / "migrations"
RAILS_SCHEMA_VERSION = 20261025120002
URL = re.compile(r"https?://[^\s\"']+?(/(?:file|disk|blobs|rails/active_storage)/[^\s\"']+)")


def sql(statement):
    return subprocess.run(["psql", DB, "-qtAc", statement], capture_output=True, text=True,
                          check=True).stdout.strip()


def rows(statement):
    out = sql(statement)
    return [line.split("|") for line in out.splitlines()] if out else []


def encryption_key():
    """`config/environments/production.rb`: ENCRYPTION_SECRET, or a digest of SECRET_KEY_BASE."""
    secret = os.environ.get("ENCRYPTION_SECRET") or hashlib.sha256(SECRET_KEY_BASE.encode()).hexdigest()
    salt = hashlib.sha256(secret.encode()).hexdigest()
    return hashlib.pbkdf2_hmac("sha1", secret[:32].encode(), salt.encode(), 1 << 16, 32)


def ok(label, detail=""):
    print(f"ok   {label}{f' [{detail}]' if detail else ''}")


def fail(label, detail=""):
    global FAILURES
    FAILURES += 1
    print(f"FAIL {label}{f': {detail}' if detail else ''}")


def unsupported(rust):
    return rust[0] == 422 and "not supported yet" in rust[1]


def location(value):
    """A redirect's target: Rails makes it absolute with the request's origin."""
    return value and page(re.sub(r"^https?://[^/]+", "", value))


def compare(label, rails, rust, normalize=page):
    """Responses as (status, body, location): the same, or a 422 the Rust server owns up to."""
    global UNSUPPORTED
    if unsupported(rust) and rails[0] != 422:
        UNSUPPORTED += 1
        ok(label, f"rails {rails[0]}, rust 422 not supported yet")
        return
    a, b = normalize(rails[1]), normalize(rust[1])
    same_location = location(rails[2]) == location(rust[2])
    if rails[0] == rust[0] and a == b and same_location:
        ok(label, str(rails[0]))
    else:
        fail(label, f"rails {rails[0]} {rails[2]}, rust {rust[0]} {rust[2]}")
        if a != b:
            print(diff(a, b))


# -- seed -----------------------------------------------------------------------------------

def seed(token, template_id):
    from preview import create, decline, sign, wait_for_audit_trail
    from writes import call

    if sql("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL") == "t":
        sys.exit("the Rust server already ran on this database: seed a database only Rails has used")
    status, template = call(RAILS, token, "GET", f"/api/templates/{template_id}")
    assert status == 200, template
    fields = {f["name"]: f["uuid"] for f in template["fields"]}
    first = {"role": "First Party", "email": "cutover-first@example.com", "name": "Ann First"}
    second = {"role": "Second Party", "email": "cutover-second@example.com"}
    first_values = [(fields["Full Name"], "Ann First"), (fields["Start Date"], "2026-03-04"),
                    (fields["Plan"], "Pro")]

    created, completed = create(token, template_id, [first, second])
    sign(created[0], first_values, fields["Signature"])
    sign(created[1], [(fields["Approver"], "Bob Stone")], fields["Countersignature"])
    wait_for_audit_trail(completed["id"])

    created, _ = create(token, template_id, [first, second])
    sign(created[0], first_values, fields["Signature"])

    created, _ = create(token, template_id, [first, second])
    decline(created[0], "Not this time")

    _, archived = create(token, template_id, [first, second])
    status, _ = call(RAILS, token, "DELETE", f"/api/submissions/{archived['id']}")
    assert status == 200, status

    create(token, template_id, [first, second], expire_at="2999-01-02 03:04:05 UTC")
    _, expired = create(token, template_id, [first, second], expire_at="2999-01-02 03:04:05 UTC")
    # Expired by now; Sidekiq's job for it would run in 2999.
    sql(f"UPDATE submissions SET expire_at = now() - interval '1 day' WHERE id = {int(expired['id'])}")

    created, _ = create(token, template_id, [first, second])
    browser = Browser(RAILS)
    shown = browser.request("GET", f"/s/{created[0]['slug']}")
    view_token = re.search(r'data-view-token="([^"]+)"', shown[1]).group(1)
    status = browser.request("POST", f"/s/{created[0]['slug']}/view", [("v", view_token)])[0]
    assert status == 200, status

    sql(f"UPDATE templates SET shared_link = true WHERE id = {int(template_id)}")
    # A token of the seed's second user too, as Rails creates it on first use.
    viewer = sql("SELECT id FROM users WHERE email = 'parity-viewer@example.com'")
    if viewer:
        browser = Browser(RAILS)
        email, password = LOGINS.split()[0].split(":", 1)
        browser.request("GET", "/sign_in")
        browser.request("POST", "/sign_in", [("authenticity_token", browser.csrf),
                                             ("user[email]", email), ("user[password]", password)])
        status = browser.request("GET", "/settings/api")[0]
        assert status == 200, status
    print(f"seeded: {sql('SELECT count(*) FROM submissions')} submissions, "
          f"{sql('SELECT count(*) FROM access_tokens')} API tokens, "
          f"{sql('SELECT count(*) FROM active_storage_blobs')} stored files")


# -- check ----------------------------------------------------------------------------------

def takeover():
    files = sorted(int(p.name.split("_", 1)[0]) for p in MIGRATIONS.glob("*.sql"))
    recorded = [int(v) for v, in rows("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")]
    if recorded == files:
        ok("every rust/migrations file is recorded as applied", ", ".join(map(str, files)))
    else:
        fail("rust/migrations recorded", f"files {files}, recorded {recorded}")

    rails = int(sql("SELECT max(version::bigint) FROM schema_migrations"))
    if rails == RAILS_SCHEMA_VERSION:
        ok("schema_migrations is unchanged", str(rails))
    else:
        fail("schema_migrations", f"{rails}, expected {RAILS_SCHEMA_VERSION}")

    missing = sql("""
        SELECT count(*) FROM submissions s
        WHERE s.expire_at > (now() AT TIME ZONE 'UTC') AND s.archived_at IS NULL AND s.completed_at IS NULL
          AND NOT EXISTS (SELECT 1 FROM rust_jobs j
                          WHERE j.kind = 'process_submission_expired' AND j.failed_at IS NULL
                            AND (j.payload ->> 'submission_id')::bigint = s.id
                            AND j.run_at = s.expire_at)""")
    pending = sql("""SELECT count(*) FROM submissions WHERE expire_at > (now() AT TIME ZONE 'UTC')
                     AND archived_at IS NULL AND completed_at IS NULL""")
    if missing == "0":
        ok("pending expirations are scheduled on rust_jobs", f"{pending} submissions")
    else:
        fail("pending expirations", f"{missing} of {pending} submissions have no job")

    for name, base in (("rails", RAILS), ("rust", RUST)):
        status = Browser(base).request("GET", "/up", headers={"X-Forwarded-Proto": "https"})[0]
        (ok if status == 200 else fail)(f"{name} /up on the taken over database", str(status))


def logins():
    for pair in LOGINS.split():
        email, password = pair.split(":", 1)
        browsers = {"rails": Browser(RAILS), "rust": Browser(RUST)}

        def both(method, path, fields=None):
            out = {}
            for name, browser in browsers.items():
                if method == "POST":
                    browser.request("GET", "/sign_in")
                    fields = [("authenticity_token", browser.csrf), *fields[1:]]
                out[name] = browser.request(method, path, fields)
            return out["rails"], out["rust"]

        rails, rust = both("POST", "/sign_in", [None, ("user[email]", email), ("user[password]", password + "x")])
        compare(f"sign in as {email} with a wrong password", rails, rust)
        rails, rust = both("POST", "/sign_in", [None, ("user[email]", email), ("user[password]", password)])
        compare(f"sign in as {email}", rails, rust)
        if rails[0] not in (302, 303):
            continue
        target = urllib.parse.urlsplit(rails[2])
        for path in [target.path + (f"?{target.query}" if target.query else ""), "/settings/profile",
                     "/settings/api"]:
            compare(f"{email}: {path}", *both("GET", path))


def api_tokens():
    key = encryption_key()
    tokens = rows(f"""SELECT t.id, t.token, u.email FROM access_tokens t JOIN users u ON u.id = t.user_id
                      ORDER BY t.id LIMIT {LIMIT}""")
    links = set()
    for token_id, encrypted, email in tokens:
        try:
            token = ar_encryption.decrypt(encrypted, key)
        except Exception as err:  # noqa: BLE001
            fail(f"decrypt access token {token_id}", str(err))
            continue
        if hashlib.sha256(token.encode()).hexdigest() != sql(
                f"SELECT sha256 FROM access_tokens WHERE id = {int(token_id)}"):
            fail(f"access token {token_id}: sha256 does not match the decrypted token")
        for path in ["/api/user", f"/api/templates?limit={LIMIT}", f"/api/submissions?limit={LIMIT}"]:
            rails = fetch(RAILS, "GET", path, token, None)
            rust = fetch(RUST, "GET", path, token, None)
            compare(f"token of {email}: GET {path}", (*rails, None), (*rust, None), api_json)
            links.update(m.group(1) for m in URL.finditer(rails[1]))
            links.update(m.group(1) for m in URL.finditer(rust[1]))
        submission_ids = [s["id"] for s in json.loads(rails[1]).get("data", [])] if rails[0] == 200 else []
        for submission_id in submission_ids[:LIMIT]:
            path = f"/api/submissions/{submission_id}"
            rails = fetch(RAILS, "GET", path, token, None)
            rust = fetch(RUST, "GET", path, token, None)
            compare(f"token of {email}: GET {path}", (*rails, None), (*rust, None), api_json)
            links.update(m.group(1) for m in URL.finditer(rails[1]))
            links.update(m.group(1) for m in URL.finditer(rust[1]))
    rails = fetch(RAILS, "GET", "/api/user", "bogus-token", None)
    rust = fetch(RUST, "GET", "/api/user", "bogus-token", None)
    compare("bogus token: GET /api/user", (*rails, None), (*rust, None), api_json)
    return links


def api_json(text):
    text = SIGNED.sub("/file/SIGNED/", text)
    text = re.sub(r"https?://(localhost|127\.0\.0\.1):\d+", "ORIGIN", text)
    text = re.sub(r"/disk/[^/\"&]+/", "/disk/T/", text)
    try:
        return json.dumps(json.loads(text), indent=1, ensure_ascii=False)
    except ValueError:
        return text


def signer_links():
    states = {
        "pending": "s.completed_at IS NULL AND s.declined_at IS NULL AND s.opened_at IS NULL",
        "opened": "s.completed_at IS NULL AND s.declined_at IS NULL AND s.opened_at IS NOT NULL",
        "completed": "s.completed_at IS NOT NULL",
        "declined": "s.declined_at IS NOT NULL",
        "archived": "sub.archived_at IS NOT NULL",
        "expired": "sub.expire_at < (now() AT TIME ZONE 'UTC')",
    }
    for state, condition in states.items():
        slugs = rows(f"""SELECT s.slug FROM submitters s JOIN submissions sub ON sub.id = s.submission_id
                         WHERE {condition} ORDER BY s.id DESC LIMIT {LIMIT}""")
        if not slugs:
            print(f"--   no {state} parties")
        for slug, in slugs:
            path = f"/s/{slug}"
            compare(f"{state} party {path}", Browser(RAILS).request("GET", path),
                    Browser(RUST).request("GET", path))
    for slug, in rows(f"""SELECT slug FROM templates WHERE shared_link AND archived_at IS NULL
                          ORDER BY id DESC LIMIT {LIMIT}"""):
        path = f"/d/{slug}"
        compare(f"share link {path}", Browser(RAILS).request("GET", path), Browser(RUST).request("GET", path))


def fetch_bytes(base, path):
    request = urllib.request.Request(base + path, headers={"User-Agent": "parity-cutover"})
    for _ in range(5):  # follows the blob proxy's redirects
        try:
            with urllib.request.urlopen(request) as response:
                return response.status, response.read()
        except urllib.error.HTTPError as err:
            return err.code, err.read()
    return None, b""


def stored_files(links):
    if not links:
        fail("stored files", "the API responses link no files")
        return
    total = 0
    for path in sorted(links):
        path = path.replace("&amp;", "&")
        (s1, d1), (s2, d2) = fetch_bytes(RAILS, path), fetch_bytes(RUST, path)
        if s1 == s2 == 200 and d1 == d2 and d1:
            total += len(d1)
        else:
            fail(f"file {path[:90]}", f"rails {s1} {len(d1)} bytes, rust {s2} {len(d2)} bytes")
    ok(f"{len(links)} linked files: same bytes from both servers", f"{total} bytes")


def main():
    if len(sys.argv) >= 2 and sys.argv[1] == "seed":
        seed(sys.argv[2], int(sys.argv[3]))
        return
    if sys.argv[1:] != ["check"]:
        sys.exit(__doc__)
    takeover()
    logins()
    links = api_tokens()
    signer_links()
    stored_files(links)
    print(f"{FAILURES} failures, {UNSUPPORTED} answered 422 not supported yet")
    sys.exit(1 if FAILURES else 0)


if __name__ == "__main__":
    main()
