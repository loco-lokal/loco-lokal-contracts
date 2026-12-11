#!/usr/bin/env python3
"""Compares `/js/:filename` (`EmbedScriptsController`) on Rails and the Rust server.

    rust/scripts/parity/embed_scripts.py

Needs no seed data. Each request runs against both servers (RAILS_URL, default
http://127.0.0.1:3000, and RUST_URL, default http://127.0.0.1:8080). The status, the
body and the headers below must match exactly; a cookie must not be set by either.
"""

import os
import sys
import urllib.error
import urllib.request

RAILS = os.environ.get("RAILS_URL", "http://127.0.0.1:3000")
RUST = os.environ.get("RUST_URL", "http://127.0.0.1:8080")

HEADERS = ["content-type", "etag", "cache-control"]

PATHS = [
    "/js/form.js",
    "/js/builder.js",
    "/js/form",
    "/js/anything.css",
    "/js/form.js/",
    "/js/form.js?x=1",
    "/js/a%2Eb.js",
    "/js/a%20b.js",
    # Not routed: more than one dot, an empty format, a nested path, no file name.
    "/js/form.min.js",
    "/js/form.",
    "/js/.js",
    "/js/a/b.js",
    "/js/",
]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def fetch(base, method, path, headers=None):
    request = urllib.request.Request(base + path, method=method, headers=headers or {})
    try:
        with OPENER.open(request) as response:
            return response.status, response.headers, response.read()
    except urllib.error.HTTPError as err:
        return err.code, err.headers, err.read()


def summary(result, full_body):
    status, headers, body = result
    out = {"status": status, "set-cookie": headers.get_all("set-cookie")}
    if status in (200, 304):
        out.update({name: headers.get(name) for name in HEADERS})
        out["body"] = body
    elif full_body:
        out["body"] = body
    return out


def compare(label, method, path, headers=None, full_body=True):
    rails = summary(fetch(RAILS, method, path, headers), full_body)
    rust = summary(fetch(RUST, method, path, headers), full_body)
    if rails == rust:
        print(f"ok   {label} [{rails['status']}]")
        return True
    print(f"FAIL {label}")
    for key in sorted(set(rails) | set(rust)):
        if rails.get(key) != rust.get(key):
            print(f"  {key}:\n    rails: {rails.get(key)!r}\n    rust:  {rust.get(key)!r}")
    return False


def main():
    results = []
    for path in PATHS:
        results.append(compare(f"GET {path}", "GET", path))
        results.append(compare(f"HEAD {path}", "HEAD", path))
    results.append(compare("POST /js/form.js", "POST", "/js/form.js"))

    _, headers, _ = fetch(RAILS, "GET", "/js/form.js")
    etag = headers.get("etag")
    if etag:
        results.append(
            compare("GET /js/form.js If-None-Match", "GET", "/js/form.js", {"If-None-Match": etag})
        )
        results.append(
            compare(
                "GET /js/form.js If-None-Match list",
                "GET",
                "/js/form.js",
                {"If-None-Match": f'"x", {etag}'},
            )
        )
    results.append(
        compare(
            "GET /js/form.js with Accept and a session cookie",
            "GET",
            "/js/form.js",
            {"Accept": "application/json", "Cookie": "_docuseal_session=garbage"},
        )
    )

    failures = results.count(False)
    print(f"{len(results) - failures} ok, {failures} failed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
