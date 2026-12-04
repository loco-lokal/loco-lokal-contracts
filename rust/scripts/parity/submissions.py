#!/usr/bin/env python3
"""Compares the signed-in submission pages and submitter endpoints of the Rails reference
app and the Rust server.

    rust/scripts/parity/submissions.py TOKEN TEMPLATE_ID

Signed in as seed.rb's `parity-viewer@example.com` on each backend, with submissions
created through the Rails API and signed on the Rails signing form:

1. `GET /submissions/:id` (`SubmissionsController#show`): in progress (with the
   Turbo request header), completed, declined, expiring, archived (pending and
   completed), a single open party, a party of the viewer's own; another account's
   submission, a missing id and signed out. In the Hotwire Native apps the Rust server
   answers 422.
2. `GET /submissions/:id/events` (the event log, as a page and as a Turbo frame) after
   views, starts, completions, emails, a decline, a delegation and a contact change.
3. `GET /submissions/:id/download` (the links and the linked files), before
   completion, and `?combined=true`.
4. `POST /submissions/:id/resend_email` (always denied in this edition).
5. Writes, each on a submission of its own per backend, comparing the response, the
   flash, the stored rows and the webhooks: `DELETE /submissions/:id` (archive, with and
   without a `Referer`; `permanently=true`), `POST /submissions/:id/unarchive` (archived
   and not), `POST /submitters/:id/send_email` (with the Mailpit message and the
   `send_email` event) and `PUT /submitters_resubmit/:id` (the new submission, its
   parties, values, attachments and documents; and the redirects for another user's
   party and an old completion).
6. `GET /submitters/:id/edit` (the edit recipient modal: sent and not, with a custom
   message, as a Turbo frame, a viewer's own, another account's, missing, signed out)
   and `PUT /submitters/:id` (name, email and phone changes with and without a new link,
   a party known only by name, blank values, a custom message, `send_email=1` with the
   Mailpit message, and the parties that cannot be edited); comparing the response, the
   flash and the stored rows. `send_sms=1` answers 422 on the Rust server (Rails has no
   SMS job in this edition and fails after saving).
7. `GET /submitters_autocomplete` with and without `field`, for full-text search (the
   dev database's setting; Rails memoizes it per process, so the plain search is not
   compared here).
8. `GET /submissions/archived` answers 422 on the Rust server (not ported yet), and the
   development-only `SubmissionsDebugController` path answers 404 on both.
"""

import json
import re
import sys
import threading
import time
import urllib.parse
from http.server import HTTPServer

import builder
from builder import RAILS, RUST, Session, psql, psql_json, rails_runner, report, same
from compare import diff
from downloads import files
from emails import mailpit, normalize as mail_normalize
from preview import VIEWER, create, decline, sign, wait_for_audit_trail
from signing import page
import webhooks
from writes import call

SIGNED = re.compile(r"/file/[A-Za-z0-9_=-]+--[0-9a-f]+/")


def norm(text, ids=()):
    """A page or body with per-request values, and the given record ids, normalized."""
    text = SIGNED.sub("/file/SIGNED/", page(text))
    text = builder.SIGNED.sub("SIGNED", text)
    for i, value in enumerate(ids):
        text = re.sub(rf"\b{value}\b", f"ID{i}", text)
    return text


def location(headers, ids=()):
    value = headers.get("Location")
    if not value:
        return None
    value = re.sub(r"https?://[^/]+", "ORIGIN", value)
    value = re.sub(r"/s/[A-Za-z0-9]{14}\b", "/s/SLUG", value)
    for i, record_id in enumerate(ids):
        value = re.sub(rf"\b{record_id}\b", f"ID{i}", value)
    return value


def compare(label, results, ids=None, body=norm):
    """`results[name] = (status, body, headers)`; `ids[name]` lists the record ids to
    normalize in that backend's response."""
    ids = ids or {"rails": (), "rust": ()}
    (s1, b1, h1), (s2, b2, h2) = results["rails"], results["rust"]
    a, b = body(b1, ids["rails"]), body(b2, ids["rust"])
    l1, l2 = location(h1, ids["rails"]), location(h2, ids["rust"])
    t1, t2 = h1.get("Content-Type"), h2.get("Content-Type")
    ok = s1 == s2 and l1 == l2 and a == b and t1 == t2
    detail = None
    if not ok:
        detail = f"  rails {s1} {l1} {t1}\n  rust  {s2} {l2} {t2}"
        if a != b:
            detail += "\n" + diff(a, b)
    report(ok, f"{label} [{s1}]", detail)


