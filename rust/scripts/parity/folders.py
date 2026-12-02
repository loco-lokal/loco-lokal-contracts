#!/usr/bin/env python3
"""Compares template versions, folders, sharing, archive and the web clone of the Rails
reference app and the Rust server.

    rust/scripts/parity/folders.py

Needs seed.sh's "Parity NDA" template. `folders_seed.rb` (run in the `rails` service)
creates a user with a known password in an account of its own, copies of that template
in nested folders, an archived template with submissions, and a template of another
account. Signed in as that user on each backend, the script compares:

1. `/templates/:id/versions` (index, show, create: the stored `template_versions` row);
2. `/template_folders_autocomplete` for top-level names, `parent / name`, `parent_name=`;
3. `/folders/:id/edit` and `PUT /folders/:id` (rename: notice/alert, the stored name);
4. `/templates/:id/folder/edit` and `PUT /templates/:id/folder` (move, creating folders);
5. `/templates/:id/share_link` in its states and `POST` to it (with `redir`);
6. `/templates/:id/share_link_qr` (the QR code page; A4 and Letter) and its disabled page;
7. `POST /template_sharings_testing` (creating the testing account, sharing, unsharing);
8. `POST /templates/:id/restore` and the `template.updated` webhook;
9. `/templates/:id/clone/new` and `POST /templates/:id/clone` (rows, documents, webhook);
10. the listing pages: `/folders/:id`, `/templates/archived`, `/templates/shared`,
    `/templates/:id/archived` (see their section).

Each write runs on Rails, the database is put back, and the same request runs on the
Rust server; the responses (status, redirect, body) and the stored rows are compared.
Every endpoint is also checked with another account's records, missing ids and signed out.
"""

import json
import os
import re
import shutil
import sys
import threading
import time
from http.server import HTTPServer
from pathlib import Path

if "HOOK_HOST" not in os.environ and not shutil.which("ipconfig"):
    os.environ["HOOK_HOST"] = "127.0.0.1"

import builder  # noqa: E402
from builder import (RAILS, RUST, Session, compare, compare_get, location, psql, psql_json,  # noqa: E402
                     quote, rails_runner, same, report, scrub_hooks)
import webhooks  # noqa: E402

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def seed():
    script = Path(__file__).with_name("folders_seed.rb")
    import subprocess
    subprocess.run(["docker", "compose", "-f", "compose.rust-dev.yml", "cp", str(script),
                    "rails:/tmp/folders_seed.rb"], cwd=builder.ROOT, check=True)
    return json.loads(rails_runner("load '/tmp/folders_seed.rb'"))


def json_text(text):
    try:
        return json.dumps(json.loads(text), indent=1, ensure_ascii=False)
    except ValueError:
        return text


def scrub(value):
    """Ids, uuids, slugs, times and signed values of stored rows and JSON bodies."""
    text = json.dumps(value) if not isinstance(value, str) else value
    text = UUID.sub("UUID", text)
    text = builder.TIME.sub("<time>", text)
    text = builder.SIGNED.sub("SIGNED", text)
    text = re.sub(r"https?://(localhost|127\.0\.0\.1):\d+", "ORIGIN", text)
    text = re.sub(r"/disk/[^/\"&]+/", "/disk/T/", text)
    text = re.sub(r"/blobs_proxy/[^/\"&]+/", "/blobs_proxy/T/", text)
    text = re.sub(r"/file/[^/\"&]+/", "/file/T/", text)
    return json.loads(text) if not isinstance(value, str) else text


def template_state(template_id):
    row = psql_json(
        "SELECT row_to_json(r) FROM (SELECT t.name, t.shared_link, t.archived_at IS NOT NULL AS archived, "
        "t.updated_at::text AS updated_at, f.name AS folder, p.name AS parent_folder "
        "FROM templates t JOIN template_folders f ON f.id = t.folder_id "
        f"LEFT JOIN template_folders p ON p.id = f.parent_folder_id WHERE t.id = {template_id}) r")
    return row


def folder_names(account_id):
    return psql_json(
        "SELECT coalesce(json_agg(r ORDER BY r.name, r.parent), '[]') FROM (SELECT f.name, p.name AS parent "
        f"FROM template_folders f LEFT JOIN template_folders p ON p.id = f.parent_folder_id "
        f"WHERE f.account_id = {account_id}) r")


def run_write(label, sessions, action, snapshot, reset, body=builder.normalize, hook=None, expected_hooks=0):
    """`action(session)` on Rails, then `reset()`, then on Rust. Compares the responses, the
    `snapshot()` taken after each, and the captured webhooks."""
    results, snaps, hooks = {}, {}, {}
    for name, session in sessions.items():
        reset()
        if hook:
            webhooks.wait_for(0, timeout=0)
        results[name] = action(session)
        time.sleep(0.3)
        snaps[name] = snapshot()
        if hook:
            hooks[name] = webhooks.summarize(webhooks.wait_for(expected_hooks), hook["secret"])
    reset()
    compare(label, results, body)
    same(f"  {label}: stored rows", scrub(snaps["rails"]), scrub(snaps["rust"]))
    if hook:
        same(f"  {label}: webhooks", scrub(scrub_hooks(hooks["rails"])), scrub(scrub_hooks(hooks["rust"])))


