#!/usr/bin/env python3
"""Compares the webhook requests of Rails and the Rust server.

    rust/scripts/parity/webhooks.py TOKEN TEMPLATE_ID

Starts a capture server on HOOK_HOST:HOOK_PORT (default: this machine's en0 address,
port 4599, reachable from the Rails container and the Rust server) and creates a
webhook URL for all events through the Rails container, so its columns are encrypted
by Rails. Each action then runs on one backend at a time; the captured requests are
compared (body with ids, slugs, uuids and times normalized; content type, user agent
and the custom secret header), every signature is verified with the URL's HMAC secret,
and the `webhook_events`/`webhook_attempts` rows are compared. Both backends must run
their job workers. The webhook URL and the created records are deleted at the end.
"""

import hashlib
import hmac
import json
import os
import re
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer

from compare import RAILS, RUST
from create import DATABASE_URL, rows
from writes import call, check
from signing import Browser, signature_png

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
HOST = os.environ.get("HOOK_HOST") or subprocess.run(
    ["ipconfig", "getifaddr", "en0"], capture_output=True, text=True).stdout.strip()
PORT = int(os.environ.get("HOOK_PORT", "4599"))
CAPTURED = []
HTTPS = {"X-Forwarded-Proto": "https"}  # As behind a TLS proxy, so Rails writes its secure cookies
LOCK = threading.Lock()


class Capture(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
        with LOCK:
            CAPTURED.append({"path": self.path, "headers": dict(self.headers), "body": body})
        status = 500 if self.path.endswith("/fail") else 200
        self.send_response(status)
        self.end_headers()
        self.wfile.write(b"nope" * 40 if status == 500 else b"ok")

    def log_message(self, *args):
        pass


def rails_runner(code):
    out = subprocess.run(
        ["docker", "compose", "-f", "compose.rust-dev.yml", "exec", "-T", "-w", "/app", "rails",
         "bin/rails", "runner", code],
        cwd=ROOT, check=True, capture_output=True, text=True)
    lines = out.stdout.strip().splitlines()
    return lines[-1] if lines else ""


def psql(sql):
    subprocess.run(["psql", DATABASE_URL, "-Atc", sql], check=True, capture_output=True)


def wait_for(count, timeout=20, settle=1.5):
    deadline = time.time() + timeout
    while time.time() < deadline:
        with LOCK:
            if len(CAPTURED) >= count:
                break
        time.sleep(0.3)
    time.sleep(settle)  # anything unexpected
    with LOCK:
        result = list(CAPTURED)
        CAPTURED.clear()
    return result


def mask_ip(value):
    """Rails sees requests from the Docker bridge, the Rust server from localhost."""
    if isinstance(value, dict):
        return {k: ("<ip>" if k == "ip" and v else mask_ip(v)) for k, v in value.items()}
    if isinstance(value, list):
        return [mask_ip(v) for v in value]
    return value


def stabilize(body):
    """Rails reads `submission_events` without an order (physical row order, which drifts
    once rows are deleted), so they are compared in time order. `form.started` is enqueued
    before the same request saves the values (`Submitters::SubmitValues`), so whether its
    `values` include them depends on when the job runs, in either backend."""
    data = body.get("data")
    if isinstance(data, dict):
        if isinstance(data.get("submission_events"), list):
            data["submission_events"].sort(key=lambda e: (e["event_timestamp"], e["event_type"]))
        if body.get("event_type") == "form.started" and "values" in data:
            data["values"] = "<racy>"
    return body


def summarize(requests, hmac_secret):
    result = []
    for r in requests:
        headers = {k.lower(): v for k, v in r["headers"].items()}
        ts, _, digest = headers.get("x-docuseal-signature", "").partition(".")
        expected = hmac.new(hmac_secret.encode(), f"{ts}.{r['body']}".encode(), hashlib.sha256).hexdigest()
        result.append({
            "path": r["path"],
            "content_type": headers.get("content-type"),
            "user_agent": headers.get("user-agent"),
            "custom": headers.get("x-custom"),
            "signature_valid": hmac.compare_digest(expected, digest),
            "body": stabilize(mask_ip(json.loads(r["body"]))),
        })
    return sorted(result, key=lambda r: (r["body"]["event_type"], json.dumps(r["body"], sort_keys=True)))


def webhook_rows(url_id):
    events = rows("webhook_events", "webhook_url_id", [url_id])
    attempts = rows("webhook_attempts", "webhook_event_id", [e["id"] for e in events])
    return {
        "events": sorted((e["event_type"], e["record_type"], e["status"]) for e in events),
        "attempts": sorted((a["attempt"], a["response_status_code"], a["response_body"]) for a in attempts),
    }


def compare(label, url_id, secret, actions, expected, timeout=20, settle=1.5):
    """Runs `actions(base)` on each backend; returns what each created."""
    results, created = {}, {}
    for name, base in (("rails", RAILS), ("rust", RUST)):
        psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN "
             f"(SELECT id FROM webhook_events WHERE webhook_url_id = {url_id})")
        psql(f"DELETE FROM webhook_events WHERE webhook_url_id = {url_id}")
        created[name] = actions(base)
        results[name] = (summarize(wait_for(expected, timeout, settle), secret), webhook_rows(url_id))
    check(label, (0, results["rails"][0]), (0, results["rust"][0]))
    check("  webhook rows", (0, results["rails"][1]), (0, results["rust"][1]))
    return created


