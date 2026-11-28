#!/usr/bin/env python3
"""Compares the template settings endpoints of the Rails reference app and the Rust server.

    rust/scripts/parity/template_settings.py

`template_settings_seed.rb` (run in the `rails` service) puts templates with one, two and
three parties (and three with a set order) into a known state, in the first user's
account, plus a template of another account. Signed in as `parity-settings@example.com`
on each backend, the script compares:

1. `GET /templates/:id/preferences` (the preferences modal, as a page and as a
   `Turbo-Frame` request) and `GET /templates/:id/code_modal`, for each template, another
   account's template, a missing one, and signed out;
2. `POST /templates/:id/preferences` with the forms of the modal (and edge cases: no
   change, an expiration date in the account's time zone, per-party emails, blank values,
   missing parameters), `DELETE /templates/:id/preferences` for each `config_key`, and
   `POST /templates/:id/prefillable_fields`: the responses (turbo-stream bodies included)
   and the stored `preferences`, `fields` and whether `updated_at` moved. Each backend
   starts from the same row: the script restores it with psql before every request.
"""

import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path

from compare import RAILS, RUST, diff
from signing import Browser, page

ROOT = Path(__file__).resolve().parents[3]
DATABASE_URL = os.environ.get(
    "DATABASE_URL", "postgres://docuseal:docuseal_dev@127.0.0.1:5435/docuseal"
)
FAILURES = 0
OKS = 0


def report(ok, label, detail=None):
    global FAILURES, OKS
    if ok:
        OKS += 1
        print(f"ok   {label}")
    else:
        FAILURES += 1
        print(f"FAIL {label}")
        if detail:
            print(detail)


def seed():
    script = Path(__file__).with_name("template_settings_seed.rb")
    subprocess.run(["docker", "compose", "-f", "compose.rust-dev.yml", "cp", str(script),
                    "rails:/tmp/template_settings_seed.rb"], cwd=ROOT, check=True)
    out = subprocess.run(
        ["docker", "compose", "-f", "compose.rust-dev.yml", "exec", "-T", "-w", "/app", "rails",
         "bin/rails", "runner", "load '/tmp/template_settings_seed.rb'"],
        cwd=ROOT, check=True, capture_output=True, text=True)
    return json.loads(out.stdout.strip().splitlines()[-1])


def psql(sql, *args):
    out = subprocess.run(["psql", DATABASE_URL, "-Atq", "-v", "ON_ERROR_STOP=1", "-c", sql],
                         check=True, capture_output=True, text=True)
    return out.stdout.rstrip("\n")


def row(template_id):
    return json.loads(psql(
        "SELECT json_build_object('preferences', preferences, 'fields', fields, "
        f"'updated_at', updated_at::text) FROM templates WHERE id = {int(template_id)}"))


def restore(template_id, saved):
    def quote(text):
        return "'" + text.replace("'", "''") + "'"
    psql(f"UPDATE templates SET preferences = {quote(saved['preferences'])}, "
         f"fields = {quote(saved['fields'])}, updated_at = {quote(saved['updated_at'])} "
         f"WHERE id = {int(template_id)}")


class Session(Browser):
    def __init__(self, base, email=None, password=None):
        super().__init__(base)
        self.request("GET", "/sign_in")
        if email:
            status, _, _ = self.request("POST", "/sign_in", [
                ("authenticity_token", self.csrf), ("user[email]", email), ("user[password]", password)])
            if status not in (302, 303):
                sys.exit(f"{base}: signing in failed ({status})")
            self.request("GET", "/")

    def call(self, method, path, fields=None, headers=None):
        status, body, location = self.request(method, path, fields, headers=headers)
        return status, body, location, self.headers.get("Content-Type")


def normalize(text):
    text = page(text)
    # Signed ids and per-request tokens.
    text = re.sub(r"eyJfcmFpbHMi[A-Za-z0-9=_-]*--[0-9a-f]+", "SIGNED", text)
    return text


def location(value):
    return value and re.sub(r"https?://[^/]+", "ORIGIN", value)


def compare(label, results, body=normalize):
    (s1, b1, l1, c1), (s2, b2, l2, c2) = results["rails"], results["rust"]
    a, b = body(b1), body(b2)
    ok = s1 == s2 and location(l1) == location(l2) and a == b and c1 == c2
    detail = None
    if not ok:
        detail = f"  rails {s1} {location(l1)} {c1}\n  rust  {s2} {location(l2)} {c2}"
        if a != b:
            detail += "\n" + diff(a, b)
    report(ok, f"{label} [{s1}]", detail)


def get(label, sessions, path, headers=None):
    compare(label, {name: s.call("GET", path, headers=headers) for name, s in sessions.items()})


def write(label, sessions, template_id, method, path, fields, body=normalize):
    """Sends the same form to both backends from the same stored row; compares the
    responses and the rows afterwards."""
    saved = row(template_id)
    results, rows = {}, {}
    for name, session in sessions.items():
        restore(template_id, saved)
        form = [("authenticity_token", session.csrf)]
        if method != "POST":
            form.append(("_method", method.lower()))
        results[name] = session.call("POST", path, form + fields)
        after = row(template_id)
        rows[name] = {
            "preferences": after["preferences"],
            "fields": after["fields"],
            "updated_at_changed": after["updated_at"] != saved["updated_at"],
        }
    restore(template_id, saved)
    compare(label, results, body)
    a = json.dumps(rows["rails"], indent=1, ensure_ascii=False)
    b = json.dumps(rows["rust"], indent=1, ensure_ascii=False)
    report(a == b, f"{label} (stored row)", None if a == b else diff(a, b))


