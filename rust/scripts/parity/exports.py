#!/usr/bin/env python3
"""Compares the submission exports of the Rails reference app and the Rust server
(`SubmissionsExportController`, `Submissions::GenerateExportFiles`).

    rust/scripts/parity/exports.py

Seeds over SQL (no `rails runner`): an account of its own whose admin has a known
password, a folder, a two-party and a one-party template, and submissions in every state
(awaiting, sent, opened, completed, declined, archived, created by another user), with
values of every kind (text with formula characters, quotes, commas, line breaks, `_xHHHH_`
and control characters; numbers, booleans, lists, objects; signatures, images and files
with stored attachments; unnamed and duplicate fields; types without a translation;
parties stored out of id order),
fields and parties read from the submission or from the template, and the documents of
the last party to complete. Another account's template checks authorization. Signed in
as that admin on each backend, the script compares:

1. `GET /templates/:id/submissions_export/new` (the export modal, as a page and as a
   Turbo frame, with the filter parameters it passes on);
2. the CSV (`?format=csv` and `.csv`) and the XLSX (`?format=xlsx` and `.xlsx`; every
   part of the archive) with the search (`q`, which matches values too) and each filter
   (`status`, `author`, `folder`, dates, `archived`), in English and in German; the
   status, `Content-Type`, `Content-Disposition` and `Content-Transfer-Encoding`. Signed
   file URLs and the worksheet's date are normalized;
3. another account's template, a missing one (the 404 page, as `text/csv` for CSV), and
   signed out (Devise's 401 for CSV, XLSX and JSON, the sign-in redirect otherwise);
4. the branches the Rust server answers with 422: formats other than CSV and XLSX (Rails
   answers 204 for JSON and fails with 500 without a format), the modal in the Hotwire
   Native apps, and non-ASCII template names in Ukrainian accounts (rails-i18n's
   transliteration Proc for the `filename=` fallback).

The rows the script creates are removed at the end.
"""

import io
import json
import re
import sys
import urllib.error
import urllib.request
import zipfile

import builder
from builder import RAILS, RUST, Session, compare, psql, quote, report, same

DOMAIN = "parity-exports.example.com"
OTHER_DOMAIN = "parity-exports-other.example.com"
ADMIN = f"admin@{DOMAIN}"
PASSWORD = "parity-settings-password"
# Devise's bcrypt of PASSWORD (cost 10, `$2a$`), as in users.py.
PASSWORD_HASH = "$2a$10$v7HdqV1eJDpvKA28Y1x9WOLuDd0njsNnPXxo9crVeL3Lj8I39ZooS"
FILE_URL = re.compile(r"/file/[A-Za-z0-9_=-]+--[0-9a-f]+/")
SHEET_DATE = re.compile(r'<sheet name="\d{4}-\d\d-\d\d"')
NATIVE = {"User-Agent": "Hotwire Native iOS"}
FRAME = {"Turbo-Frame": "modal"}


# -- seed -----------------------------------------------------------------------------------

def insert(sql):
    return int(psql(sql + " RETURNING id").splitlines()[0])


def insert_account(name, locale="en-US"):
    return insert("INSERT INTO accounts (name, timezone, locale, created_at, updated_at, uuid) VALUES "
                  f"({quote(name)}, 'UTC', {quote(locale)}, now(), now(), gen_random_uuid())")


def insert_user(account_id, email, first="Ada", last="Admin"):
    return insert(
        "INSERT INTO users (first_name, last_name, email, role, encrypted_password, account_id, created_at, "
        "updated_at, uuid) VALUES "
        f"({quote(first)}, {quote(last)}, {quote(email)}, 'admin', {quote(PASSWORD_HASH)}, {account_id}, "
        "now(), now(), gen_random_uuid())")


def insert_folder(account_id, author_id, name, parent=None):
    return insert("INSERT INTO template_folders (name, author_id, account_id, created_at, updated_at, "
                  f"parent_folder_id) VALUES ({quote(name)}, {author_id}, {account_id}, now(), now(), "
                  f"{parent or 'NULL'})")


def insert_template(account_id, author_id, folder_id, name, fields, submitters):
    return insert(
        "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id, created_at, "
        "updated_at, source, folder_id, preferences) VALUES "
        f"(md5(random()::text), {quote(name)}, '[]', {quote(json.dumps(fields))}, "
        f"{quote(json.dumps(submitters))}, {author_id}, {account_id}, now(), now(), 'native', {folder_id}, '{{}}')")


