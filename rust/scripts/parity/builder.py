#!/usr/bin/env python3
"""Compares the template builder page and its editing endpoints of the Rails reference app
and the Rust server.

    rust/scripts/parity/builder.py

Needs seed.sh's "Parity NDA" template. `builder_seed.rb` (run in the `rails` service)
creates a user with a known password in the first user's account, a two-party and a
one-party copy of that template, and a template of another account. Signed in as that
user on each backend, the script compares:

1. `GET /templates/new` (the new template modal) and `GET /templates/:id/edit` (the
   builder, with `data-template` and the app tour): the tour's states (a new user without
   the `show_app_tour` config, `?tour=`, the config set to true or false, an older user),
   the account's custom fields, date formats and autosave configs, an archived template,
   template versions, another account's template, a missing one, and signed out;
2. `GET /templates/:id/form` (the form preview): each party, one party, the decline
   config, and the error cases;
3. writes, each run on one backend, then the template row is restored and the same
   request runs on the other: `PUT /templates/:id` (the builder's save: response, the
   stored columns, whether `updated_at` moved, the search entry, and the
   `template.updated` webhook through a capture server as in webhooks.py),
   `POST /templates/:id/recipients`, and `DELETE /templates/:id` (archive with the
   `template.archived` webhook and the flash redirect back; permanently, on fresh copies).

The configs, versions and copies created here are removed at the end.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import HTTPServer
from pathlib import Path

if "HOOK_HOST" not in os.environ and not shutil.which("ipconfig"):
    os.environ["HOOK_HOST"] = "127.0.0.1"

from compare import RAILS, RUST, diff  # noqa: E402
from signing import Browser, page  # noqa: E402
import webhooks  # noqa: E402

ROOT = Path(__file__).resolve().parents[3]
DATABASE_URL = os.environ.get(
    "DATABASE_URL", "postgres://docuseal:docuseal_dev@127.0.0.1:5435/docuseal"
)
FAILURES = 0
SIGNED = re.compile(r"eyJfcmFpbHMi[A-Za-z0-9=_-]*--[0-9a-f]+")
TIME = re.compile(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?")
FILE_URL = re.compile(r"/file/[A-Za-z0-9_=-]+--[0-9a-f]+/")


def scrub_hooks(hooks):
    """Times, and the signed file URLs, whose expiry is the time the payload was built."""
    return json.loads(FILE_URL.sub("/file/SIGNED/", TIME.sub("<time>", json.dumps(hooks))))
COLUMNS = ("name", "schema", "fields", "submitters", "variables_schema", "preferences",
           "archived_at", "updated_at")


def report(ok, label, detail=None):
    global FAILURES
    if ok:
        print(f"ok   {label}")
    else:
        FAILURES += 1
        print(f"FAIL {label}")
        if detail:
            print(detail)


def same(label, a, b):
    a = a if isinstance(a, str) else json.dumps(a, indent=1, ensure_ascii=False)
    b = b if isinstance(b, str) else json.dumps(b, indent=1, ensure_ascii=False)
    report(a == b, label, None if a == b else diff(a, b))


def rails_runner(code):
    out = subprocess.run(
        ["docker", "compose", "-f", "compose.rust-dev.yml", "exec", "-T", "-w", "/app", "rails",
         "bin/rails", "runner", code],
        cwd=ROOT, check=True, capture_output=True, text=True)
    lines = out.stdout.strip().splitlines()
    return lines[-1] if lines else ""


def seed():
    script = Path(__file__).with_name("builder_seed.rb")
    subprocess.run(["docker", "compose", "-f", "compose.rust-dev.yml", "cp", str(script),
                    "rails:/tmp/builder_seed.rb"], cwd=ROOT, check=True)
    return json.loads(rails_runner("load '/tmp/builder_seed.rb'"))


def psql(sql):
    out = subprocess.run(["psql", DATABASE_URL, "-Atc", sql], check=True, capture_output=True, text=True)
    return out.stdout.strip()


def psql_json(sql):
    return json.loads(psql(sql) or "null")


def quote(value):
    if value is None:
        return "NULL"
    return "'" + str(value).replace("'", "''") + "'"


class Session(Browser):
    def __init__(self, base, email=None, password=None):
        super().__init__(base)
        if email:
            self.request("GET", "/sign_in")
            status, _, _ = self.request("POST", "/sign_in", [
                ("authenticity_token", self.csrf), ("user[email]", email), ("user[password]", password)])
            if status not in (302, 303):
                sys.exit(f"{base}: signing in failed ({status})")
            self.request("GET", "/")

    def send(self, method, path, body=None, content_type=None, headers=None):
        request = urllib.request.Request(self.base + path, data=body, method=method)
        request.add_header("User-Agent", "parity-builder")
        if content_type:
            request.add_header("Content-Type", content_type)
        if self.csrf:
            request.add_header("X-CSRF-Token", self.csrf)
        for key, value in (headers or {}).items():
            request.add_header(key, value)
        try:
            with self.opener.open(request) as response:
                return response.status, response.read().decode(errors="replace"), response.headers
        except urllib.error.HTTPError as err:
            return err.code, err.read().decode(errors="replace"), err.headers

    def get(self, path, headers=None):
        return self.send("GET", path, headers=headers)

    def json(self, method, path, value):
        return self.send(method, path, json.dumps(value).encode(), "application/json")

    def form(self, method, path, fields, headers=None):
        fields = list(fields) + [("authenticity_token", self.csrf)]
        if method != "POST":
            fields.append(("_method", method.lower()))
        return self.send("POST", path, urllib.parse.urlencode(fields).encode(),
                         "application/x-www-form-urlencoded", headers)


def location(headers):
    value = headers.get("Location")
    return value and re.sub(r"https?://[^/]+", "ORIGIN", value)


def normalize(text):
    return SIGNED.sub("SIGNED", page(text))


def flash(session):
    """The flash the next page shows (the dashboard renders it)."""
    _, body, _ = session.get("/templates/archived")
    match = re.search(r'<div class="alert[^"]*"[^>]*>(.*?)</div>', body, re.S)
    return match and re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(1))).strip()


def compare(label, results, body=normalize, content_type=True):
    (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
    a = body(b1) if body else ""
    b = body(b2) if body else ""
    ok = s1 == s2 and location(h1) == location(h2) and a == b
    t1, t2 = (h1.get("Content-Type"), h2.get("Content-Type"))
    if content_type:
        ok = ok and t1 == t2
    detail = None
    if not ok:
        detail = (f"  rails {s1} {location(h1)} {t1}\n"
                  f"  rust  {s2} {location(h2)} {t2}")
        if a != b:
            detail += "\n" + diff(a, b)
    report(ok, f"{label} [{s1}]", detail)


def compare_get(label, sessions, path, headers=None, body=normalize):
    compare(label, {name: s.get(path, headers) for name, s in sessions.items()}, body)


def template_row(template_id):
    row = psql_json(
        "SELECT row_to_json(t) FROM (SELECT " + ", ".join(COLUMNS) +
        f" FROM templates WHERE id = {template_id}) t")
    if row is None:
        return None
    for key in ("schema", "fields", "submitters", "variables_schema", "preferences"):
        if isinstance(row.get(key), str):
            row[key + "_text"] = row[key]
            row[key] = json.loads(row[key])
    return row


def restore(template_id, row):
    sets = []
    for key in COLUMNS:
        value = row.get(key + "_text", row.get(key)) if key in (
            "schema", "fields", "submitters", "variables_schema", "preferences") else row.get(key)
        sets.append(f"{key} = {quote(value)}")
    psql(f"UPDATE templates SET {', '.join(sets)} WHERE id = {template_id}")


def search_entry(template_id):
    return psql_json(
        "SELECT row_to_json(t) FROM (SELECT tsvector::text AS tsvector FROM search_entries "
        f"WHERE record_type = 'Template' AND record_id = {template_id}) t")


def write_case(label, sessions, template_id, action, hook=None, expected_hooks=0, body=normalize):
    """Runs `action(session)` on Rails, then restores the template and runs it on Rust;
    compares the responses, the stored template, the search entry and the webhooks."""
    before = template_row(template_id)
    results, rows, hooks = {}, {}, {}
    for name, session in sessions.items():
        restore(template_id, before)
        psql(f"DELETE FROM search_entries WHERE record_type = 'Template' AND record_id = {template_id}")
        if hook:
            webhooks.wait_for(0, timeout=0)
        results[name] = action(session)
        time.sleep(1.5)  # the reindex job
        after = template_row(template_id)
        if after:
            after["updated_at"] = "changed" if after["updated_at"] != before["updated_at"] else "same"
            after["archived_at"] = None if after["archived_at"] is None else (
                "same" if after["archived_at"] == before["archived_at"] else "changed")
            for key in list(after):
                if key.endswith("_text"):
                    after[key] = "same" if after[key] == before.get(key) else "changed"
        rows[name] = {"template": after, "search_entry": search_entry(template_id)}
        if hook:
            hooks[name] = webhooks.summarize(webhooks.wait_for(expected_hooks), hook["secret"])
    restore(template_id, before)
    compare(label, results, body)
    same(f"  {label}: stored row", rows["rails"], rows["rust"])
    if hook:
        same(f"  {label}: webhooks", scrub_hooks(hooks["rails"]), scrub_hooks(hooks["rust"]))


def json_body(text):
    try:
        return json.dumps(json.loads(text), indent=1, ensure_ascii=False)
    except ValueError:
        return text


def builder_payload(row, **changes):
    payload = {"name": row["name"], "schema": row["schema"], "submitters": row["submitters"],
               "fields": row["fields"]}
    if row.get("variables_schema") is not None:
        payload["variables_schema"] = row["variables_schema"]
    payload.update(changes)
    return {"template": payload}


def main():
    data = seed()
    t, single, other = data["template_id"], data["single_id"], data["other_template_id"]
    user_id, account_id = data["user_id"], data["account_id"]
    psql(f"DELETE FROM user_configs WHERE user_id = {user_id} AND key = 'show_app_tour'")
    psql(f"UPDATE users SET created_at = now() AT TIME ZONE 'utc' WHERE id = {user_id}")

    sessions = {"rails": Session(RAILS, data["email"], data["password"]),
                "rust": Session(RUST, data["email"], data["password"])}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    for s in signed_out.values():
        s.request("GET", "/sign_in")

    # 1. The new template modal and the builder page.
    compare_get("new template", sessions, "/templates/new")
    compare_get("new template with name and folder", sessions,
                "/templates/new?template%5Bname%5D=Draft+%3Cb%3E&folder_name=Contracts")
    compare_get("new template, signed out", signed_out, "/templates/new")

    compare_get("edit: new user, no tour config", sessions, f"/templates/{t}/edit")
    compare_get("edit: ?tour=true", sessions, f"/templates/{t}/edit?tour=true")
    compare_get("edit: ?tour=false", sessions, f"/templates/{t}/edit?tour=false")
    compare_get("edit: ?tour=a b&x", sessions, f"/templates/{t}/edit?tour=a+b%26x")
    for value in ("true", "false"):
        psql(f"DELETE FROM user_configs WHERE user_id = {user_id} AND key = 'show_app_tour'")
        psql("INSERT INTO user_configs (user_id, key, value, created_at, updated_at) VALUES "
             f"({user_id}, 'show_app_tour', '{value}', now(), now())")
        compare_get(f"edit: show_app_tour {value}", sessions, f"/templates/{t}/edit")
        compare_get(f"edit: show_app_tour {value}, ?tour=true", sessions, f"/templates/{t}/edit?tour=true")
    psql(f"DELETE FROM user_configs WHERE user_id = {user_id} AND key = 'show_app_tour'")
    psql(f"UPDATE users SET created_at = (now() AT TIME ZONE 'utc') - interval '30 days' WHERE id = {user_id}")
    compare_get("edit: older user", sessions, f"/templates/{t}/edit")
    compare_get("edit: older user, ?tour=true", sessions, f"/templates/{t}/edit?tour=true")

    configs = {
        "template_custom_fields": [{"name": "Custom <&>", "type": "text", "preferences": {"font_size": 12.5}}],
        "template_date_formats": ["DD/MM/YYYY"],
        "template_builder_autosave": False,
    }
    for key, value in configs.items():
        psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key = '{key}'")
        psql("INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
             f"({account_id}, '{key}', {quote(json.dumps(value))}, now(), now())")
    compare_get("edit: custom fields, date formats, no autosave", sessions, f"/templates/{t}/edit")
    for key in configs:
        psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key = '{key}'")

    version = psql_json(
        "WITH v AS (INSERT INTO template_versions (template_id, account_id, author_id, data, sha1, "
        "created_at, updated_at) SELECT id, account_id, author_id, '{}', 'parity', now(), now() "
        f"FROM templates WHERE id = {t} RETURNING id) SELECT id FROM v")
    compare_get("edit: with versions", sessions, f"/templates/{t}/edit")
    psql(f"DELETE FROM template_versions WHERE id = {version}")

    archived_before = template_row(t)
    psql(f"UPDATE templates SET archived_at = now() AT TIME ZONE 'utc' WHERE id = {t}")
    compare_get("edit: archived", sessions, f"/templates/{t}/edit")
    compare_get("form preview: archived", sessions, f"/templates/{t}/form")
    restore(t, archived_before)

    compare_get("edit: another account's template", sessions, f"/templates/{other}/edit")
    compare_get("edit: missing", sessions, "/templates/999999999/edit")
    compare_get("edit: signed out", signed_out, f"/templates/{t}/edit")
    for path in (f"/templates/{t}/edit", "/templates/new", f"/templates/{t}/form"):
        status, body, _ = sessions["rust"].get(path, headers={"User-Agent": "Hotwire Native iOS"})
        report(status == 422 and "is not supported yet" in body,
               f"{path} in the Hotwire Native apps: 422 not supported yet on Rust", f"  {status} {body[:200]}")

    # 2. The form preview.
    row = template_row(t)
    compare_get("form preview", sessions, f"/templates/{t}/form")
    for party in row["submitters"]:
        compare_get(f"form preview: {party['name']}", sessions, f"/templates/{t}/form?uuid={party['uuid']}")
    compare_get("form preview: unknown uuid", sessions, f"/templates/{t}/form?uuid=nope")
    compare_get("form preview: one party", sessions, f"/templates/{single}/form")
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key = 'allow_to_decline'")
    psql("INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({account_id}, 'allow_to_decline', 'true', now(), now())")
    compare_get("form preview: with decline", sessions, f"/templates/{t}/form")
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id} AND key = 'allow_to_decline'")
    compare_get("form preview: another account's template", sessions, f"/templates/{other}/form")
    compare_get("form preview: missing", sessions, "/templates/999999999/form")
    compare_get("form preview: signed out", signed_out, f"/templates/{t}/form")

    # 3. Writes, with a webhook URL for the template events.
    server = HTTPServer(("0.0.0.0", webhooks.PORT), webhooks.Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url_id, secret = rails_runner(
        f"w = WebhookUrl.create!(account: Account.find({account_id}), "
        f"url: 'http://{webhooks.HOST}:{webhooks.PORT}/hook', "
        "events: %w[template.created template.updated template.archived]); puts [w.id, w.hmac_secret].join(' ')"
    ).split(" ")
    hook = {"id": int(url_id), "secret": secret}
    copies = []
    try:
        row = template_row(t)
        write_case("update: unchanged", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", builder_payload(row)), hook, 1)
        write_case("update: renamed", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", builder_payload(row, name="Parity Builder <renamed>")),
                   hook, 1)
        fields = json.loads(json.dumps(row["fields"]))
        if fields:
            fields[0]["unknown"] = "dropped"
            fields[0]["preferences"] = {"font_size": 14, "nested": {"a": [1, None, "x"]}}
            fields[0]["default_value"] = ["a", "b"]
            fields[0]["areas"] = [dict(a, extra=1) for a in fields[0].get("areas", [])]
        fields.append({"uuid": "00000000-0000-4000-8000-000000000001", "submitter_uuid": row["submitters"][0]["uuid"],
                       "name": "Added", "type": "select", "required": True,
                       "options": [{"value": "One", "uuid": "o1", "x": 1}],
                       "validation": {"pattern": "^a", "min": 1, "other": 2},
                       "conditions": [{"field_uuid": "f", "value": "v", "action": "equal", "x": 1}]})
        schema = json.loads(json.dumps(row["schema"]))
        schema[0]["conditions"] = [{"field_uuid": "f", "value": "v", "action": "equal"}]
        schema[0]["unknown"] = 1
        submitters = json.loads(json.dumps(row["submitters"]))
        submitters[0]["email"] = "first@example.com"
        submitters[0]["unknown"] = "x"
        write_case("update: fields, schema, submitters, variables", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", builder_payload(
                       row, fields=fields, schema=schema, submitters=submitters,
                       variables_schema={"amount": {"type": "number", "items": [1, {"a": None}]}})), hook, 1)
        escaped = json.loads(json.dumps(row["fields"]))
        if escaped:
            escaped[0]["name"] = "A <b> & 'c' \u2028"

        def save_twice(s):
            payload = builder_payload(row, fields=escaped)
            s.json("PUT", f"/templates/{t}", payload)
            first = template_row(t)["updated_at"]
            time.sleep(0.05)
            status, _, headers = s.json("PUT", f"/templates/{t}", payload)
            return status, f"second save moved updated_at: {template_row(t)['updated_at'] != first}", headers
        write_case("update: escaped characters, saved twice", sessions, t, save_twice, hook, 2,
                   body=lambda text: text)
        write_case("update: name only, form encoded", sessions, t,
                   lambda s: s.form("PUT", f"/templates/{t}", [("template[name]", "Form encoded")]), hook, 1)
        write_case("update: same name only", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", {"template": {"name": row["name"]}}), hook, 1)
        write_case("update: without template", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", {"name": "x"}), hook, 0)
        write_case("update: template is a string", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", {"template": "x"}), hook, 0)
        write_case("update: null name", sessions, t,
                   lambda s: s.json("PUT", f"/templates/{t}", {"template": {"name": None}}), hook, 0)
        write_case("update: another account's template", sessions, other,
                   lambda s: s.json("PUT", f"/templates/{other}", {"template": {"name": "x"}}), hook, 0)
        write_case("update: signed out", signed_out, t,
                   lambda s: s.json("PUT", f"/templates/{t}", {"template": {"name": "x"}}), hook, 0)

        uuids = [s["uuid"] for s in row["submitters"]]
        second = uuids[1] if len(uuids) > 1 else uuids[0]
        recipient_cases = {
            "recipients: names and emails": [
                ("template[submitters][0][uuid]", uuids[0]), ("template[submitters][0][name]", "Buyer"),
                ("template[submitters][0][email]", "buyer@example.com"), ("template[submitters][0][order]", "0"),
                ("template[submitters][1][uuid]", second), ("template[submitters][1][name]", ""),
                ("template[submitters][1][order]", "1")],
            "recipients: options and order": [
                ("template[submitters][0][uuid]", uuids[0]), ("template[submitters][0][name]", "A"),
                ("template[submitters][0][is_requester]", "1"), ("template[submitters][0][order]", "1"),
                ("template[submitters][1][uuid]", second), ("template[submitters][1][option]", f"invite_by_{uuids[0]}"),
                ("template[submitters][1][order]", "0"), ("template[submitters][1][email]", "b@example.com")],
            "recipients: linked, not set, blank uuid": [
                ("template[submitters][0][uuid]", uuids[0]), ("template[submitters][0][option]", f"linked_to_{second}"),
                ("template[submitters][1][uuid]", second), ("template[submitters][1][option]", "not_set"),
                ("template[submitters][1][email]", "gone@example.com"),
                ("template[submitters][1][is_requester]", "1"),
                ("template[submitters][1][invite_by_uuid]", uuids[0]),
                ("template[submitters][2][uuid]", ""), ("template[submitters][2][name]", "dropped")],
            "recipients: requester with invite_by": [
                ("template[submitters][0][uuid]", uuids[0]), ("template[submitters][0][is_requester]", "1"),
                ("template[submitters][0][optional_invite_by_uuid]", second),
                ("template[submitters][0][option]", "is_requester")],
            "recipients: no submitters": [("template[name]", "x")],
            "recipients: without template": [("other", "x")],
        }
        for label, fields_ in recipient_cases.items():
            write_case(label, sessions, t, lambda s, f=fields_: s.form("POST", f"/templates/{t}/recipients", f),
                       body=json_body)
        write_case("recipients: another account's template", sessions, other,
                   lambda s: s.form("POST", f"/templates/{other}/recipients",
                                    [("template[submitters][0][uuid]", "x")]))

        # `POST /templates` from the new template modal.
        def created_row(name):
            row_ = psql_json(
                "SELECT row_to_json(r) FROM (SELECT t.name, t.schema, t.fields, t.submitters, t.source, "
                "t.preferences, t.variables_schema, t.shared_link, t.external_id, length(t.slug) AS slug_length, "
                "f.name AS folder, p.name AS parent_folder, t.author_id, "
                "(SELECT count(*) FROM search_entries s WHERE s.record_type = 'Template' AND s.record_id = t.id) "
                "AS search_entries FROM templates t JOIN template_folders f ON f.id = t.folder_id "
                "LEFT JOIN template_folders p ON p.id = f.parent_folder_id "
                f"WHERE t.name = {quote(name)} ORDER BY t.id DESC LIMIT 1) r")
            if row_:
                for key in ("schema", "fields", "submitters", "preferences", "variables_schema"):
                    if isinstance(row_.get(key), str):
                        row_[key] = json.loads(webhooks.re.sub(
                            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", row_[key]))
            return row_

        create_cases = {
            "create": [("template[name]", "Parity Builder Created"), ("folder_name", "Parity / Created")],
            "create: default folder": [("template[name]", "Parity Builder Created 2"), ("folder_name", "")],
            "create: with submitters": [("template[name]", "Parity Builder Created 3"),
                                        ("template[submitters][0][name]", "Signer"),
                                        ("template[submitters][0][uuid]", "u-1"),
                                        ("template[submitters][0][other]", "x")],
        }
        for label, fields_ in create_cases.items():
            name_ = dict(fields_)["template[name]"]
            results, created, hooks = {}, {}, {}
            for name, session in sessions.items():
                webhooks.wait_for(0, timeout=0)
                results[name] = session.form("POST", "/templates", fields_)
                time.sleep(1.5)
                created[name] = created_row(name_)
                hooks[name] = webhooks.summarize(webhooks.wait_for(1), hook["secret"])
                new_id = psql_json(f"SELECT max(id) FROM templates WHERE name = {quote(name_)}")
                if new_id:
                    copies.append(new_id)
                    psql(f"UPDATE templates SET name = {quote(name_ + ' ' + name)} WHERE id = {new_id}")
            (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
            same(f"{label}: status, type, body", [s1, h1.get("Content-Type"), b1], [s2, h2.get("Content-Type"), b2])
            same(f"  {label}: redirect", re.sub(r"/templates/\d+/", "/templates/ID/", location(results["rails"][2]) or ""),
                 re.sub(r"/templates/\d+/", "/templates/ID/", location(results["rust"][2]) or ""))
            same(f"  {label}: stored row", created["rails"], created["rust"])
            scrub_hook = lambda h: json.loads(re.sub(  # noqa: E731
                r'"(id|slug|folder_id)": ("[^"]*"|\d+)', r'"\1": "X"',
                json.dumps(scrub_hooks(json.loads(re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID",
                                  re.sub(r"/d/[A-Za-z0-9]{14}", "/d/SLUG", json.dumps(h))))))))
            same(f"  {label}: webhooks", scrub_hook(hooks["rails"]), scrub_hook(hooks["rust"]))
        write_case("create: without template", sessions, t,
                   lambda s: s.form("POST", "/templates", [("folder_name", "x")]), hook, 0)
        write_case("create: template without name", sessions, t,
                   lambda s: s.form("POST", "/templates", [("template[other]", "x")]), hook, 0)

        referer = {"Referer": "http://localhost:3000/templates/archived?x=1"}
        write_case("destroy: archive", sessions, t,
                   lambda s: s.form("DELETE", f"/templates/{t}", [], {"Referer": s.base + f"/templates/{t}"}), hook, 1)
        write_case("destroy: archive, no referer", sessions, t,
                   lambda s: s.form("DELETE", f"/templates/{t}", []), hook, 1)
        write_case("destroy: archive, other host referer", sessions, t,
                   lambda s: s.form("DELETE", f"/templates/{t}", [], {"Referer": "https://example.com/x"}), hook, 1)
        write_case("destroy: archive, path referer", sessions, t,
                   lambda s: s.form("DELETE", f"/templates/{t}", [], {"Referer": "/templates/archived"}), hook, 1)
        write_case("destroy: another account's template", sessions, other,
                   lambda s: s.form("DELETE", f"/templates/{other}", [], referer), hook, 0)

        # The flash the redirect leads to.
        results = {}
        for name, session in sessions.items():
            before = template_row(t)
            session.form("DELETE", f"/templates/{t}", [])
            results[name] = flash(session)
            restore(t, before)
        same("destroy: archived notice", results["rails"], results["rust"])

        # Permanently, on fresh copies.
        made = {}
        for name in sessions:
            made[name] = int(rails_runner(
                f"base = Template.find({t}); c = Templates::Clone.call(base, author: User.find({user_id}), "
                "name: 'Parity Builder Delete'); c.save!; "
                "Templates::CloneAttachments.call(template: c, original_template: base); puts c.id"))
            copies.append(made[name])
        results, gone, notices = {}, {}, {}
        for name, session in sessions.items():
            results[name] = session.form("DELETE", f"/templates/{made[name]}", [("permanently", "true")],
                                         {"Referer": session.base + "/templates/archived"})
            gone[name] = {
                "template": template_row(made[name]) is None,
                "attachments": psql_json("SELECT count(*) FROM active_storage_attachments "
                                         f"WHERE record_type = 'Template' AND record_id = {made[name]}"),
            }
            notices[name] = flash(session)
        compare("destroy: permanently", results)
        same("  destroy: permanently, rows", gone["rails"], gone["rust"])
        same("  destroy: permanently, notice", notices["rails"], notices["rust"])
    finally:
        server.shutdown()
        psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN "
             f"(SELECT id FROM webhook_events WHERE webhook_url_id = {hook['id']})")
        psql(f"DELETE FROM webhook_events WHERE webhook_url_id = {hook['id']}")
        psql(f"DELETE FROM webhook_urls WHERE id = {hook['id']}")
        for copy in copies:
            if template_row(copy) is not None:
                rails_runner(f"Template.find({copy}).destroy!")
        psql(f"UPDATE users SET created_at = now() AT TIME ZONE 'utc' WHERE id = {user_id}")

    print(f"\n{'all ok' if not FAILURES else f'{FAILURES} failure(s)'}")
    sys.exit(1 if FAILURES else 0)


if __name__ == "__main__":
    import urllib.parse  # noqa: F401
    main()