def expire_in(seconds):
    """An `expire_at` this many seconds from now, in whole seconds (`expire_at.to_i`)."""
    return datetime.fromtimestamp(int(time.time()) + seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def main():
    token, t = sys.argv[1], int(sys.argv[2])
    server = HTTPServer(("0.0.0.0", PORT), Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    url_id, secret = rails_runner(
        "w = WebhookUrl.create!(account: Account.order(:id).first, "
        f"url: 'http://{HOST}:{PORT}/hook', events: WebhookUrl::EVENTS, "
        "secret: { 'X-Custom' => 'abc' }); puts [w.id, w.hmac_secret].join(' ')"
    ).split(" ")
    url_id = int(url_id)
    cleanup = {"rails": [], "rust": []}
    try:
        def create(base):
            status, body = call(base, token, "POST", "/api/submissions", {
                "template_id": t, "send_email": False,
                "submitters": [{"role": "First Party", "email": "hook@example.com", "name": "Hook"}]})
            assert status == 200, body
            return body[0]
        made = compare("submission.created", url_id, secret, create, 1)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])

        compare("form.viewed", url_id, secret, lambda base: call(
            base, token, "POST", "/api/submitter_form_views",
            {"submitter_slug": made["rails" if base == RAILS else "rust"]["slug"]}), 1)

        # The signing form (`/s/:slug`): view, complete (single party), decline.
        def signer(base):
            name = "rails" if base == RAILS else "rust"
            browser = Browser(base)
            slug = made[name]["slug"]
            body = browser.request("GET", f"/s/{slug}")[1]
            return browser, slug, re.search(r'data-view-token="([^"]+)"', body).group(1)
        signers = {}

        def view(base):
            signers[base] = signer(base)
            browser, slug, token_ = signers[base]
            return browser.request("POST", f"/s/{slug}/view", [("v", token_)])
        compare("form.viewed (signing form)", url_id, secret, view, 1)

        _, template = call(RAILS, token, "GET", f"/api/templates/{t}")
        uuids = {f["name"]: f["uuid"] for f in template["fields"]}

        # A draft save starts the form; completing it in the same request would race the
        # form.started job against the completion in either backend.
        def start(base):
            browser, slug, _ = signers[base]
            return browser.request("POST", f"/s/{slug}", [
                ("_method", "put"), ("authenticity_token", browser.csrf),
                (f"values[{uuids['Full Name']}]", "Hook")], files={})
        compare("form.started", url_id, secret, start, 1)

        def complete(base):
            browser, slug, _ = signers[base]
            upload = browser.request("POST", f"/s/{slug}/upload", [("type", "signature")],
                                     {"file": ("signature.png", "image/png", signature_png())})
            fields = [("_method", "put"), ("authenticity_token", browser.csrf),
                      (f"values[{uuids['Full Name']}]", "Hook"),
                      (f"values[{uuids['Signature']}]", json.loads(upload[1])["uuid"]), ("completed", "true")]
            return browser.request("POST", f"/s/{slug}", fields, files={})
        # `documents` are the result PDFs and `audit_log_url` the audit trail.
        compare("form.completed, submission.completed", url_id, secret, complete, 2)

        declining = compare("submission.created (to decline)", url_id, secret, create, 1)
        for name in declining:
            cleanup[name].append(declining[name]["submission_id"])

        def decline(base):
            browser = Browser(base)
            slug = declining["rails" if base == RAILS else "rust"]["slug"]
            browser.request("GET", f"/s/{slug}")
            return browser.request("POST", f"/s/{slug}/decline",
                                   [("authenticity_token", browser.csrf), ("reason", "No")])
        compare("form.declined", url_id, secret, decline, 1)

        compare("submission.archived", url_id, secret, lambda base: call(
            base, token, "DELETE",
            f"/api/submissions/{made['rails' if base == RAILS else 'rust']['submission_id']}"), 1)

        def clone(base):
            status, body = call(base, token, "POST", f"/api/templates/{t}/clone", {"name": "Hook clone"})
            assert status == 200, body
            return body
        clones = compare("template.created (clone)", url_id, secret, clone, 1)

        compare("template.updated", url_id, secret, lambda base: call(
            base, token, "PUT", f"/api/templates/{clones['rails' if base == RAILS else 'rust']['id']}",
            {"name": "Hook clone renamed"}), 1)

        compare("template.archived", url_id, secret, lambda base: call(
            base, token, "DELETE", f"/api/templates/{clones['rails' if base == RAILS else 'rust']['id']}"), 1)
        for name in clones:
            call(RAILS, token, "DELETE", f"/api/templates/{clones[name]['id']}?permanently=true")

        # `ProcessSubmissionExpiredJob`, scheduled at `expire_at`: Sidekiq's scheduled set in
        # Rails, `rust_jobs.run_at` in the Rust server. Sidekiq polls its scheduled set every
        # few seconds, hence the longer timeouts.
        def create_expiring(base, seconds=3):
            status, body = call(base, token, "POST", "/api/submissions", {
                "template_id": t, "send_email": False, "expire_at": expire_in(seconds),
                "submitters": [{"role": "First Party", "email": "hook@example.com", "name": "Hook"}]})
            assert status == 200, body
            return body[0]
        made = compare("submission.expired (API create)", url_id, secret, create_expiring, 2, timeout=40)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])

        # A new `expire_at` schedules another job; the first one no longer matches and sends
        # nothing.
        def move_expiry(base):
            created = create_expiring(base)
            status, body = call(base, token, "PUT", f"/api/submissions/{created['submission_id']}",
                                {"expire_at": expire_in(6)})
            assert status == 200, body
            return created
        made = compare("submission.expired (API update moves expire_at)", url_id, secret, move_expiry, 2,
                       timeout=40, settle=8)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])

        # Archived, declined or completed before `expire_at`: no `submission.expired`.
        def archive_before_expiry(base):
            created = create_expiring(base)
            call(base, token, "DELETE", f"/api/submissions/{created['submission_id']}")
            return created
        made = compare("no submission.expired after archiving", url_id, secret, archive_before_expiry, 2,
                       settle=15)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])

        def decline_before_expiry(base):
            created = create_expiring(base)
            browser = Browser(base)
            browser.request("GET", f"/s/{created['slug']}")
            browser.request("POST", f"/s/{created['slug']}/decline",
                            [("authenticity_token", browser.csrf), ("reason", "No")])
            return created
        made = compare("no submission.expired after declining", url_id, secret, decline_before_expiry, 2,
                       settle=15)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])

        # The share link (`/d/:slug`) with a template default of a specified date.
        status, shared = call(RAILS, token, "POST", f"/api/templates/{t}/clone", {"name": "Hook expiring link"})
        assert status == 200, shared
        subs = shared["submitters"]
        subs[1]["email"] = "defined-party@example.com"
        status, body = call(RAILS, token, "PUT", f"/api/templates/{shared['id']}",
                            {"shared_link": True, "submitters": subs})
        assert status == 200, body
        wait_for(2)  # template.created, template.updated

        def start_expiring(base):
            psql(f"UPDATE templates SET preferences = '"
                 f'{{"default_expire_at_duration":"specified_date","default_expire_at":"{expire_in(3)}"}}'
                 f"' WHERE id = {shared['id']}")
            browser = Browser(base)
            browser.request("GET", f"/d/{shared['slug']}", headers=HTTPS)
            return browser.request("POST", f"/d/{shared['slug']}", [
                ("_method", "put"), ("authenticity_token", browser.csrf),
                ("submitter[email]", "visitor@example.com")], headers=HTTPS)
        try:
            compare("submission.expired (share link)", url_id, secret, start_expiring, 2, timeout=40)
        finally:
            call(RAILS, token, "DELETE", f"/api/templates/{shared['id']}?permanently=true")
            wait_for(0, timeout=0)

        # A failing endpoint: the first attempt and its error row (retries come minutes later).
        psql("UPDATE webhook_urls SET events = '[\"submission.created\"]' WHERE id = " + str(url_id))
        rails_runner(f"WebhookUrl.find({url_id}).update!(url: 'http://{HOST}:{PORT}/fail')")
        made = compare("failing endpoint", url_id, secret, create, 1)
        for name in made:
            cleanup[name].append(made[name]["submission_id"])
    finally:
        psql(f"DELETE FROM webhook_attempts WHERE webhook_event_id IN "
             f"(SELECT id FROM webhook_events WHERE webhook_url_id = {url_id})")
        psql(f"DELETE FROM webhook_events WHERE webhook_url_id = {url_id}")
        psql(f"DELETE FROM webhook_urls WHERE id = {url_id}")
        for name, ids in cleanup.items():
            for sid in ids:
                call(RAILS, token, "DELETE", f"/api/submissions/{sid}?permanently=true")
        server.shutdown()

    from writes import FAILURES
    sys.exit(1 if FAILURES else 0)


if __name__ == "__main__":
    main()