def insert_submission(account_id, template_id, user_id, created, snapshot=None, archived=None, completed=None):
    fields, submitters = snapshot or (None, None)
    return insert(
        "INSERT INTO submissions (template_id, created_by_user_id, created_at, updated_at, source, "
        "submitters_order, slug, preferences, account_id, template_fields, template_submitters, archived_at, "
        f"completed_at) VALUES ({template_id}, {user_id}, {quote(created)}, {quote(created)}, 'invite', "
        f"'random', md5(random()::text), '{{}}', {account_id}, "
        f"{quote(None if fields is None else json.dumps(fields))}, "
        f"{quote(None if submitters is None else json.dumps(submitters))}, {quote(archived)}, "
        f"{quote(completed)})")


def insert_submitter(account_id, submission_id, uuid, values, name=None, email=None, phone=None,
                     sent=None, opened=None, completed=None, declined=None):
    return insert(
        "INSERT INTO submitters (submission_id, uuid, email, slug, values, sent_at, opened_at, completed_at, "
        "declined_at, created_at, updated_at, name, phone, preferences, metadata, account_id) VALUES "
        f"({submission_id}, {quote(uuid)}, {quote(email)}, md5(random()::text), {quote(json.dumps(values))}, "
        f"{quote(sent)}, {quote(opened)}, {quote(completed)}, {quote(declined)}, now(), now(), {quote(name)}, "
        f"{quote(phone)}, '{{}}', '{{}}', {account_id})")


def attach(record_type, record_id, name, uuid, filename):
    blob = insert(
        "INSERT INTO active_storage_blobs (key, filename, content_type, metadata, service_name, byte_size, "
        f"checksum, created_at, uuid) VALUES (md5(random()::text), {quote(filename)}, 'application/pdf', "
        "'{\"identified\":true,\"analyzed\":true}', 'disk', 10, 'x', now(), gen_random_uuid())")
    insert("INSERT INTO active_storage_attachments (name, uuid, record_type, record_id, blob_id, created_at) "
           f"VALUES ({quote(name)}, {quote(uuid)}, {quote(record_type)}, {record_id}, {blob}, now())")


A, B = "aaaaaaaa-0000-4000-8000-000000000001", "bbbbbbbb-0000-4000-8000-000000000002"
PARTIES = [{"name": "First Party", "uuid": A}, {"name": "Second, \"Party\"", "uuid": B}]
FIELDS = [
    {"uuid": "f-text", "submitter_uuid": A, "name": "Full name", "type": "text"},
    {"uuid": "f-text2", "submitter_uuid": A, "name": "", "type": "text"},
    {"uuid": "f-text3", "submitter_uuid": A, "name": "   ", "type": "text"},
    {"uuid": "f-num", "submitter_uuid": A, "name": "Amount", "type": "number"},
    {"uuid": "f-check", "submitter_uuid": A, "name": "Agree", "type": "checkbox"},
    {"uuid": "f-multi", "submitter_uuid": A, "name": "Options", "type": "multiple"},
    {"uuid": "f-sig", "submitter_uuid": A, "type": "signature"},
    {"uuid": "f-img", "submitter_uuid": A, "name": "Photo", "type": "image"},
    {"uuid": "f-file", "submitter_uuid": A, "name": "Files", "type": "file"},
    {"uuid": "f-cells", "submitter_uuid": A, "name": "Full name", "type": "cells"},
    {"uuid": "f-heading", "submitter_uuid": A, "type": "heading"},
    {"uuid": "f-date", "submitter_uuid": B, "name": "Date", "type": "date"},
    {"uuid": "f-sig2", "submitter_uuid": B, "type": "signature"},
    {"uuid": "f-obj", "submitter_uuid": B, "name": "Obj", "type": "text"},
]
ODD_TEXT = "=SUM(A1), \"quoted\"\nline _x0041_ & <b> \u0007 ünï"


