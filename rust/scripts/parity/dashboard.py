#!/usr/bin/env python3
"""Compares the dashboard pages of the Rails reference app and the Rust server.

    rust/scripts/parity/dashboard.py

`dashboard_seed.py` (re)creates the "Parity Dashboard" account through psql: users with a
known password, nested folders, templates and submissions in every state the lists show.
Signed in as that user on each backend, the script compares the responses (status,
redirect, page) of:

1. `/` signed out (the landing page, the setup redirect is not exercised), `/manifest.json`
   and `/manifest`, and the sign-in redirects of the other pages;
2. `/`, `/dashboard` and `/templates` (`TemplatesDashboardController`): searches (with the
   matching submissions when no template matches), pages, `limit`, the order cookie, the
   app tour (`?tour=`, a new user, its `show_app_tour` config), many folders (pinned
   default folder, folder pages, an out-of-range page), and a linked testing account with
   shared templates (inline and as the pinned shared folder);
3. the forced two-factor setup redirect (`force_mfa`) and the `dashboard_view` cookie;
4. `/submissions` (`SubmissionsDashboardController`): statuses, every filter, searches,
   pages, `limit`, and values Rails casts (`template_id=abc`, other date formats);
5. `/submissions_filters/:name` in a Turbo frame and as a page, with `with_remove`;
6. `/search`: scopes, filters, the archive, a template filter (another account's, missing),
   pages and `limit`;
7. `ErrorsController`: unrouted paths and methods (404 before the CSRF check), the
   enterprise paths, JSON bodies that do not parse (400, or the failsafe 500 for HTML), and
   the authenticity token from the header, a form field or a JSON body (422 without);
8. that Turbo infinite scroll and the Hotwire Native apps answer 422 on the Rust server.
"""

import http.cookiejar
import os
import sys
import urllib.parse
import urllib.request

import builder
from builder import RAILS, RUST, Session, compare, compare_get, psql, quote, report
import dashboard_seed
from dashboard_seed import AUTHOR_EMAIL, EMAIL, PASSWORD


def set_cookie(session, name, value):
    """Stores a cookie in the session's jar, as the browser's `toggle-cookies` would."""
    processor = next(h for h in session.opener.handlers if isinstance(h, urllib.request.HTTPCookieProcessor))
    host = urllib.parse.urlparse(session.base).hostname
    processor.cookiejar.set_cookie(http.cookiejar.Cookie(
        0, name, value, None, False, host, False, False, "/", True, False, None, False, None, None, {}))


def clear_cookie(session, name):
    processor = next(h for h in session.opener.handlers if isinstance(h, urllib.request.HTTPCookieProcessor))
    host = urllib.parse.urlparse(session.base).hostname
    try:
        processor.cookiejar.clear(host, "/", name)
    except KeyError:
        pass


def gets(label, sessions, paths, headers=None):
    for path in paths:
        compare_get(f"{label} {path}", sessions, path, headers)


def rust_422(sessions, path, headers):
    status, body, _ = sessions["rust"].get(path, headers)
    report(status == 422 and "is not supported yet" in body,
           f"{path} {headers}: 422 not supported yet on Rust", f"  {status} {body[:200]}")


def with_cookie(sessions, name, value, label, paths):
    for s in sessions.values():
        set_cookie(s, name, value)
    gets(label, sessions, paths)
    for s in sessions.values():
        clear_cookie(s, name)


def linked_account(data):
    """A testing account linked to the dashboard account, with a user, and two templates
    of the dashboard account shared with it. Returns the user's email."""
    account_id = data["account_id"]
    email = "parity-dashboard+test@example.com"
    child = builder.psql(
        f"SELECT linked_account_id FROM account_linked_accounts WHERE account_id = {account_id} "
        "AND account_type = 'testing' LIMIT 1")
    if not child:
        child = dashboard_seed.scalar(
            "INSERT INTO accounts (name, timezone, locale, uuid, created_at, updated_at) VALUES "
            "('Parity Dashboard Testing', 'Berlin', 'en-US', gen_random_uuid()::text, now(), now()) RETURNING id")
        psql("INSERT INTO account_linked_accounts (account_id, linked_account_id, account_type, created_at, "
             f"updated_at) VALUES ({account_id}, {child}, 'testing', now(), now())")
    child = int(child)
    dashboard_seed.clear(child)
    dashboard_seed.user(child, email, "Parity", "Testing")
    for key in ("one", "alpha1"):
        psql("INSERT INTO template_sharings (template_id, account_id, ability, created_at, updated_at) "
             f"VALUES ({data['templates'][key]}, {child}, 'manage', now(), now())")
    return child, email