def flash_of(session, path):
    _, body, _ = session.get(path)
    match = re.search(r'<div class="alert[^"]*"[^>]*>(.*?)</div>', body, re.S)
    return match and re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(1))).strip()


def native_422(sessions, path, headers=None):
    status, body, _ = sessions["rust"].get(path, headers={"User-Agent": "Hotwire Native iOS", **(headers or {})})
    report(status == 422 and "is not supported yet" in body,
           f"{path} in the Hotwire Native apps: 422 not supported yet on Rust", f"  {status} {body[:200]}")


def main():
    data = seed()
    tpl, folders = data["templates"], data["folders"]
    account_id, user_id = data["account_id"], data["user_id"]
    other, other_folder = data["other_template_id"], data["other_folder_id"]
    sub, parent, archived, single = tpl["sub"], tpl["parent"], tpl["archived"], tpl["single"]

    sessions = {"rails": Session(RAILS, data["email"], data["password"]),
                "rust": Session(RUST, data["email"], data["password"])}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    for s in signed_out.values():
        s.request("GET", "/sign_in")
    frame = {"Turbo-Frame": "modal"}

    # 1. Versions.
    psql(f"DELETE FROM template_versions WHERE template_id IN ({sub}, {single})")
    compare_get("versions: none", sessions, f"/templates/{sub}/versions", body=json_text)

    def versions_rows():
        return psql_json(
            "SELECT coalesce(json_agg(r ORDER BY r.id), '[]') FROM (SELECT v.id, v.data, v.sha1, v.author_id, "
            f"v.account_id FROM template_versions v WHERE v.template_id = {sub}) r")

    def versions_snapshot():
        rows = versions_rows()
        for row in rows:
            row.pop("id")
        return rows

    def reset_versions():
        psql(f"DELETE FROM template_versions WHERE template_id = {sub}")

    run_write("versions: create", sessions, lambda s: s.form("POST", f"/templates/{sub}/versions", []),
              versions_snapshot, reset_versions)

    def create_twice(s):
        s.form("POST", f"/templates/{sub}/versions", [])
        return s.form("POST", f"/templates/{sub}/versions", [])
    run_write("versions: create twice (same data)", sessions, create_twice, versions_snapshot, reset_versions)

    def create_after_change(s):
        s.form("POST", f"/templates/{sub}/versions", [])
        psql(f"UPDATE templates SET name = name || ' v2' WHERE id = {sub}")
        result = s.form("POST", f"/templates/{sub}/versions", [])
        psql(f"UPDATE templates SET name = regexp_replace(name, ' v2$', '') WHERE id = {sub}")
        return result
    run_write("versions: create after a change", sessions, create_after_change, versions_snapshot, reset_versions)

    # Versions Rails created, read on both.
    sessions["rails"].form("POST", f"/templates/{sub}/versions", [])
    psql(f"UPDATE templates SET name = name || ' <&>' WHERE id = {sub}")
    sessions["rails"].form("POST", f"/templates/{sub}/versions", [])
    psql(f"UPDATE templates SET name = regexp_replace(name, ' <&>$', '') WHERE id = {sub}")
    ids = [row["id"] for row in versions_rows()]
    compare_get("versions: index", sessions, f"/templates/{sub}/versions",
                body=lambda t: json_text(scrub(t)))
    for version_id in ids:
        compare_get("versions: show", sessions, f"/templates/{sub}/versions/{version_id}",
                    body=lambda t: json_text(scrub(t)))
    compare_get("versions: show of another template", sessions, f"/templates/{single}/versions/{ids[0]}")
    compare_get("versions: show missing", sessions, f"/templates/{sub}/versions/999999999")
    compare_get("versions: another account's template", sessions, f"/templates/{other}/versions")
    compare_get("versions: missing template", sessions, "/templates/999999999/versions")
    compare_get("versions: signed out", signed_out, f"/templates/{sub}/versions")
    run_write("versions: create on another account's template", sessions,
              lambda s: s.form("POST", f"/templates/{other}/versions", []),
              lambda: psql_json(f"SELECT count(*) FROM template_versions WHERE template_id = {other}"), lambda: None)
    reset_versions()

    # 2. Folder autocomplete.
    for query in ("", "?q=", "?q=par", "?q=PARITY", "?q=sub", "?q=Parity+Parent+%2F", "?q=Parity+Parent+%2F+s",
                  "?q=Parity+Parent+%2Fsub", "?q=nope+%2F+sub", "?q=%25", "?q=_", "?q=+", "?q=Default",
                  "?q=archive", "?q=empty", "?q=foreign", "?parent_name=Parity+Parent",
                  "?parent_name=Parity+Parent&q=two", "?parent_name=Missing&q=x", "?q=t&parent_name="):
        compare_get(f"autocomplete {query or '(none)'}", sessions, f"/template_folders_autocomplete{query}",
                    body=json_text)
    compare_get("autocomplete: signed out", signed_out, "/template_folders_autocomplete?q=a")

    # 3. Renaming folders.
    for label, path, headers in (("folder edit", f"/folders/{folders['parent']}/edit", None),
                                 ("folder edit in a frame", f"/folders/{folders['sub']}/edit", frame),
                                 ("folder edit: default folder", f"/folders/{folders['default']}/edit", None),
                                 ("folder edit: another account's", f"/folders/{other_folder}/edit", None),
                                 ("folder edit: missing", "/folders/999999999/edit", None)):
        compare_get(label, sessions, path, headers)
    compare_get("folder edit: signed out", signed_out, f"/folders/{folders['parent']}/edit")
    native_422(sessions, f"/folders/{folders['parent']}/edit")

    def folder_reset(folder_id, name):
        return lambda: psql(f"UPDATE template_folders SET name = {quote(name)} WHERE id = {folder_id}")

    def folder_snapshot(folder_id):
        return lambda: psql_json(
            "SELECT row_to_json(r) FROM (SELECT name, updated_at::text AS updated_at FROM template_folders "
            f"WHERE id = {folder_id}) r")

    for label, folder_id, name, fields in (
        ("folder rename", folders["sub"], "Parity Sub", [("template_folder[name]", "Renamed <&>")]),
        ("folder rename: same name", folders["sub"], "Parity Sub", [("template_folder[name]", "Parity Sub")]),
        ("folder rename: blank", folders["sub"], "Parity Sub", [("template_folder[name]", "")]),
        ("folder rename: no name", folders["sub"], "Parity Sub", [("template_folder[other]", "x")]),
        ("folder rename: without template_folder", folders["sub"], "Parity Sub", [("name", "x")]),
        ("folder rename: default folder", folders["default"], "Default", [("template_folder[name]", "New")]),
        ("folder rename: another account's", other_folder, "Foreign Folder", [("template_folder[name]", "x")]),
    ):
        def action(s, f=folder_id, fields=fields):
            result = s.form("PUT", f"/folders/{f}", fields)
            return result[0], flash_of(s, f"/folders/{folders['sub']}/edit") or "", result[2]
        run_write(label, sessions, action, folder_snapshot(folder_id), folder_reset(folder_id, name),
                  body=lambda t: t)

    # 4. Moving a template into a folder.
    for label, path, headers in (
        ("move modal: subfolder", f"/templates/{sub}/folder/edit", None),
        ("move modal: parent folder, in a frame", f"/templates/{parent}/folder/edit", frame),
        ("move modal: default folder", f"/templates/{tpl['root']}/folder/edit", None),
        ("move modal: ?subfolder=false&autocomplete=false", f"/templates/{sub}/folder/edit?subfolder=false&autocomplete=false", None),
        ("move modal: another account's", f"/templates/{other}/folder/edit", None),
        ("move modal: missing", "/templates/999999999/folder/edit", None),
    ):
        compare_get(label, sessions, path, headers)
    compare_get("move modal: signed out", signed_out, f"/templates/{sub}/folder/edit")
    native_422(sessions, f"/templates/{sub}/folder/edit")

    before_folders = {r["id"] for r in psql_json(
        f"SELECT coalesce(json_agg(json_build_object('id', id)), '[]') FROM template_folders WHERE account_id = {account_id}")}
    original_folder = psql_json(f"SELECT folder_id FROM templates WHERE id = {sub}")
    original_updated = psql(f"SELECT updated_at FROM templates WHERE id = {sub}")

    def move_reset():
        psql(f"UPDATE templates SET folder_id = {original_folder}, updated_at = {quote(original_updated)} WHERE id = {sub}")
        ids_ = ",".join(str(i) for i in before_folders)
        psql(f"DELETE FROM template_folders WHERE account_id = {account_id} AND id NOT IN ({ids_}) "
             "AND parent_folder_id IS NOT NULL")
        psql(f"DELETE FROM template_folders WHERE account_id = {account_id} AND id NOT IN ({ids_})")

    def move_snapshot():
        state = template_state(sub)
        state["updated_at"] = "same" if state["updated_at"] == original_updated else "changed"
        return {"template": state, "folders": folder_names(account_id)}

    for label, fields, referer in (
        ("move: new subfolder", [("parent_name", "Parity Parent"), ("name", "Brand New <x>")], True),
        ("move: existing subfolder", [("parent_name", "Parity Parent"), ("name", "Parity Sub Two")], True),
        ("move: same folder", [("parent_name", "Parity Parent"), ("name", "Parity Sub")], True),
        ("move: new top-level folder", [("name", "Top Level")], False),
        ("move: full name in name", [("name", "  New   Parent  /  New  Child ")], True),
        ("move: blank (default)", [("name", "")], True),
        ("move: Default", [("name", "Default")], True),
        ("move: blank parent", [("parent_name", " "), ("name", "Solo")], True),
    ):
        headers = {"Referer": "http://localhost:3000/folders/1"} if referer else None
        run_write(label, sessions, lambda s, f=fields, h=headers: s.form("PUT", f"/templates/{sub}/folder", f, h),
                  move_snapshot, move_reset)
    run_write("move: another account's template", sessions,
              lambda s: s.form("PUT", f"/templates/{other}/folder", [("name", "x")]),
              lambda: folder_names(account_id), move_reset)
    results = {}
    for name, s in sessions.items():
        move_reset()
        s.form("PUT", f"/templates/{sub}/folder", [("name", "Notice")])
        results[name] = flash_of(s, f"/folders/{folders['sub']}/edit")
    move_reset()
    same("move: notice", results["rails"], results["rust"])

    # 5. The share link modal.
    def set_template(template_id, **cols):
        sets = ", ".join(f"{k} = {quote(v) if not isinstance(v, bool) else str(v).lower()}" for k, v in cols.items())
        psql(f"UPDATE templates SET {sets} WHERE id = {template_id}")

    original = {t: psql_json(
        "SELECT row_to_json(r) FROM (SELECT preferences, submitters, variables_schema, shared_link, updated_at::text "
        f"FROM templates WHERE id = {t}) r") for t in (sub, single)}

    def restore_template(t):
        o = original[t]
        set_template(t, preferences=o["preferences"], submitters=o["submitters"],
                     variables_schema=o["variables_schema"], shared_link=o["shared_link"], updated_at=o["updated_at"])

    def submitters_with(t, **extra):
        subs = json.loads(original[t]["submitters"])
        for index, values in extra.items():
            subs[int(index[1:])].update(values)
        return json.dumps(subs)

    share_states = [
        ("two parties, undefined", sub, {}),
        ("two parties, enabled", sub, {"shared_link": True}),
        ("two parties, one defined", sub, {"submitters": submitters_with(sub, i0={"email": "a@example.com"})}),
        ("two parties, invite by", sub, {"submitters": submitters_with(
            sub, i1={"invite_by_uuid": json.loads(original[sub]["submitters"])[0]["uuid"]})}),
        ("one party", single, {"shared_link": True}),
        ("variables", single, {"variables_schema": json.dumps({"amount": {"type": "number"}})}),
        ("email 2fa", single, {"preferences": json.dumps({"require_email_2fa": True})}),
        ("phone 2fa truthy string", single, {"preferences": json.dumps({"require_phone_2fa": "yes"})}),
        ("link form fields, shared_link_2fa", single, {"preferences": json.dumps(
            {"link_form_fields": ["name", "phone"], "shared_link_2fa": True})}),
    ]
    for label, t, cols in share_states:
        if cols:
            set_template(t, **cols)
        compare_get(f"share link: {label}", sessions, f"/templates/{t}/share_link")
        compare_get(f"share link: {label}, in a frame", sessions, f"/templates/{t}/share_link", frame)
        restore_template(t)
    compare_get("share link: another account's", sessions, f"/templates/{other}/share_link")
    compare_get("share link: missing", sessions, "/templates/999999999/share_link")
    compare_get("share link: signed out", signed_out, f"/templates/{sub}/share_link")
    native_422(sessions, f"/templates/{sub}/share_link")

    def share_snapshot(t=single):
        state = template_state(t)
        state["updated_at"] = "same" if state["updated_at"] == original[t]["updated_at"] else "changed"
        return state

    for label, fields in (
        ("share link: enable", [("template[shared_link]", "true")]),
        ("share link: disable", [("template[shared_link]", "false")]),
        ("share link: '0'", [("template[shared_link]", "0")]),
        ("share link: blank", [("template[shared_link]", "")]),
        ("share link: no shared_link", [("template[other]", "1")]),
        ("share link: without template", [("shared_link", "true")]),
        ("share link: redir path", [("template[shared_link]", "true"), ("redir", f"/templates/{single}/share_link_qr")]),
        ("share link: redir same-host URL", [("template[shared_link]", "true"), ("redir", "http://localhost:3000/x")]),
        ("share link: redir other host", [("template[shared_link]", "true"), ("redir", "https://example.com/x")]),
    ):
        run_write(label, sessions, lambda s, f=fields: s.form("POST", f"/templates/{single}/share_link", f),
                  share_snapshot, lambda: restore_template(single), body=lambda t: t if len(t) < 200 else "PAGE")
    run_write("share link: another account's", sessions,
              lambda s: s.form("POST", f"/templates/{other}/share_link", [("template[shared_link]", "true")]),
              lambda: template_state(other)["shared_link"], lambda: None)

    # 6. The QR code page.
    set_template(single, shared_link=True)
    compare_get("qr: A4", sessions, f"/templates/{single}/share_link_qr")
    for zone in ("Eastern Time (US & Canada)", "America/Los_Angeles", "Europe/Berlin"):
        psql(f"UPDATE accounts SET timezone = {quote(zone)} WHERE id = {account_id}")
        compare_get(f"qr: {zone}", sessions, f"/templates/{single}/share_link_qr")
    psql(f"UPDATE accounts SET timezone = 'UTC' WHERE id = {account_id}")
    set_template(single, name="Parity <Folders> & Single")
    compare_get("qr: escaped name", sessions, f"/templates/{single}/share_link_qr")
    set_template(single, name="Parity Folders Single")
    restore_template(single)
    compare_get("qr: disabled", sessions, f"/templates/{single}/share_link_qr")
    compare_get("qr: another account's", sessions, f"/templates/{other}/share_link_qr")
    compare_get("qr: signed out", signed_out, f"/templates/{single}/share_link_qr")

    # 7. Sharing with the testing account.
    def testing_rows():
        return psql_json(
            "SELECT row_to_json(r) FROM (SELECT "
            "(SELECT json_agg(json_build_object('name', a.name, 'timezone', a.timezone, 'locale', a.locale, "
            " 'email', u.email, 'first_name', u.first_name, 'last_name', u.last_name, 'role', u.role)) "
            " FROM account_linked_accounts l JOIN accounts a ON a.id = l.linked_account_id "
            " JOIN users u ON u.account_id = a.id "
            f" WHERE l.account_id = {account_id} AND l.account_type = 'testing') AS testing, "
            "(SELECT json_agg(json_build_object('template_id', s.template_id, 'ability', s.ability, "
            "  'testing', s.account_id IN (SELECT linked_account_id FROM account_linked_accounts "
            f"  WHERE account_id = {account_id}))) FROM template_sharings s "
            f" WHERE s.template_id IN ({single}, {sub})) AS sharings) r")

    def drop_testing():
        psql(f"DELETE FROM template_sharings WHERE template_id IN ({single}, {sub})")
        linked = f"SELECT linked_account_id FROM account_linked_accounts WHERE account_id = {account_id} AND account_type = 'testing'"
        users = f"SELECT id FROM users WHERE account_id IN ({linked})"
        psql(f"DELETE FROM template_folders WHERE account_id IN ({linked}); "
             f"DELETE FROM access_tokens WHERE user_id IN ({users}); "
             f"DELETE FROM user_configs WHERE user_id IN ({users}); "
             f"DELETE FROM rust_sessions WHERE user_id IN ({users}); "
             f"DELETE FROM users WHERE account_id IN ({linked}); "
             f"WITH d AS (DELETE FROM account_linked_accounts WHERE account_id = {account_id} AND account_type = 'testing' "
             "RETURNING linked_account_id) DELETE FROM accounts WHERE id IN (SELECT linked_account_id FROM d)")

    drop_testing()
    run_write("sharing testing: creates the testing account, shares", sessions,
              lambda s: s.form("POST", "/template_sharings_testing", [("template_id", single), ("value", "1")]),
              testing_rows, drop_testing)

    def share_then(value):
        def action(s):
            s.form("POST", "/template_sharings_testing", [("template_id", single), ("value", "1")])
            return s.form("POST", "/template_sharings_testing", [("template_id", sub), ("value", value)])
        return action
    run_write("sharing testing: existing account, another template", sessions, share_then("1"), testing_rows, drop_testing)
    run_write("sharing testing: unshare a template that is not shared", sessions, share_then("0"), testing_rows,
              drop_testing)

    def share_unshare(s):
        s.form("POST", "/template_sharings_testing", [("template_id", single), ("value", "1")])
        return s.form("POST", "/template_sharings_testing", [("template_id", single), ("value", "0")])
    run_write("sharing testing: share, unshare", sessions, share_unshare, testing_rows, drop_testing)
    taken = "parity-folders+test@example.com"
    other_account = psql_json(f"SELECT account_id FROM templates WHERE id = {other}")
    psql(f"INSERT INTO users (account_id, email, encrypted_password, uuid, role, created_at, updated_at) "
         f"SELECT {other_account}, "
         f"{quote(taken)}, 'x', gen_random_uuid()::text, 'admin', now(), now() "
         f"WHERE NOT EXISTS (SELECT 1 FROM users WHERE email = {quote(taken)})")
    run_write("sharing testing: +test email taken", sessions,
              lambda s: s.form("POST", "/template_sharings_testing", [("template_id", single), ("value", "1")]),
              testing_rows, drop_testing)
    psql(f"DELETE FROM users WHERE email = {quote(taken)}")
    run_write("sharing testing: another account's template", sessions,
              lambda s: s.form("POST", "/template_sharings_testing", [("template_id", other), ("value", "1")]),
              testing_rows, drop_testing)
    run_write("sharing testing: missing template", sessions,
              lambda s: s.form("POST", "/template_sharings_testing", [("value", "1")]), testing_rows, drop_testing)
    drop_testing()

    # 8–9. Restore and clone, with a webhook URL for the template events.
    server = HTTPServer(("0.0.0.0", webhooks.PORT), webhooks.Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url_id, secret = rails_runner(
        f"w = WebhookUrl.create!(account: Account.find({account_id}), "
        f"url: 'http://{webhooks.HOST}:{webhooks.PORT}/hook', "
        "events: %w[template.created template.updated template.archived]); puts [w.id, w.hmac_secret].join(' ')"
    ).split(" ")
    hook = {"id": int(url_id), "secret": secret}
    clones = []
    try:
        archived_at = psql(f"SELECT archived_at FROM templates WHERE id = {archived}")
        archived_updated = psql(f"SELECT updated_at FROM templates WHERE id = {archived}")

        def restore_reset():
            psql(f"UPDATE templates SET archived_at = {quote(archived_at)}, updated_at = {quote(archived_updated)} "
                 f"WHERE id = {archived}")

        def restore_snapshot():
            state = template_state(archived)
            state["updated_at"] = "same" if state["updated_at"] == archived_updated else "changed"
            return state
        run_write("restore", sessions, lambda s: s.form("POST", f"/templates/{archived}/restore", []),
                  restore_snapshot, restore_reset, hook=hook, expected_hooks=1)
        run_write("restore: not archived", sessions, lambda s: s.form("POST", f"/templates/{single}/restore", []),
                  lambda: share_snapshot(single), lambda: None, hook=hook, expected_hooks=1)
        run_write("restore: another account's", sessions, lambda s: s.form("POST", f"/templates/{other}/restore", []),
                  lambda: template_state(other)["archived"], lambda: None, hook=hook, expected_hooks=0)
        results = {}
        for name, s in sessions.items():
            restore_reset()
            s.form("POST", f"/templates/{archived}/restore", [])
            results[name] = flash_of(s, f"/folders/{folders['sub']}/edit")
        restore_reset()
        same("restore: notice", results["rails"], results["rust"])

        compare_get("clone modal", sessions, f"/templates/{sub}/clone/new")
        compare_get("clone modal in a frame", sessions, f"/templates/{tpl['root']}/clone/new", frame)
        compare_get("clone modal: ?folder_name=", sessions, f"/templates/{sub}/clone/new?folder_name=Elsewhere+%3Cx%3E")
        compare_get("clone modal: another account's", sessions, f"/templates/{other}/clone/new")
        compare_get("clone modal: missing", sessions, "/templates/999999999/clone/new")
        compare_get("clone modal: signed out", signed_out, f"/templates/{sub}/clone/new")
        native_422(sessions, f"/templates/{sub}/clone/new")

        def clone_row(name):
            row = psql_json(
                "SELECT row_to_json(r) FROM (SELECT t.id, t.name, t.schema, t.fields, t.submitters, t.preferences, "
                "t.variables_schema, t.shared_link, t.source, t.external_id, t.author_id, t.account_id, "
                "length(t.slug) AS slug_length, t.created_at = t.updated_at AS untouched, "
                "f.name AS folder, p.name AS parent_folder, "
                "(SELECT json_agg(json_build_object('blob_id', a.blob_id, 'previews', (SELECT json_agg(pa.blob_id ORDER BY pa.id) "
                "  FROM active_storage_attachments pa WHERE pa.record_type = 'ActiveStorage::Attachment' "
                "  AND pa.record_id = a.id)) ORDER BY a.id) FROM active_storage_attachments a "
                "  WHERE a.record_type = 'Template' AND a.record_id = t.id) AS documents, "
                "(SELECT count(*) FROM search_entries s WHERE s.record_type = 'Template' AND s.record_id = t.id) "
                "AS search_entries FROM templates t JOIN template_folders f ON f.id = t.folder_id "
                "LEFT JOIN template_folders p ON p.id = f.parent_folder_id "
                f"WHERE t.name = {quote(name)} ORDER BY t.id DESC LIMIT 1) r")
            if row:
                clones.append(row.pop("id"))
                for key in ("schema", "fields", "submitters", "preferences", "variables_schema"):
                    if isinstance(row.get(key), str):
                        row[key] = json.loads(row[key])
                # The new uuids must still point at each other.
                docs = {d["attachment_uuid"] for d in row["schema"]}
                areas = {a["attachment_uuid"] for f in row["fields"] for a in f.get("areas", [])}
                row["areas_follow_documents"] = areas <= docs
            return row

        for label, t, fields, name in (
            ("clone", sub, [("template[name]", "Parity Clone A"), ("folder_name", "Parity Parent / Parity Sub")],
             "Parity Clone A"),
            ("clone: new folder", single, [("template[name]", "Parity Clone B"), ("folder_name", "Cloned / Here")],
             "Parity Clone B"),
            ("clone: default name, no folder", single, [], None),
            ("clone: blank name", sub, [("template[name]", ""), ("folder_name", "")], None),
        ):
            expected = name or (psql(f"SELECT name FROM templates WHERE id = {t}") + " (Clone)")
            results, rows, hooks = {}, {}, {}
            for backend, s in sessions.items():
                webhooks.wait_for(0, timeout=0)
                results[backend] = s.form("POST", f"/templates/{t}/clone", fields,
                                          {"Referer": "http://localhost:3000/templates/archived"})
                time.sleep(1.5)
                rows[backend] = clone_row(expected)
                hooks[backend] = webhooks.summarize(webhooks.wait_for(1), hook["secret"])
                if clones:
                    psql(f"UPDATE templates SET name = {quote(expected + ' ' + backend)} WHERE id = {clones[-1]}")
            (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
            same(f"{label}: status, type, body", [s1, h1.get("Content-Type"), b1], [s2, h2.get("Content-Type"), b2])
            same(f"  {label}: redirect", re.sub(r"/templates/\d+/", "/templates/ID/", location(h1) or ""),
                 re.sub(r"/templates/\d+/", "/templates/ID/", location(h2) or ""))
            same(f"  {label}: stored row", scrub(rows["rails"]), scrub(rows["rust"]))
            scrub_hook = lambda h: json.loads(re.sub(  # noqa: E731
                r'"(id|slug|folder_id)": ("[^"]*"|\d+)', r'"\1": "X"',
                json.dumps(scrub(scrub_hooks(json.loads(re.sub(r"/d/[A-Za-z0-9]{14}", "/d/SLUG", json.dumps(h))))))))
            same(f"  {label}: webhooks", scrub_hook(hooks["rails"]), scrub_hook(hooks["rust"]))
        run_write("clone: another account's template", sessions,
                  lambda s: s.form("POST", f"/templates/{other}/clone", [("template[name]", "Nope")]),
                  lambda: psql_json("SELECT count(*) FROM templates WHERE name = 'Nope'"), lambda: None,
                  hook=hook, expected_hooks=0)
        run_write("clone: template is a string", sessions,
                  lambda s: s.form("POST", f"/templates/{sub}/clone", [("template", "x")]),
                  lambda: psql_json(f"SELECT count(*) FROM templates WHERE account_id = {account_id}"), lambda: None)
    finally:
        server.shutdown()
        psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN "
             f"(SELECT id FROM webhook_events WHERE webhook_url_id = {hook['id']})")
        psql(f"DELETE FROM webhook_events WHERE webhook_url_id = {hook['id']}")
        psql(f"DELETE FROM webhook_urls WHERE id = {hook['id']}")
        for clone in clones:
            if psql_json(f"SELECT count(*) FROM templates WHERE id = {clone}"):
                rails_runner(f"Template.find({clone}).destroy!")
        psql(f"DELETE FROM template_folders f WHERE account_id = {account_id} AND name IN ('Here', 'Cloned') "
             "AND NOT EXISTS (SELECT 1 FROM templates t WHERE t.folder_id = f.id) "
             "AND NOT EXISTS (SELECT 1 FROM template_folders s WHERE s.parent_folder_id = f.id)")
        psql(f"DELETE FROM template_folders f WHERE account_id = {account_id} AND name = 'Cloned' "
             "AND NOT EXISTS (SELECT 1 FROM template_folders s WHERE s.parent_folder_id = f.id)")

    listing_pages(sessions, signed_out, data)

    print(f"\n{'all ok' if not builder.FAILURES else f'{builder.FAILURES} failure(s)'}")
    sys.exit(1 if builder.FAILURES else 0)


def set_cookie(session, name, value):
    """Puts a cookie in the session's jar, as `toggle-cookies` does in the browser."""
    import http.cookiejar
    from urllib.parse import urlparse
    jar = next(h.cookiejar for h in session.opener.handlers if hasattr(h, "cookiejar"))
    host = urlparse(session.base).hostname
    jar.set_cookie(http.cookiejar.Cookie(
        0, name, value, None, False, host, False, False, "/", True, False, None, False, None, None, {}))


def rust_422(sessions, label, path, headers=None):
    status, body, _ = sessions["rust"].get(path, headers=headers)
    report(status == 422 and "is not supported yet" in body,
           f"{label}: 422 not supported yet on Rust", f"  {status} {body[:200]}")


def listing_pages(sessions, signed_out, data):
    """10. `/folders/:id`, `/templates/archived`, `/templates/shared` and
    `/templates/:id/archived`."""
    tpl, folders = data["templates"], data["folders"]
    account_id, user_id = data["account_id"], data["user_id"]
    other_folder, archived = data["other_folder_id"], tpl["archived"]
    parent, sub, default, empty = folders["parent"], folders["sub"], folders["default"], folders["empty"]
    by_other = psql_json(f"SELECT id FROM templates WHERE name = 'Parity Folders By Other Author' "
                         f"AND account_id = {account_id}")
    psql(f"INSERT INTO template_accesses (template_id, user_id, created_at, updated_at) SELECT {by_other}, "
         f"{user_id}, now(), now() WHERE NOT EXISTS (SELECT 1 FROM template_accesses WHERE template_id = {by_other})")

    for label, path in (
        ("folder: parent (seven subfolders)", f"/folders/{parent}"),
        ("folder: parent, ?limit=1", f"/folders/{parent}?limit=1"),
        ("folder: parent, page 2", f"/folders/{parent}?limit=1&page=2&x=a+b"),
        ("folder: parent, past the last page", f"/folders/{parent}?limit=1&page=99"),
        ("folder: parent, ?page=abc&limit=500", f"/folders/{parent}?page=abc&limit=500"),
        ("folder: subfolder", f"/folders/{sub}"),
        ("folder: default", f"/folders/{default}"),
        ("folder: default, ?limit=1&page=2", f"/folders/{default}?limit=1&page=2"),
        ("folder: empty", f"/folders/{empty}"),
        ("folder: search a subfolder's template", f"/folders/{parent}?q=sub"),
        ("folder: search a subfolder name", f"/folders/{parent}?q=extra+3"),
        ("folder: search without matches", f"/folders/{parent}?q=nothing-matches&status=x&archived=1"),
        ("folder: search '%'", f"/folders/{parent}?q=%25"),
        ("folder: another account's", f"/folders/{other_folder}"),
        ("folder: missing", "/folders/999999999"),
    ):
        compare_get(label, sessions, path)
    compare_get("folder: limit=-1", sessions, f"/folders/{parent}?limit=-1", body=None)
    compare_get("folder: signed out", signed_out, f"/folders/{parent}")
    for order in ("name", "used_at", "created_at", "bogus"):
        for s in sessions.values():
            set_cookie(s, "dashboard_templates_order", order)
        compare_get(f"folder: order {order}", sessions, f"/folders/{parent}?limit=2")
        compare_get(f"folder: order {order}, default folder", sessions, f"/folders/{default}?limit=2")
    for s in sessions.values():
        set_cookie(s, "dashboard_templates_order", "")
    rust_422(sessions, "folder: infinite scroll", f"/folders/{parent}", {"X-Turbo-Infinite-Scroll": "1"})
    native_422(sessions, f"/folders/{parent}")

    compare_get("archived", sessions, "/templates/archived")
    compare_get("archived: search", sessions, "/templates/archived?q=archived")
    compare_get("archived: search without matches", sessions, "/templates/archived?q=nothing-matches")
    rust_422(sessions, "archived: search matching submissions only", "/templates/archived?q=folders-0")
    psql(f"UPDATE templates SET archived_at = now() AT TIME ZONE 'utc' WHERE account_id = {account_id} "
         "AND name LIKE 'Parity Folders Extra%'")
    compare_get("archived: several", sessions, "/templates/archived")
    compare_get("archived: ?limit=2&page=2", sessions, "/templates/archived?limit=2&page=2")
    compare_get("archived: ?limit=2&page=3&q=extra", sessions, "/templates/archived?limit=2&page=3&q=extra")
    psql(f"UPDATE templates SET archived_at = NULL WHERE account_id = {account_id} AND name LIKE 'Parity Folders Extra%'")
    compare_get("archived: signed out", signed_out, "/templates/archived")
    native_422(sessions, "/templates/archived")

    compare_get("shared: not a linked account", sessions, "/templates/shared")
    compare_get("shared: not a linked account, archived", sessions, "/templates/shared?archived=true")
    compare_get("shared: not a linked account, search", sessions, "/templates/shared?q=x")
    testing_email = rails_runner(
        f"u = Accounts.find_or_create_testing_user(Account.find({account_id})); "
        "u.update!(password: 'parity-testing-password'); "
        f"[{tpl['sub']}, {tpl['single']}, {archived}, {by_other}].each do |id| "
        "TemplateSharing.find_or_create_by!(account: u.account, template_id: id) { |s| s.ability = 'manage' } end; "
        "puts u.email")
    testing = {"rails": Session(RAILS, testing_email, "parity-testing-password"),
               "rust": Session(RUST, testing_email, "parity-testing-password")}
    for label, path in (("shared", "/templates/shared"), ("shared: ?limit=1", "/templates/shared?limit=1"),
                        ("shared: ?limit=1&page=2", "/templates/shared?limit=1&page=2"),
                        ("shared: archived", "/templates/shared?archived=true"),
                        ("shared: search", "/templates/shared?q=single"),
                        ("shared: search without matches", "/templates/shared?q=nothing-matches"),
                        ("shared: a shared template's folder", f"/folders/{sub}")):
        compare_get(label, testing, path)
    psql(f"UPDATE template_sharings SET ability = 'read' WHERE template_id = {tpl['single']}")
    compare_get("shared: read-only sharing", testing, "/templates/shared")
    psql(f"DELETE FROM template_sharings WHERE template_id IN ({tpl['sub']}, {tpl['single']}, {archived}, {by_other})")
    compare_get("shared: none left", testing, "/templates/shared")

    compare_get("archived submissions: another account's", sessions, f"/templates/{data['other_template_id']}/archived")
    compare_get("archived submissions: missing", sessions, "/templates/999999999/archived")
    compare_get("archived submissions: signed out", signed_out, f"/templates/{archived}/archived")
    rust_422(sessions, "archived submissions", f"/templates/{archived}/archived")


if __name__ == "__main__":
    import urllib.parse  # noqa: F401
    main()