def seed():
    cleanup()
    account_id = insert_account("Parity Exports")
    admin_id = insert_user(account_id, ADMIN)
    other_user = insert_user(account_id, f"other-user@{DOMAIN}", "Oth", "User")
    folder = insert_folder(account_id, admin_id, "Export Folder")
    sub_folder = insert_folder(account_id, admin_id, "Sub", folder)
    plain = insert_folder(account_id, admin_id, "Default")
    two = insert_template(account_id, admin_id, sub_folder, "Export, \"Two\" Pärty", FIELDS, PARTIES)
    one = insert_template(account_id, admin_id, plain, "One party",
                          [{"uuid": "o-text", "submitter_uuid": A, "name": "Note", "type": "text"}],
                          [{"name": "Signer", "uuid": A}])

    # Two parties, both completed, documents on the later one; the template's fields.
    s1 = insert_submission(account_id, two, admin_id, "2026-03-01 10:00:00", completed="2026-03-03 12:00:00")
    r1 = insert_submitter(account_id, s1, A, {
        "f-text": ODD_TEXT, "f-text2": "-42", "f-text3": "@me", "f-num": 12.5, "f-check": True,
        "f-multi": ["a", "b \"c\""], "f-sig": "att-sig", "f-img": "att-missing",
        "f-file": ["att-file1", "", None, "att-gone", "att-file2"], "f-cells": "dup", "f-heading": None,
    }, name="Ann =Signer", email="ann@example.com", phone="+15550001", sent="2026-03-01 10:00:00",
        opened="2026-03-02 10:00:00", completed="2026-03-02 11:00:00")
    r2 = insert_submitter(account_id, s1, B, {"f-date": "2026-03-03", "f-sig2": "att-sig2",
                                              "f-obj": {"k": [1, None, "x"]}},
                          name="Bob", email="bob@example.com", completed="2026-03-03 12:00:00")
    attach("Submitter", r1, "attachments", "att-sig", "sig.png")
    attach("Submitter", r1, "attachments", "att-file1", "one file.pdf")
    attach("Submitter", r1, "attachments", "att-file2", "two.pdf")
    attach("Submitter", r2, "attachments", "att-sig2", "sig2.png")
    attach("Submitter", r1, "documents", "doc-early", "early.pdf")
    attach("Submitter", r2, "documents", "doc-1", "Export Two.pdf")
    attach("Submitter", r2, "documents", "doc-2", "Second doc.pdf")

    # Pending, with a snapshot of fields and parties (renamed) on the submission.
    snapshot_fields = [dict(f, name=(f.get("name") or "") + " (snap)") if f["uuid"] == "f-text" else f
                       for f in FIELDS]
    snapshot_parties = [{"name": "Snap A", "uuid": A}, {"name": "Snap B", "uuid": B}]
    s2 = insert_submission(account_id, two, other_user, "2026-04-01 10:00:00",
                           snapshot=(snapshot_fields, snapshot_parties))
    insert_submitter(account_id, s2, A, {"f-text": "searchable-value", "f-num": "7", "f-check": False},
                     email="pending@example.com", sent="2026-04-01 10:00:00", opened="2026-04-01 11:00:00",
                     completed="2026-04-01 12:00:00")
    insert_submitter(account_id, s2, B, {}, email="sent@example.com", sent="2026-04-01 12:00:00")

    # Declined, and an empty snapshot (`[]` is not nil in Ruby).
    s3 = insert_submission(account_id, two, admin_id, "2026-05-01 10:00:00", snapshot=([], PARTIES))
    insert_submitter(account_id, s3, A, {"f-text": "never shown"}, name="Dee", declined="2026-05-02 10:00:00",
                     opened="2026-05-01 11:00:00")
    insert_submitter(account_id, s3, B, {}, phone="+15550002")

    # Archived.
    s4 = insert_submission(account_id, two, admin_id, "2026-06-01 10:00:00", archived="2026-06-02 10:00:00")
    r4 = insert_submitter(account_id, s4, A, {"f-text": "archived one"}, email="arch@example.com")
    insert_submitter(account_id, s4, B, {}, email="arch-b@example.com")
    # The update writes a new tuple after B's: Rails' unordered preload then lists B first
    # (physical order, not id order).
    psql(f"UPDATE submitters SET updated_at = now() WHERE id = {r4}")

    # One party: plain column names.
    s5 = insert_submission(account_id, one, admin_id, "2026-07-01 10:00:00", completed="2026-07-01 11:00:00")
    r5 = insert_submitter(account_id, s5, A, {"o-text": "+1 (555)"}, name="Solo", email="solo@example.com",
                          completed="2026-07-01 11:00:00")
    attach("Submitter", r5, "documents", "doc-solo", "solo.pdf")
    insert_submission(account_id, one, admin_id, "2026-07-02 10:00:00")  # no parties at all

    other_account = insert_account("Parity Exports Other")
    other_admin = insert_user(other_account, f"admin@{OTHER_DOMAIN}")
    other_folder = insert_folder(other_account, other_admin, "Default")
    foreign = insert_template(other_account, other_admin, other_folder, "Foreign", [], [])
    return account_id, {"two": two, "one": one, "foreign": foreign}