def main():
    data = dashboard_seed.seed()
    account_id, user_id = data["account_id"], data["user_id"]
    t, folders = data["templates"], data["folders"]
    sessions = {"rails": Session(RAILS, EMAIL, PASSWORD), "rust": Session(RUST, EMAIL, PASSWORD)}
    signed_out = {"rails": Session(RAILS), "rust": Session(RUST)}
    frame = {"Turbo-Frame": "modal"}

    # 1. Signed out.
    gets("signed out", signed_out, ["/", "/dashboard", "/manifest.json", "/manifest", "/templates",
                                    "/submissions?status=pending", "/search?q=dash",
                                    "/submissions_filters/status?path=/submissions"])
    compare_get("signed out /manifest (Accept */*)", signed_out, "/manifest", {"Accept": "*/*"})
    compare_get("signed out /manifest (Accept json)", signed_out, "/manifest", {"Accept": "application/json"})
    compare_get("signed out /manifest (Accept html)", signed_out, "/manifest", {"Accept": "text/html"})

    # 2. The template dashboard.
    gets("templates", sessions, [
        "/", "/dashboard", "/templates", "/?page=2", "/?page=0", "/templates?limit=2", "/templates?limit=2&page=2",
        "/templates?limit=0", "/?q=dash", "/?q=DASH+alpha", "/?q=t1", "/?q=zzz", "/?q=first", "/?q=dora",
        "/?q=ned", "/?q=%25", "/?q=_", "/templates?q=dash&page=2", "/?q=dash&limit=1", "/?q=dash&limit=1&page=3",
        "/?tour=true", "/?tour=1", "/?tour=true&limit=1", "/?q=dash&tour=true"])
    for order in ("name", "used_at", "created_at", "bogus"):
        with_cookie(sessions, "dashboard_templates_order", order, f"templates order={order}",
                    ["/", "/templates?limit=2", "/templates?limit=2&page=2"])

    # The app tour of a new user: the manager, then each `show_app_tour` value.
    psql(f"UPDATE users SET created_at = now() WHERE id = {user_id}")
    psql(f"UPDATE templates SET archived_at = now() WHERE account_id = {account_id} "
         f"AND id NOT IN ({t['one']}, {t['two']})")
    gets("new user", sessions, ["/", "/?tour=false", "/?tour=true"])
    for value in ("true", "false"):
        psql(f"DELETE FROM user_configs WHERE user_id = {user_id}")
        psql("INSERT INTO user_configs (user_id, key, value, created_at, updated_at) VALUES "
             f"({user_id}, 'show_app_tour', '{value}', now(), now())")
        gets(f"new user, show_app_tour={value}", sessions, ["/", "/?tour=true"])
    psql(f"DELETE FROM user_configs WHERE user_id = {user_id}")
    psql(f"UPDATE templates SET archived_at = NULL WHERE account_id = {account_id} AND id <> {t['archived']}")
    gets("new user, more templates", sessions, ["/"])
    psql(f"UPDATE users SET created_at = '2024-01-01 09:00:00' WHERE id = {user_id}")

    # Folder counts around SHOW_TEMPLATES_FOLDERS_THRESHOLD, and folder pages.
    for count in (6, 7, 8, 16, 17, 30):
        dashboard_seed.add_folders(data, count)
        gets(f"{count} more folders", sessions, ["/", "/?page=2", "/?page=3", "/?q=dash", "/?q=extra&page=2",
                                                "/?q=extra+1"])
        dashboard_seed.remove_folders(data)
    dashboard_seed.add_folders(data, 30)
    with_cookie(sessions, "dashboard_templates_order", "name", "30 folders order=name", ["/", "/?page=2"])
    with_cookie(sessions, "dashboard_templates_order", "used_at", "30 folders order=used_at", ["/", "/?page=2"])
    dashboard_seed.remove_folders(data)
    # Only the default folder, and no templates at all.
    dashboard_seed.add_templates(data, 13)
    gets("default folder with 16 templates", sessions, ["/", "/?page=2", "/?q=bulk", "/?q=bulk&page=2"])
    dashboard_seed.remove_templates(data)
    psql(f"UPDATE templates SET folder_id = {folders['default']} WHERE account_id = {account_id}")
    gets("templates in the default folder only", sessions, ["/", "/?q=alpha"])
    psql(f"UPDATE templates SET archived_at = now() WHERE account_id = {account_id}")
    gets("only archived templates", sessions, ["/", "/?q=dash", "/submissions"])
    data = dashboard_seed.seed()
    t, folders = data["templates"], data["folders"]

    # A linked testing account with shared templates: inline, then as the pinned folder.
    child, test_email = linked_account(data)
    test_sessions = {"rails": Session(RAILS, test_email, PASSWORD), "rust": Session(RUST, test_email, PASSWORD)}
    gets("testing account (shared inline)", test_sessions, ["/", "/?q=one", "/?q=dash", "/?q=zzz"])
    test_user = int(dashboard_seed.scalar(f"SELECT id FROM users WHERE email = {quote(test_email)}"))
    test_default = dashboard_seed.folder(child, test_user, "Default")
    dashboard_seed.template(child, test_user, test_default, "Dash Testing Own", "2025-06-01 10:00:00")
    gets("testing account (shared folder)", test_sessions, ["/", "/?q=dash"])
    for i in range(9):
        fid = dashboard_seed.folder(child, test_user, f"Dash Testing {i}")
        dashboard_seed.template(child, test_user, fid, f"Dash Testing T{i}", "2025-06-02 10:00:00")
    gets("testing account (pinned folders)", test_sessions, ["/", "/?page=2"])
    dashboard_seed.clear(child)
    psql(f"DELETE FROM template_sharings WHERE account_id = {child}")

    # 3. Forced two-factor setup and the view cookie.
    psql("INSERT INTO account_configs (account_id, key, value, created_at, updated_at) VALUES "
         f"({account_id}, 'force_mfa', 'true', now(), now())")
    gets("force_mfa", sessions, ["/", "/templates"])
    for s in sessions.values():
        s.get("/mfa_setup")  # takes the flash
    psql(f"UPDATE users SET otp_required_for_login = true WHERE id = {user_id}")
    gets("force_mfa with 2FA set up", sessions, ["/"])
    psql(f"UPDATE users SET otp_required_for_login = false WHERE id = {user_id}")
    psql(f"DELETE FROM account_configs WHERE account_id = {account_id}")
    with_cookie(sessions, "dashboard_view", "submissions", "dashboard_view=submissions",
                ["/", "/?status=completed", "/?q=first", "/templates", "/dashboard?page=2"])
    with_cookie(sessions, "dashboard_view", "templates", "dashboard_view=templates", ["/"])

    # 4. The submission list.
    s = data["submissions"]
    gets("submissions", sessions, [
        "/submissions", "/submissions?page=2", "/submissions?page=3", "/submissions?page=0", "/submissions?limit=3",
        "/submissions?limit=3&page=4", "/submissions?status=pending", "/submissions?status=completed",
        "/submissions?status=declined", "/submissions?status=expired", "/submissions?status=sent",
        "/submissions?status=opened", "/submissions?status=partially_completed", "/submissions?status=all",
        "/submissions?status=bogus", "/submissions?status=", "/submissions?q=first", "/submissions?q=dash",
        "/submissions?q=Dora", "/submissions?q=+15551234567", "/submissions?q=custom", "/submissions?q=zzz",
        "/submissions?q=example.com&status=pending", "/submissions?folder=Dash+Alpha",
        "/submissions?folder=Dash+Beta", "/submissions?folder=Dash+Beta+%2F+Dash+Sub", "/submissions?folder=Nope",
        f"/submissions?author={urllib.parse.quote(EMAIL)}", f"/submissions?author={urllib.parse.quote(AUTHOR_EMAIL)}",
        "/submissions?author=nobody%40example.com", f"/submissions?template_id={t['one']}",
        "/submissions?template_id=abc", "/submissions?template_id=12abc",
        "/submissions?created_at_from=2025-03-05&created_at_to=2025-03-09",
        "/submissions?created_at_from=2025-03-05", "/submissions?created_at_to=2025-03-05",
        "/submissions?created_at_from=05.03.2025&created_at_to=2025%2F03%2F09",
        "/submissions?completed_at_from=2025-03-01&completed_at_to=2025-03-31",
        "/submissions?completed_at_from=2025-03-09&completed_at_to=2025-03-09",
        "/submissions?status=sent&folder=Dash+Alpha&author=parity-dashboard%40example.com&created_at_from=2025-03-01"
        "&completed_at_to=2025-03-09&q=zz",
        "/submissions?author=parity-dashboard%40example.com&status=pending&folder=Dash+Alpha",
        "/submissions?status=declined&q=first", "/submissions?status=pending&page=2&limit=2"])
    psql(f"UPDATE submissions SET archived_at = NULL WHERE id = {s['archived']}")
    psql(f"UPDATE templates SET archived_at = NULL WHERE id = {t['archived']}")
    gets("submissions without archived ones", sessions, ["/submissions"])
    psql(f"UPDATE submissions SET archived_at = now() WHERE account_id = {account_id} "
         f"AND id NOT IN ({s['awaiting']}, {s['partial']})")
    gets("two submissions", sessions, ["/submissions", "/submissions?status=pending", "/submissions?q=zzz"])
    psql(f"UPDATE submissions SET archived_at = now() WHERE account_id = {account_id}")
    gets("no active submissions", sessions, ["/submissions", "/submissions?q=first"])
    data = dashboard_seed.seed()
    t, s = data["templates"], data["submissions"]

    # 5. The filter modals.
    for name in ("author", "folder", "status", "completed_at", "created_at"):
        for query in ("path=%2Fsubmissions", "path=%2F&q=x&status=sent&with_remove=true&folder=A",
                      "path=%2Fsearch&scope=submissions&archived=true&completed_at_from=2025-01-02"
                      "&completed_at_to=2025-01-05&created_at_from=2025-02-01&author=parity-dashboard%40example.com"
                      "&with_remove=1",
                      "path=http%3A%2F%2Fexample.com%2Ftemplates%3Fq%3D1&folder=A+%2F+B&status=",
                      f"path=%2Ffolders%2F{data['folders']['alpha']}"):
            compare_get(f"filter {name} (frame) {query}", sessions, f"/submissions_filters/{name}?{query}", frame)
        compare_get(f"filter {name} (page)", sessions, f"/submissions_filters/{name}?path=%2Fsubmissions")
    gets("filters", sessions, ["/submissions_filters/nope?path=%2Fsubmissions",
                               "/submissions_filters/author?path=%2Fsubmissions&author=" + urllib.parse.quote(AUTHOR_EMAIL)])

    # 6. Search.
    other = builder.psql("SELECT id FROM templates WHERE account_id <> "
                         f"{account_id} ORDER BY id LIMIT 1")
    gets("search", sessions, [
        "/search", "/search?q=", "/search?q=+", "/search?q=dash", "/search?q=+dash++one+", "/search?q=zzz",
        "/search?q=dash&scope=submissions", "/search?q=dash&scope=folders", "/search?q=dash&scope=templates",
        "/search?q=first&archived=true", "/search?q=dash&archived=true", "/search?q=dash&archived=false",
        "/search?q=dash&limit=1", "/search?q=dash&limit=1&page=2", "/search?q=dash&scope=submissions&limit=2",
        "/search?q=dash&scope=submissions&limit=2&page=2", "/search?q=dash&scope=folders&limit=1",
        "/search?q=dash&scope=folders&limit=1&page=2", "/search?q=dash&page=9", "/search?q=dash&page=0",
        "/search?q=alpha", "/search?q=beta", "/search?q=sub", "/search?q=nope+folder",
        "/search?q=dash&folder=Dash+Beta", "/search?q=dash&folder=Dash+Alpha&scope=submissions",
        f"/search?q=dash&author={urllib.parse.quote(AUTHOR_EMAIL)}", "/search?q=dash&status=completed",
        "/search?q=dash&status=expired&scope=submissions", "/search?q=first&status=pending",
        "/search?q=dash&created_at_from=2025-03-05&created_at_to=2025-03-09",
        "/search?q=dash&completed_at_from=2025-03-01", f"/search?q=dash&template_id={t['one']}",
        f"/search?q=dash&template_id={t['one']}&scope=submissions", "/search?q=dash&template_id=999999999",
        "/search?q=dash&template_id=abc", "/search?scope=submissions&status=pending"])
    compare_get("search: another account's template", sessions, f"/search?q=dash&template_id={other}")
    gets("search: the flash after the redirect", sessions, ["/templates"])

    # 7. Errors.
    for label, group in (("signed out", signed_out), ("signed in", sessions)):
        gets(f"errors ({label})", group, ["/nope", "/nope.json", "/api/nope", "/templates/archived/nope"])
        compare_get(f"errors ({label}) /nope (Accept json)", group, "/nope", {"Accept": "application/json"})
        compare_get(f"errors ({label}) /nope (Accept html)", group, "/nope", {"Accept": "text/html"})
        for method, path in (("POST", "/nope"), ("POST", "/templates/archived"), ("DELETE", "/search"),
                             ("POST", "/up"), ("POST", "/api/templates/pdf"), ("POST", "/templates/docx")):
            compare(f"errors ({label}) {method} {path}",
                    {name: s.send(method, path, b"", "application/x-www-form-urlencoded")
                     for name, s in group.items()})
        for accept in (None, "*/*", "application/json", "text/html"):
            for method, path in (("POST", "/sign_in"), ("PUT", f"/templates/{t['one']}"),
                                 ("POST", "/templates_upload")):
                headers = {"Accept": accept} if accept else {}
                compare(f"errors ({label}) {method} {path} with a broken JSON body (Accept {accept})",
                        {name: s.send(method, path, b"{bad", "application/json", {**headers, "X-CSRF-Token": "x"})
                         for name, s in group.items()})

    def token_case(label, body, content_type, header=None):
        def run(session):
            saved, session.csrf = session.csrf, header
            body_bytes = body(saved) if callable(body) else body
            result = session.send("POST", f"/templates/{t['one']}/versions", body_bytes, content_type)
            session.csrf = saved
            return result
        compare(f"errors: authenticity token {label}", {name: run(s) for name, s in sessions.items()})
        psql(f"DELETE FROM template_versions WHERE template_id = {t['one']}")

    form = "application/x-www-form-urlencoded"
    token_case("missing", b"", form)
    token_case("wrong header", b"", form, "nope")
    token_case("form field", lambda tok: urllib.parse.urlencode({"authenticity_token": tok}).encode(), form)
    token_case("JSON field", lambda tok: f'{{"authenticity_token": "{tok}"}}'.encode(), "application/json")
    token_case("JSON without one", b'{"a": 1}', "application/json")

    # 8. Not supported yet on the Rust server.
    for path in ("/", "/templates", "/submissions", "/search?q=dash&scope=submissions"):
        rust_422(sessions, path, {"X-Turbo-Infinite-Scroll": "1"})
        rust_422(sessions, path, {"User-Agent": "Hotwire Native iOS"})
    rust_422(sessions, "/submissions_filters/status?path=%2Fsubmissions", {"User-Agent": "Hotwire Native iOS"})
    rust_422(sessions, "/submissions_filters/status?path=%2Ftemplates%2F1", frame)
    rust_422(sessions, "/submissions?created_at_from=March+5", {})

    print(f"\n{builder.FAILURES} failure(s)")
    sys.exit(1 if builder.FAILURES else 0)


if __name__ == "__main__":
    if "HOOK_HOST" not in os.environ:
        os.environ["HOOK_HOST"] = "127.0.0.1"
    main()