def main():
    data = seed()
    sessions = {"rails": Session(RAILS, data["email"], data["password"]),
                "rust": Session(RUST, data["email"], data["password"])}
    anonymous = {"rails": Session(RAILS), "rust": Session(RUST)}
    frame = {"Turbo-Frame": "modal"}

    for key in ("one", "two", "three", "three_ordered"):
        tid = data[key]
        get(f"preferences {key}", sessions, f"/templates/{tid}/preferences")
        get(f"preferences {key} (turbo frame)", sessions, f"/templates/{tid}/preferences", frame)
    for key in ("one", "two"):
        tid = data[key]
        get(f"code modal {key}", sessions, f"/templates/{tid}/code_modal")
        get(f"code modal {key} (turbo frame)", sessions, f"/templates/{tid}/code_modal", frame)
    for path in ("preferences", "code_modal"):
        get(f"{path} of another account", sessions, f"/templates/{data['other']}/{path}")
        get(f"{path} of a missing template", sessions, f"/templates/99999999/{path}")
        get(f"{path} signed out", anonymous, f"/templates/{data['two']}/{path}")

    two, three, one = data["two"], data["three"], data["one"]
    pref = lambda key: f"template[preferences][{key}]"  # noqa: E731
    cases = [
        ("bcc", two, [(pref("bcc_completed"), "a@example.com, b@example.com")]),
        ("no change", two, [(pref("require_email_2fa"), "true")]),
        ("booleans", one, [(pref("require_email_2fa"), "false"), (pref("request_email_enabled"), "true"),
                           (pref("shared_link_2fa"), "TRUE")]),
        ("expiration date", two, [(pref("default_expire_at_duration"), "specified_date"),
                                  (pref("default_expire_at"), "2027-05-06T07:08")]),
        ("expiration date with seconds", one, [(pref("default_expire_at"), "2027-11-01 23:30:15")]),
        ("expiration duration", two, [(pref("default_expire_at_duration"), "two_weeks"),
                                      (pref("default_expire_at"), "")]),
        ("completed form", two, [(pref("completed_redirect_url"), "https://example.com/done?a=1&b=<2>"),
                                 (pref("completed_message") + "[body]", ""),
                                 (pref("completed_message") + "[title]", "")]),
        ("completed message", one, [(pref("completed_message") + "[body]", "Thank <you> & bye")]),
        ("email subject", two, [(pref("request_email_subject"), "New <subject>"),
                                (pref("request_email_body"), "<p>Body & more</p>")]),
        ("blank email subject", two, [(pref("request_email_subject"), "  "), (pref("request_email_body"), "")]),
        ("per-party emails ignored", three, [(pref("submitters") + "[][uuid]", "x"),
                                             (pref("submitters") + "[][request_email_subject]", "S")]),
        ("per-party emails", three, [("request_email_per_submitter", "1"),
                                     (pref("submitters") + "[][uuid]", "u1"),
                                     (pref("submitters") + "[][request_email_subject]", "S1"),
                                     (pref("submitters") + "[][request_email_body]", "B1"),
                                     (pref("submitters") + "[][uuid]", "u2"),
                                     (pref("submitters") + "[][request_email_subject]", ""),
                                     (pref("submitters") + "[][request_email_body]", "")]),
        ("link form fields", one, [(pref("link_form_fields") + "[]", "email"),
                                   (pref("link_form_fields") + "[]", ""),
                                   (pref("link_form_fields") + "[]", "name")]),
        ("submitters order", two, [(pref("submitters_order"), "")]),
        ("unpermitted keys", one, [(pref("unknown"), "1"), (pref("bcc_completed") + "[x]", "1"),
                                   ("template[name]", "Renamed")]),
        ("missing template", one, [("other", "1")]),
        ("missing preferences", one, [("template[name]", "x")]),
        ("other account", data["other"], [(pref("bcc_completed"), "x@example.com")]),
    ]
    for label, tid, fields in cases:
        write(f"save preferences: {label}", sessions, tid, "POST", f"/templates/{tid}/preferences", fields)

    for tid, keys in ((two, ["submitter_invitation_email", "submitter_view_invitation_email",
                             "submitter_documents_copy_email", "submitter_completed_email",
                             "submitter_invitation_reminder_email", "unknown", ""]),
                      (three, ["submitter_invitation_email", "submitter_view_invitation_email"])):
        for key in keys:
            write(f"reset preferences {tid} {key or '(none)'}", sessions, tid, "DELETE",
                  f"/templates/{tid}/preferences", [("config_key", key)])
    write("reset preferences of another account", sessions, data["other"], "DELETE",
          f"/templates/{data['other']}/preferences", [("config_key", "submitter_invitation_email")])

    fields = json.loads(row(two)["fields"])
    by_name = {f["name"]: f["uuid"] for f in fields}
    for label, uuid, value in (("add", by_name["Amount"], "true"), ("again", by_name["Company <Ltd>"], "true"),
                               ("remove", by_name["Company <Ltd>"], "false"), ("remove unset", by_name["Name"], "false"),
                               ("other value", by_name["Name"], "maybe"), ("missing field", "nope", "true")):
        write(f"prefillable fields: {label}", sessions, two, "POST", f"/templates/{two}/prefillable_fields",
              [("field_uuid", uuid), ("prefillable", value)])
    write("prefillable fields: missing field, other value", sessions, two, "POST",
          f"/templates/{two}/prefillable_fields", [("field_uuid", "nope"), ("prefillable", "x")])
    write("prefillable fields of another account", sessions, data["other"], "POST",
          f"/templates/{data['other']}/prefillable_fields", [("field_uuid", "x"), ("prefillable", "true")])

    print(f"\n{OKS} ok, {FAILURES} failures")
    sys.exit(1 if FAILURES else 0)


if __name__ == "__main__":
    main()