def compare_get(label, sessions, path, headers=None, body=norm):
    compare(label, {name: s.get(path, headers) for name, s in sessions.items()}, body=body)


def unsupported(label, sessions, method, path, headers=None):
    rails = sessions["rails"].send(method, path, headers=headers)
    rust = sessions["rust"].send(method, path, headers=headers)
    report(rust[0] == 422 and "not supported yet" in rust[1],
           f"{label} [rails {rails[0]}, rust {rust[0]} not supported yet]",
           None if rust[0] == 422 else rust[1][:300])


def flash(session):
    _, body, _ = session.get("/templates/archived")
    match = re.search(r'<div class="alert[^"]*"[^>]*>(.*?)</div>', body, re.S)
    return match and re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", match.group(1))).strip()


def submission_rows(submission_id):
    """The submission, its parties, events and attachments, without ids and times."""
    return psql_json(
        "SELECT json_build_object("
        "'submission', (SELECT row_to_json(r) FROM (SELECT name, source, submitters_order, "
        "archived_at IS NOT NULL AS archived, template_fields, template_schema, template_submitters, "
        "preferences, variables, variables_schema, expire_at, completed_at IS NOT NULL AS completed "
        f"FROM submissions WHERE id = {submission_id}) r), "
        "'submitters', (SELECT coalesce(json_agg(r ORDER BY r.uuid, r.email), '[]') FROM (SELECT uuid, email, "
        "phone, name, values, preferences, metadata, sent_at IS NOT NULL AS sent, completed_at IS NOT NULL "
        f"AS completed, external_id FROM submitters WHERE submission_id = {submission_id}) r), "
        "'events', (SELECT coalesce(json_agg(r ORDER BY r.event_type), '[]') FROM (SELECT e.event_type, "
        f"e.data FROM submission_events e WHERE e.submission_id = {submission_id}) r), "
        "'versions', (SELECT coalesce(json_agg(r ORDER BY r.email), '[]') FROM (SELECT v.email, v.name, "
        "v.phone FROM submitter_versions v JOIN submitters s ON s.id = v.submitter_id "
        f"WHERE s.submission_id = {submission_id}) r), "
        "'attachments', (SELECT coalesce(json_agg(r ORDER BY r.record_type, r.name, r.uuid), '[]') FROM ("
        "SELECT a.record_type, a.name, a.uuid, a.blob_id FROM active_storage_attachments a "
        f"WHERE (a.record_type = 'Submission' AND a.record_id = {submission_id}) OR (a.record_type = "
        f"'Submitter' AND a.record_id IN (SELECT id FROM submitters WHERE submission_id = {submission_id}))) r))")


def scrub(value):
    text = json.dumps(value, ensure_ascii=False)
    text = re.sub(r"[A-Za-z0-9]{14}(?=\")", "SLUG", text)
    text = builder.TIME.sub("<time>", text)
    return json.loads(text)


def pair(token, template_id, parties, **extra):
    """Two identical submissions: one for each backend's write."""
    return {name: create(token, template_id, parties, **extra) for name in ("rails", "rust")}