def cleanup():
    """Removes the accounts and rows of earlier runs."""
    accounts = psql(f"SELECT string_agg(account_id::text, ',') FROM users WHERE email LIKE '%@{DOMAIN}' "
                    f"OR email LIKE '%@{OTHER_DOMAIN}'")
    if not accounts:
        return
    submitters = f"SELECT id FROM submitters WHERE account_id IN ({accounts})"
    blobs = ("SELECT blob_id FROM active_storage_attachments WHERE record_type = 'Submitter' "
             f"AND record_id IN ({submitters})")
    psql("; ".join([
        f"CREATE TEMP TABLE parity_blobs AS {blobs}",
        f"DELETE FROM active_storage_attachments WHERE record_type = 'Submitter' AND record_id IN ({submitters})",
        "DELETE FROM active_storage_blobs WHERE id IN (SELECT blob_id FROM parity_blobs)",
        f"DELETE FROM submitters WHERE account_id IN ({accounts})",
        f"DELETE FROM submissions WHERE account_id IN ({accounts})",
        f"DELETE FROM templates WHERE account_id IN ({accounts})",
        f"DELETE FROM template_folders WHERE account_id IN ({accounts}) AND parent_folder_id IS NOT NULL",
        f"DELETE FROM template_folders WHERE account_id IN ({accounts})",
        f"DELETE FROM users WHERE account_id IN ({accounts})",
        f"DELETE FROM accounts WHERE id IN ({accounts})",
    ]))


# -- requests -------------------------------------------------------------------------------

def fetch(session, path, headers=None):
    """The status, raw body and headers of a GET."""
    request = urllib.request.Request(session.base + path, method="GET")
    request.add_header("User-Agent", "parity-exports")
    for key, value in (headers or {}).items():
        request.add_header(key, value)
    try:
        with session.opener.open(request) as response:
            return response.status, response.read(), response.headers
    except urllib.error.HTTPError as err:
        return err.code, err.read(), err.headers


def csv_text(data):
    return FILE_URL.sub("/file/SIGNED/", data.decode())


def xlsx_parts(data):
    """Every part of the archive, in order, with signed URLs and the sheet's date normalized."""
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
    except zipfile.BadZipFile:
        return f"<not a zip: {data[:200]!r}>"
    parts = []
    for info in archive.infolist():
        text = archive.read(info).decode()
        text = SHEET_DATE.sub('<sheet name="DATE"', FILE_URL.sub("/file/SIGNED/", text))
        parts.append(f"== {info.filename} ({info.compress_type})\n{text}")
    return "\n".join(parts)