def main():
    token, template_id = sys.argv[1], int(sys.argv[2])
    status, template = call(RAILS, token, "GET", f"/api/templates/{template_id}")
    assert status == 200, template
    fields = {f["name"]: f["uuid"] for f in template["fields"]}
    account_id = int(psql(f"SELECT account_id FROM templates WHERE id = {template_id}"))

    sessions = {"rails": Session(RAILS, *VIEWER), "rust": Session(RUST, *VIEWER)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    for s in signed_out.values():
        s.request("GET", "/sign_in")

    first = {"role": "First Party", "email": "subs-first@example.com", "name": "Ann First"}
    second = {"role": "Second Party", "email": "subs-second@example.com", "phone": "+15551234567"}

    # Another account's submission.
    other_id = int(rails_runner(
        "a = Account.find_or_create_by!(name: 'Parity Submissions Other') { |x| x.timezone = 'UTC'; "
        "x.locale = 'en-US' }; t = Template.find(%d); s = Submission.create!(account: a, source: :api, "
        "template_submitters: t.submitters, template_fields: t.fields, template_schema: t.schema); "
        "s.submitters.create!(uuid: t.submitters.first['uuid'], email: 'other@example.com', account: a); "
        "puts s.id" % template_id))

    # 1-3. Pages of a submission in progress, then completed.
    created, submission = create(token, template_id, [first, second])
    sid = submission["id"]
    compare_get("download before completion", sessions, f"/submissions/{sid}/download")
    sign(created[0], [(fields["Full Name"], "Ann First"), (fields["Start Date"], "2026-03-04"),
                      (fields["Plan"], "Pro")], fields["Signature"])
    time.sleep(3)
    compare_get("show in progress", sessions, f"/submissions/{sid}")
    compare_get("show in progress (Turbo request)", sessions, f"/submissions/{sid}",
                headers={"X-Turbo-Request-Id": "1"})
    compare_get("events in progress", sessions, f"/submissions/{sid}/events")
    compare_get("events in progress (Turbo frame)", sessions, f"/submissions/{sid}/events",
                headers={"Turbo-Frame": "modal"})
    rails_dl, rust_dl = (sessions[n].get(f"/submissions/{sid}/download") for n in ("rails", "rust"))
    compare("download in progress", {"rails": rails_dl, "rust": rust_dl},
            body=lambda t, _: SIGNED.sub("/file/SIGNED/", t))
    same("download in progress: files", files(rails_dl[1]), files(rust_dl[1]))
    compare_get("download combined in progress", sessions, f"/submissions/{sid}/download?combined=true")

    sign(created[1], [(fields["Approver"], "Bob Stone")], fields["Countersignature"])
    wait_for_audit_trail(sid)
    compare_get("show completed", sessions, f"/submissions/{sid}")
    compare_get("events completed", sessions, f"/submissions/{sid}/events")
    rails_dl, rust_dl = (sessions[n].get(f"/submissions/{sid}/download") for n in ("rails", "rust"))
    compare("download completed", {"rails": rails_dl, "rust": rust_dl},
            body=lambda t, _: SIGNED.sub("/file/SIGNED/", t))
    same("download completed: files", files(rails_dl[1]), files(rust_dl[1]))
    compare_get("download combined (not enabled)", sessions, f"/submissions/{sid}/download?combined=true")
    call(RAILS, token, "DELETE", f"/api/submissions/{sid}")
    compare_get("show completed and archived", sessions, f"/submissions/{sid}")

    declined, declined_submission = create(token, template_id, [first, second])
    decline(declined[1], "Not my contract.\n\nPlease <check> the name.")
    time.sleep(2)
    compare_get("show declined", sessions, f"/submissions/{declined_submission['id']}")
    compare_get("events declined", sessions, f"/submissions/{declined_submission['id']}/events")

    expiring, expiring_submission = create(token, template_id, [first, second], expire_at="2099-01-02 10:00:00 UTC")
    compare_get("show expiring", sessions, f"/submissions/{expiring_submission['id']}")
    call(RAILS, token, "DELETE", f"/api/submissions/{expiring_submission['id']}")
    compare_get("show archived in progress", sessions, f"/submissions/{expiring_submission['id']}")

    single, single_submission = create(token, template_id, [{**first, "email": "subs-single@example.com"}])
    compare_get("show single open party", sessions, f"/submissions/{single_submission['id']}")
    own, own_submission = create(token, template_id, [{**first, "email": VIEWER[0]}, second])
    call(RAILS, token, "PUT", f"/api/submitters/{own[0]['id']}", {"completed": True})
    time.sleep(3)
    compare_get("show with the viewer's own completed party", sessions, f"/submissions/{own_submission['id']}")

    # Events: emails, a delegation and contact changes (submitter_versions).
    evented, evented_submission = create(token, template_id, [first, second], send_email=True)
    time.sleep(3)
    psql("INSERT INTO submitter_versions (submitter_id, slug, email, name, phone, created_at, updated_at) "
         f"VALUES ({evented[1]['id']}, 'oldslugoldslug', 'old-second@example.com', 'Old <Name>', NULL, "
         "(now() AT TIME ZONE 'utc') + interval '1 hour', now())")
    psql("INSERT INTO submission_events (submission_id, submitter_id, event_type, event_timestamp, data, "
         f"account_id, created_at, updated_at) VALUES ({evented_submission['id']}, {evented[1]['id']}, "
         "'delegate_form', now() AT TIME ZONE 'utc', '{\"email\": \"new@example.com\"}', "
         f"{account_id}, now(), now()), ({evented_submission['id']}, {evented[1]['id']}, 'send_sms', "
         "now() AT TIME ZONE 'utc', '{\"phone\": \"+15550001111\"}', "
         f"{account_id}, now(), now()), ({evented_submission['id']}, {evented[0]['id']}, 'view_form', "
         "now() AT TIME ZONE 'utc', '{\"ua\": \"Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)\"}', "
         f"{account_id}, now(), now()), ({evented_submission['id']}, {evented[0]['id']}, 'start_form', "
         "now() AT TIME ZONE 'utc', '{\"ua\": \"Mozilla/5.0 (Linux; Android 14; SM-X710)\"}', "
         f"{account_id}, now(), now())")
    compare_get("events with emails, versions and devices", sessions,
                f"/submissions/{evented_submission['id']}/events")

    # Authorization.
    for label, path in (("show", "/submissions/{}"), ("events", "/submissions/{}/events"),
                        ("download", "/submissions/{}/download")):
        compare_get(f"{label}: missing", sessions, path.format(999999999))
        compare_get(f"{label}: not a number", sessions, path.format("abc"))
        results = {}
        for name, s in sessions.items():
            response = s.get(path.format(other_id))
            results[name] = (response[0], flash(s) or "", response[2])
        compare(f"{label}: another account's submission", results, body=lambda t, _: t)
        compare_get(f"{label}: signed out", signed_out, path.format(sid))
    unsupported("show in the Hotwire Native apps", sessions, "GET", f"/submissions/{sid}",
                headers={"User-Agent": "Hotwire Native iOS"})
    unsupported("archived submissions", sessions, "GET", "/submissions/archived")
    compare_get("debug: development only", sessions, f"/s/{created[0]['slug']}/debug")

    # 4. Resending the emails.
    for label, target in (("found", sid), ("missing", 999999999)):
        results = {}
        for name, s in sessions.items():
            response = s.form("POST", f"/submissions/{target}/resend_email", [])
            results[name] = (response[0], flash(s) or "", response[2])
        compare(f"resend emails: {label}", results, body=lambda t, _: t)

    # 5. Writes, with a webhook URL for the submission events.
    server = HTTPServer(("0.0.0.0", webhooks.PORT), webhooks.Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url_id, secret = rails_runner(
        f"w = WebhookUrl.create!(account: Account.find({account_id}), "
        f"url: 'http://{webhooks.HOST}:{webhooks.PORT}/hook', "
        "events: %w[submission.archived submission.created]); puts [w.id, w.hmac_secret].join(' ')"
    ).split(" ")
    try:
        writes(token, template_id, fields, sessions, first, second, secret)
    finally:
        psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN (SELECT id FROM webhook_events "
             f"WHERE webhook_url_id = {int(url_id)})")
        psql(f"DELETE FROM webhook_events WHERE webhook_url_id = {int(url_id)}")
        psql(f"DELETE FROM webhook_urls WHERE id = {int(url_id)}")
        server.shutdown()

    # 6. Editing recipients.
    edit_pages(token, template_id, fields, sessions, signed_out, first, second, other_id)
    mailpit("DELETE", "/api/v1/messages")
    edits(token, template_id, fields, sessions, first, second)

    # 7. Autocomplete.
    for query in ("", "?q=", "?q=subs", "?q=ann", "?q=%2B1555", "?field=email&q=subs",
                  "?field=email&q=SUBS-F", "?field=name&q=an", "?field=name&q=Ann+Fi",
                  "?field=name&q=ann+first", "?field=phone&q=1555", "?field=phone&q=55",
                  "?field=email&q=", "?field=email&q=%25", "?field=email&q=a-.b",
                  "?field=other&q=subs", "?field=email&q[]=x"):
        compare_get(f"autocomplete {query or '(no params)'}", sessions, f"/submitters_autocomplete{query}",
                    body=lambda t, _: json.dumps(sorted(json.loads(t), key=json.dumps))
                    if t.startswith("[") else norm(t))
    compare_get("autocomplete signed out", signed_out, "/submitters_autocomplete?q=subs")

    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


def run_pair(label, created, action, snapshot, hook_secret=None, expected_hooks=0, ids=None):
    """`action(name, session, created_for_backend)` on each backend's own records; compares
    the responses (with each backend's ids normalized), the flash, `snapshot(created)` and
    the webhooks."""
    results, snaps, hooks = {}, {}, {}
    for name in ("rails", "rust"):
        if hook_secret:
            webhooks.wait_for(0, timeout=0)
        status, body, headers, session = action(name, created[name])
        results[name] = (status, body + "\nFLASH " + str(flash(session)), headers)
        time.sleep(0.5)
        snaps[name] = snapshot(created[name])
        if hook_secret:
            hooks[name] = webhooks.summarize(webhooks.wait_for(expected_hooks), hook_secret)
    compare(label, results, ids)
    same(f"  {label}: stored rows", scrub(snaps["rails"]), scrub(snaps["rust"]))
    if hook_secret:
        def normalize(value, n):
            if isinstance(value, dict):
                return {k: normalize(v, n) for k, v in value.items()}
            if isinstance(value, list):
                return [normalize(v, n) for v in value]
            if isinstance(value, int) and value in ids[n]:
                return f"ID{ids[n].index(value)}"
            if isinstance(value, str):
                for i, record_id in enumerate(ids[n]):
                    value = re.sub(rf"\b{record_id}\b", f"ID{i}", value)
                return re.sub(r"[A-Za-z0-9]{14}$", "SLUG", value)
            return value

        counts = {n: len(h) for n, h in hooks.items()}
        report(counts == {"rails": expected_hooks, "rust": expected_hooks},
               f"  {label}: {expected_hooks} webhook(s) on each", str(counts))
        hooks = {n: builder.scrub_hooks(h) for n, h in hooks.items()}
        same(f"  {label}: webhooks", normalize(hooks["rails"], "rails"), normalize(hooks["rust"], "rust"))


def writes(token, template_id, fields, sessions, first, second, secret):
    def ids_of(created):
        return {n: (c[1]["id"], *(s["id"] for s in c[0])) for n, c in created.items()}

    def submission_id(c):
        return c[1]["id"]

    # Archive, with a Referer on this host, without one, and permanently.
    for label, headers in (("archive, back to the referer", {"Referer": "http://localhost:8080/templates/archived?x=1"}),
                           ("archive, no referer", {}),
                           ("archive, foreign referer", {"Referer": "https://example.org/x"})):
        created = pair(token, template_id, [first, second])
        run_pair(label, created,
                 lambda name, c, h=headers: (*sessions[name].form(
                     "DELETE", f"/submissions/{submission_id(c)}", [], {
                         k: re.sub(r"localhost:\d+", urllib.parse.urlparse(sessions[name].base).netloc, v)
                         for k, v in h.items()}), sessions[name]),
                 lambda c: submission_rows(submission_id(c)), secret, 1, ids_of(created))
    created = pair(token, template_id, [first, second])
    run_pair("delete permanently", created,
             lambda name, c: (*sessions[name].form("DELETE", f"/submissions/{submission_id(c)}",
                                                   [("permanently", "true")]), sessions[name]),
             lambda c: psql_json(f"SELECT json_build_object('submissions', (SELECT count(*) FROM submissions "
                                 f"WHERE id = {submission_id(c)}), 'submitters', (SELECT count(*) FROM "
                                 f"submitters WHERE submission_id = {submission_id(c)}))"),
             secret, 0, ids_of(created))

    # Unarchive: archived, and not archived (nothing is written).
    created = pair(token, template_id, [first, second])
    for c in created.values():
        call(RAILS, token, "DELETE", f"/api/submissions/{submission_id(c)}")
    run_pair("unarchive", created,
             lambda name, c: (*sessions[name].form("POST", f"/submissions/{submission_id(c)}/unarchive", []),
                              sessions[name]),
             lambda c: submission_rows(submission_id(c)), ids=ids_of(created))
    created = pair(token, template_id, [first, second])
    before = {n: psql(f"SELECT updated_at FROM submissions WHERE id = {submission_id(c)}") for n, c in created.items()}
    run_pair("unarchive, not archived", created,
             lambda name, c: (*sessions[name].form("POST", f"/submissions/{submission_id(c)}/unarchive", []),
                              sessions[name]),
             lambda c: submission_rows(submission_id(c)), ids=ids_of(created))
    after = {n: psql(f"SELECT updated_at FROM submissions WHERE id = {submission_id(c)}") for n, c in created.items()}
    report(before == after, "  unarchive, not archived: updated_at unchanged on both")
    for label, target in (("missing", 999999999),):
        compare(f"unarchive: {label}", {n: s.form("POST", f"/submissions/{target}/unarchive", [])
                                       for n, s in sessions.items()})

    # Sending the invitation email again.
    mailpit("DELETE", "/api/v1/messages")
    created = pair(token, template_id, [first, second])
    mails = {}

    def send_email(name, c):
        mailpit("DELETE", "/api/v1/messages")
        response = sessions[name].form("POST", f"/submitters/{c[0][1]['id']}/send_email", [],
                                       {"Referer": sessions[name].base + f"/submissions/{submission_id(c)}"})
        deadline = time.time() + 20
        while time.time() < deadline and mailpit("GET", "/api/v1/messages")["total"] < 1:
            time.sleep(0.5)
        time.sleep(1)
        listing = mailpit("GET", "/api/v1/messages")["messages"]
        mails[name] = [{"subject": m["Subject"], "to": m["To"],
                        "text": mail_normalize(mailpit("GET", f"/api/v1/message/{m['ID']}")["Text"])}
                       for m in listing]
        return (*response, sessions[name])

    run_pair("send email", created, send_email, lambda c: submission_rows(submission_id(c)),
             ids=ids_of(created))
    same("  send email: messages", mails["rails"], mails["rust"])
    compare("send email: missing", {n: s.form("POST", "/submitters/999999999/send_email", [])
                                   for n, s in sessions.items()})

    # Resubmitting the viewer's own completed party.
    own_party = {**first, "email": VIEWER[0]}
    created = pair(token, template_id, [own_party, second])
    for c in created.values():
        call(RAILS, token, "PUT", f"/api/submitters/{c[0][0]['id']}",
             {"completed": True, "values": {"Full Name": "Viewer Own", "Plan": "Pro"}})
    time.sleep(3)
    new_ids = {}

    def resubmit(name, c):
        response = sessions[name].form("PUT", f"/submitters_resubmit/{c[0][0]['id']}", [])
        slug = (response[2].get("Location") or "").rsplit("/", 1)[-1]
        new_ids[name] = psql(f"SELECT submission_id FROM submitters WHERE slug = '{slug}'")
        return (*response, sessions[name])

    run_pair("resubmit", created, resubmit, lambda c: None, ids=ids_of(created))
    same("  resubmit: the new submission",
         scrub(submission_rows(int(new_ids["rails"] or 0))), scrub(submission_rows(int(new_ids["rust"] or 0))))
    report(bool(new_ids["rails"]) and new_ids["rails"] != new_ids["rust"], "  resubmit: created on both")

    created = pair(token, template_id, [first, second])
    for c in created.values():
        call(RAILS, token, "PUT", f"/api/submitters/{c[0][0]['id']}", {"completed": True})
    run_pair("resubmit another user's party", created,
             lambda name, c: (*sessions[name].form("PUT", f"/submitters_resubmit/{c[0][0]['id']}", []),
                              sessions[name]),
             lambda c: psql(f"SELECT count(*) FROM submissions WHERE created_at > now() - interval '1 minute' "
                            f"AND template_id = {template_id} AND created_by_user_id = (SELECT id FROM users "
                            f"WHERE email = '{VIEWER[0]}')"), ids=ids_of(created))
    created = pair(token, template_id, [own_party, second])
    for c in created.values():
        call(RAILS, token, "PUT", f"/api/submitters/{c[0][0]['id']}", {"completed": True})
        psql(f"UPDATE submitters SET completed_at = completed_at - interval '40 days' WHERE id = {c[0][0]['id']}")
    run_pair("resubmit an old completion", created,
             lambda name, c: (*sessions[name].form("PUT", f"/submitters_resubmit/{c[0][0]['id']}", []),
                              sessions[name]),
             lambda c: None, ids=ids_of(created))
    compare("resubmit: missing", {n: s.form("PUT", "/submitters_resubmit/999999999", [])
                                 for n, s in sessions.items()})


MESSAGE_FIELD = re.compile(r"message_field_[0-9a-f]{6}")


def edit_norm(text, ids=()):
    return MESSAGE_FIELD.sub("message_field_X", norm(text, ids))


def edit_pages(token, template_id, fields, sessions, signed_out, first, second, other_id):
    created, _ = create(token, template_id, [first, second])
    compare_get("edit recipient (not sent)", sessions, f"/submitters/{created[1]['id']}/edit", body=edit_norm)
    compare_get("edit recipient (Turbo frame)", sessions, f"/submitters/{created[1]['id']}/edit",
                headers={"Turbo-Frame": "modal"}, body=edit_norm)
    sent, _ = create(token, template_id, [first, {"role": "Second Party", "name": "Only <Name>"}],
                     send_email=True, message={"subject": "Custom & subject", "body": "Hello **there**\n\n{{submitter.link}}"})
    time.sleep(2)
    compare_get("edit recipient (sent, custom message)", sessions, f"/submitters/{sent[0]['id']}/edit", body=edit_norm)
    compare_get("edit recipient (name only)", sessions, f"/submitters/{sent[1]['id']}/edit", body=edit_norm)
    own, _ = create(token, template_id, [{**first, "email": VIEWER[0]}, second])
    compare_get("edit recipient (the viewer's own party)", sessions, f"/submitters/{own[0]['id']}/edit",
                body=edit_norm)
    other_submitter = int(psql(f"SELECT id FROM submitters WHERE submission_id = {other_id} LIMIT 1"))
    results = {}
    for name, s in sessions.items():
        response = s.get(f"/submitters/{other_submitter}/edit")
        results[name] = (response[0], flash(s) or "", response[2])
    compare("edit recipient: another account's party", results, body=lambda t, _: t)
    compare_get("edit recipient: missing", sessions, "/submitters/999999999/edit")
    compare_get("edit recipient: signed out", signed_out, f"/submitters/{created[1]['id']}/edit")
    unsupported("edit recipient in the Hotwire Native apps", sessions, "GET",
                f"/submitters/{created[1]['id']}/edit", headers={"User-Agent": "Hotwire Native iOS"})


def edits(token, template_id, fields, sessions, first, second):
    def ids_of(created):
        return {n: (c[1]["id"], *(s["id"] for s in c[0])) for n, c in created.items()}

    def rows(c):
        stored = submission_rows(c[1]["id"])
        # The documents of completed parties are generated per record.
        for a in stored.get("attachments") or []:
            a.pop("uuid", None), a.pop("blob_id", None)
        return {"rows": stored,
                "messages": psql_json("SELECT coalesce(json_agg(json_build_object('subject', subject, "
                                      "'body', body) ORDER BY id), '[]') FROM email_messages WHERE uuid IN "
                                      "(SELECT preferences::json->>'email_message_uuid' FROM submitters "
                                      f"WHERE submission_id = {c[1]['id']})")}

    def update(index, pairs, referer=True):
        def action(name, c):
            headers = {"Referer": sessions[name].base + f"/submissions/{c[1]['id']}"} if referer else {}
            return (*sessions[name].form("PUT", f"/submitters/{c[0][index]['id']}", pairs, headers),
                    sessions[name])
        return action

    prefilled = {**first, "values": {"Full Name": "Ann Prefilled", "Plan": "Pro"}}
    cases = [
        ("update name only (same link)", [prefilled, second], 0,
         [("submitter[name]", "  Ann Renamed "), ("submitter[email]", first["email"]),
          ("submitter[phone]", "")], True),
        ("update email (new link, version)", [prefilled, second], 0,
         [("submitter[name]", "Ann First"), ("submitter[email]", " New-First@Example.com "),
          ("submitter[phone]", "")], True),
        ("update email with a typo", [prefilled, second], 0,
         [("submitter[email]", "ann@gmial.com")], False),
        ("update phone (new link, version)", [first, second], 1,
         [("submitter[email]", second["email"]), ("submitter[phone]", "+1 (555) 999-0000")], True),
        ("update the name of a party known by name", [first, {"role": "Second Party", "name": "Bo"}], 1,
         [("submitter[name]", "Bo Renamed"), ("submitter[email]", ""), ("submitter[phone]", "")], True),
        ("update with blank values", [first, second], 0,
         [("submitter[name]", " "), ("submitter[email]", ""), ("submitter[phone]", "")], True),
        ("update with only unknown keys", [first, second], 0, [("submitter[role]", "x")], True),
        ("update with a custom message", [first, second], 0,
         [("submitter[name]", "Ann First"), ("is_custom_message", "1"), ("subject", " Please sign "),
          ("body", "Hi {{submitter.link}}")], True),
        ("update with a message but no custom flag", [first, second], 0,
         [("submitter[name]", "Ann First"), ("is_custom_message", "0"), ("subject", "Ignored"),
          ("body", "Ignored")], True),
        ("update with a blank custom message", [first, second], 0,
         [("submitter[name]", "Ann First"), ("is_custom_message", "1"), ("subject", ""), ("body", "")], True),
    ]
    for label, parties, index, pairs, referer in cases:
        created = pair(token, template_id, parties)
        run_pair(label, created, update(index, pairs, referer), rows, ids=ids_of(created))

    # Not editable.
    created = pair(token, template_id, [first, second])
    for c in created.values():
        call(RAILS, token, "PUT", f"/api/submitters/{c[0][0]['id']}", {"completed": True})
    time.sleep(2)
    run_pair("update a completed party", created, update(0, [("submitter[name]", "X")]), rows, ids=ids_of(created))
    created = pair(token, template_id, [first, second])
    for c in created.values():
        call(RAILS, token, "DELETE", f"/api/submissions/{c[1]['id']}")
    run_pair("update in an archived submission", created, update(1, [("submitter[name]", "X")]), rows,
             ids=ids_of(created))
    created = pair(token, template_id, [first, second])
    for c in created.values():
        psql("INSERT INTO submission_events (submission_id, submitter_id, event_type, event_timestamp, data, "
             f"account_id, created_at, updated_at) SELECT submission_id, id, 'start_form', now(), '{{}}', "
             f"account_id, now(), now() FROM submitters WHERE id = {c[0][1]['id']}")
    run_pair("update a started party", created, update(1, [("submitter[name]", "X")]), rows, ids=ids_of(created))
    created = pair(token, template_id, [first, second], expire_at="2020-01-02 10:00:00 UTC")
    run_pair("update in an expired submission", created, update(1, [("submitter[name]", "X")]), rows,
             ids=ids_of(created))

    # Sending the invitation again.
    created = pair(token, template_id, [first, second])
    mails = {}

    def send(name, c):
        mailpit("DELETE", "/api/v1/messages")
        response = update(0, [("submitter[name]", "Ann Again"), ("send_email", "1")])(name, c)
        deadline = time.time() + 20
        while time.time() < deadline and mailpit("GET", "/api/v1/messages")["total"] < 1:
            time.sleep(0.5)
        time.sleep(1)
        listing = mailpit("GET", "/api/v1/messages")["messages"]
        mails[name] = [{"subject": m["Subject"], "to": m["To"],
                        "text": mail_normalize(mailpit("GET", f"/api/v1/message/{m['ID']}")["Text"])}
                       for m in listing]
        return response

    run_pair("update and send the email again", created, send, rows, ids=ids_of(created))
    same("  update and send the email again: messages", mails["rails"], mails["rust"])

    # Errors.
    created = pair(token, template_id, [first, second])
    compare("update without submitter params",
            {n: sessions[n].form("PUT", f"/submitters/{c[0][0]['id']}", [("x", "1")])
             for n, c in created.items()}, ids_of(created))
    compare("update: missing", {n: s.form("PUT", "/submitters/999999999", [("submitter[name]", "x")])
                                for n, s in sessions.items()})
    created, _ = create(token, template_id, [first, second])
    rust = sessions["rust"].form("PUT", f"/submitters/{created[1]['id']}",
                                 [("submitter[name]", "X"), ("send_sms", "1")])
    report(rust[0] == 422 and "not supported yet" in rust[1],
           f"update with send_sms=1 [rust {rust[0]} not supported yet]", rust[1][:300])


if __name__ == "__main__":
    main()