def export_case(label, sessions, path, body, headers=None):
    results = {name: fetch(s, path, headers) for name, s in sessions.items()}
    (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
    meta = lambda h: {k: h.get(k) for k in (  # noqa: E731
        "Content-Type", "Content-Disposition", "Content-Transfer-Encoding", "Location")}
    if s1 == 200 and s2 == 200:
        same(f"{label}: headers", meta(h1), meta(h2))
        same(f"{label}: body", body(b1), body(b2))
    else:
        same(f"{label}: status", [s1, meta(h1)], [s2, meta(h2)])
    return b1


def text_results(sessions, path, headers=None):
    out = {}
    for name, s in sessions.items():
        status, data, response_headers = fetch(s, path, headers)
        out[name] = (status, data.decode(errors="replace"), response_headers)
    return out


def main():
    account_id, ids = seed()
    sessions = {"rails": Session(RAILS, ADMIN, PASSWORD), "rust": Session(RUST, ADMIN, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    two, one = ids["two"], ids["one"]

    # 1. The modal.
    for query in ["", "?q=ann&status=completed&archived=true&folder=Export+Folder&template_id=999",
                  "?author=x%40y.z&created_at_from=2026-01-01&q[]=dropped&extra=1"]:
        for headers in [None, FRAME]:
            path = f"/templates/{two}/submissions_export/new{query}"
            compare(f"modal {query or '(no filters)'}{' frame' if headers else ''}",
                    text_results(sessions, path, headers))

    # 2. The exports.
    cases = [
        "", "q=searchable", "q=ANN%40example", "q=%25", "q=snap", "status=completed", "status=pending",
        "status=declined", "status=sent", "status=opened", "status=partially_completed", "status=bogus",
        f"author=other-user%40{DOMAIN}", "author=nobody%40example.com", "folder=Export+Folder",
        "folder=Export+Folder+%2F+Sub", "folder=Nope", "created_at_from=2026-04-01",
        "created_at_to=2026-04-01", "completed_at_from=2026-03-03&completed_at_to=2026-04-01",
        "archived=true", "archived=1", "template_id=0",
    ]
    for query in cases:
        for fmt in ["csv", "xlsx"]:
            body = csv_text if fmt == "csv" else xlsx_parts
            export_case(f"{fmt} ?{query}", sessions,
                        f"/templates/{two}/submissions_export?format={fmt}&{query}", body)
    export_case("csv extension", sessions, f"/templates/{two}/submissions_export.csv", csv_text)
    export_case("xlsx extension", sessions, f"/templates/{two}/submissions_export.xlsx?format=csv", xlsx_parts)
    export_case("one party csv", sessions, f"/templates/{one}/submissions_export?format=csv", csv_text)
    export_case("one party xlsx", sessions, f"/templates/{one}/submissions_export?format=xlsx", xlsx_parts)
    psql(f"UPDATE accounts SET locale = 'de-DE' WHERE id = {account_id}")
    export_case("de-DE csv", sessions, f"/templates/{two}/submissions_export?format=csv", csv_text)
    export_case("de-DE xlsx", sessions, f"/templates/{two}/submissions_export?format=xlsx", xlsx_parts)
    compare("de-DE modal", text_results(sessions, f"/templates/{two}/submissions_export/new", FRAME))
    psql(f"UPDATE accounts SET locale = 'en-US' WHERE id = {account_id}")
    psql("INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({account_id}, 'download_links_expire', 'false', now(), now())")
    export_case("links without expiry", sessions, f"/templates/{two}/submissions_export?format=csv",
                lambda data: data.decode())
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id}")

    # 3. Authorization, missing templates and signed out, by format.
    for label, path in [("another account", f"/templates/{ids['foreign']}/submissions_export?format=csv"),
                        ("another account modal", f"/templates/{ids['foreign']}/submissions_export/new")]:
        compare(label, text_results(sessions, path), body=lambda t: "")
    for path in ["/templates/0/submissions_export?format=csv", "/templates/0/submissions_export.xlsx",
                 "/templates/0/submissions_export/new"]:
        compare(f"missing {path}", text_results(sessions, path), body=builder.normalize)
    for path in [f"/templates/{two}/submissions_export?format=csv", f"/templates/{two}/submissions_export.csv",
                 f"/templates/{two}/submissions_export?format=xlsx", f"/templates/{two}/submissions_export.xlsx",
                 f"/templates/{two}/submissions_export?format=json", f"/templates/{two}/submissions_export",
                 "/templates/0/submissions_export?format=csv", f"/templates/{two}/submissions_export/new"]:
        compare(f"signed out {path}", text_results(signed_out, path), body=builder.normalize)

    # 4. Not supported yet on the Rust server.
    for label, path, headers in [
            ("no format", f"/templates/{two}/submissions_export", None),
            ("json format", f"/templates/{two}/submissions_export?format=json", None),
            ("native modal", f"/templates/{two}/submissions_export/new", NATIVE)]:
        status, data, _ = fetch(sessions["rust"], path, headers)
        report(status == 422 and b"not supported yet" in data, f"422 {label} [{status}]", data[:200])
    # Ukrainian file names use rails-i18n's Proc transliteration; ASCII names work.
    psql(f"UPDATE accounts SET locale = 'uk' WHERE id = {account_id}")
    status, data, _ = fetch(sessions["rust"], f"/templates/{two}/submissions_export?format=csv")
    report(status == 422 and b"not supported yet" in data, f"422 uk file name [{status}]", data[:200])
    export_case("uk csv, ASCII name", sessions, f"/templates/{one}/submissions_export?format=csv", csv_text)
    psql(f"UPDATE accounts SET locale = 'en-US' WHERE id = {account_id}")

    cleanup()
    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


if __name__ == "__main__":
    main()
