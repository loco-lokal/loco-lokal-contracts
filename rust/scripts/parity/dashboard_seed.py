#!/usr/bin/env python3
"""Seeds dashboard.py's account through psql (no Rails runner needed).

`seed()` (re)creates the "Parity Dashboard" account: two users with known passwords, a
folder tree, templates (one archived), submissions in every state the dashboard
distinguishes, and search entries. Everything of the account is deleted and inserted
again on each run, so the rows are always the same. Returns the ids as a dict.

The search entries are built with `to_tsvector('simple', …)` rather than with
`SearchEntries.build_tsvector`, so searches match the same rows on both servers but not
necessarily the rows Rails' own indexer would produce.
"""

import json
import uuid

from builder import psql, quote

EMAIL = "parity-dashboard@example.com"
AUTHOR_EMAIL = "parity-dashboard-author+x@example.com"
PASSWORD = "parity-dashboard-password"
# bcrypt (cost 12) of PASSWORD; Devise has no pepper here.
PASSWORD_HASH = "$2a$12$DjfxYM3BvvEew8VSAATUWOFXgzubXWR07u/X3RRugEMTk5AIbYfZO"
ACCOUNT = "Parity Dashboard"

PARTY_1 = "d1a5b0c4-0000-4000-8000-000000000001"
PARTY_2 = "d1a5b0c4-0000-4000-8000-000000000002"
SINGLE = [{"name": "First Party", "uuid": PARTY_1}]
DOUBLE = [{"name": "First Party", "uuid": PARTY_1}, {"name": "Second Party", "uuid": PARTY_2}]


def scalar(sql):
    return psql(sql).split("\n")[0]


def slug():
    return uuid.uuid4().hex[:14]


def clear(account_id):
    subs = f"SELECT id FROM submissions WHERE account_id = {account_id}"
    psql(f"""
        DELETE FROM search_entries WHERE account_id = {account_id};
        DELETE FROM submission_events WHERE submission_id IN ({subs});
        DELETE FROM submitters WHERE submission_id IN ({subs});
        DELETE FROM submissions WHERE account_id = {account_id};
        DELETE FROM template_accesses WHERE template_id IN (SELECT id FROM templates WHERE account_id = {account_id});
        DELETE FROM template_sharings WHERE template_id IN (SELECT id FROM templates WHERE account_id = {account_id});
        DELETE FROM template_versions WHERE template_id IN (SELECT id FROM templates WHERE account_id = {account_id});
        DELETE FROM templates WHERE account_id = {account_id};
        DELETE FROM template_folders WHERE account_id = {account_id} AND parent_folder_id IS NOT NULL;
        DELETE FROM template_folders WHERE account_id = {account_id};
        DELETE FROM account_configs WHERE account_id = {account_id};
        DELETE FROM user_configs WHERE user_id IN (SELECT id FROM users WHERE account_id = {account_id});
    """)


def user(account_id, email, first, last, role="admin"):
    found = scalar(f"SELECT id FROM users WHERE email = {quote(email)}")
    if found:
        psql(f"UPDATE users SET account_id = {account_id}, first_name = {quote(first)}, last_name = {quote(last)}, "
             f"role = {quote(role)}, encrypted_password = {quote(PASSWORD_HASH)}, archived_at = NULL, "
             f"locked_at = NULL, failed_attempts = 0, otp_required_for_login = false, "
             f"created_at = '2024-01-01 09:00:00' WHERE id = {found}")
        return int(found)
    return int(scalar(
        "INSERT INTO users (email, first_name, last_name, role, encrypted_password, account_id, uuid, "
        "created_at, updated_at) VALUES "
        f"({quote(email)}, {quote(first)}, {quote(last)}, {quote(role)}, {quote(PASSWORD_HASH)}, {account_id}, "
        f"{quote(str(uuid.uuid4()))}, '2024-01-01 09:00:00', '2024-01-01 09:00:00') RETURNING id"))


def folder(account_id, author_id, name, parent=None, at="2025-01-01 10:00:00"):
    return int(scalar(
        "INSERT INTO template_folders (name, author_id, account_id, parent_folder_id, created_at, updated_at) "
        f"VALUES ({quote(name)}, {author_id}, {account_id}, {parent or 'NULL'}, '{at}', '{at}') RETURNING id"))


def default_folder(account_id, author_id):
    """The account's "Default" folder, created only if neither server has created it yet.

    Rails reads `has_one :default_template_folder` without an order, so with two "Default"
    folders it may pick either one, while Rust picks the lowest id."""
    found = scalar(f"SELECT id FROM template_folders WHERE account_id = {account_id} AND name = 'Default' "
                   "ORDER BY id LIMIT 1")
    return int(found) if found else folder(account_id, author_id, "Default")


def template(account_id, author_id, folder_id, name, at, parties=DOUBLE, archived=False):
    return int(scalar(
        "INSERT INTO templates (slug, name, schema, fields, submitters, author_id, account_id, created_at, "
        "updated_at, source, folder_id, preferences, archived_at) VALUES "
        f"({quote(slug())}, {quote(name)}, '[]', '[]', {quote(json.dumps(parties))}, {author_id}, {account_id}, "
        f"'{at}', '{at}', 'native', {folder_id}, '{{}}', {quote(at) if archived else 'NULL'}) RETURNING id"))


def submission(account_id, user_id, template_id, at, parties, name=None, completed_at=None, expire_at=None,
               archived_at=None, snapshot=True):
    return int(scalar(
        "INSERT INTO submissions (template_id, created_by_user_id, created_at, updated_at, source, "
        "submitters_order, slug, preferences, account_id, template_submitters, name, completed_at, expire_at, "
        "archived_at, template_fields, template_schema) VALUES "
        f"({template_id}, {user_id}, '{at}', '{at}', 'invite', 'random', {quote(slug())}, '{{}}', {account_id}, "
        f"{quote(json.dumps(parties)) if snapshot else 'NULL'}, {quote(name)}, {quote(completed_at)}, "
        f"{quote(expire_at)}, {quote(archived_at)}, '[]', '[]') RETURNING id"))


def submitter(account_id, submission_id, party, at, email=None, name=None, phone=None, sent_at=None,
              opened_at=None, completed_at=None, declined_at=None):
    return int(scalar(
        "INSERT INTO submitters (submission_id, uuid, slug, values, created_at, updated_at, preferences, metadata, "
        "account_id, email, name, phone, sent_at, opened_at, completed_at, declined_at) VALUES "
        f"({submission_id}, {quote(party)}, {quote(slug())}, '{{}}', '{at}', '{at}', '{{}}', '{{}}', {account_id}, "
        f"{quote(email)}, {quote(name)}, {quote(phone)}, {quote(sent_at)}, {quote(opened_at)}, "
        f"{quote(completed_at)}, {quote(declined_at)}) RETURNING id"))


def index(account_id, record_type, record_id, text):
    psql("INSERT INTO search_entries (account_id, record_type, record_id, tsvector, ngram, created_at, updated_at) "
         f"VALUES ({account_id}, {quote(record_type)}, {record_id}, to_tsvector('simple', {quote(text)}), "
         f"to_tsvector('simple', {quote(' '.join(w[:2] + ' ' + w[:1] for w in text.lower().split()))}), "
         "now(), now())")


def seed():
    account_id = scalar(f"SELECT id FROM accounts WHERE name = {quote(ACCOUNT)} ORDER BY id LIMIT 1")
    if account_id:
        account_id = int(account_id)
        clear(account_id)
        psql(f"UPDATE accounts SET timezone = 'Berlin', locale = 'en-US', archived_at = NULL WHERE id = {account_id}")
    else:
        account_id = int(scalar(
            "INSERT INTO accounts (name, timezone, locale, uuid, created_at, updated_at) VALUES "
            f"({quote(ACCOUNT)}, 'Berlin', 'en-US', {quote(str(uuid.uuid4()))}, now(), now()) RETURNING id"))
    user_id = user(account_id, EMAIL, "Parity", "Dashboard")
    author_id = user(account_id, AUTHOR_EMAIL, None, None)

    default = folder(account_id, user_id, "Default")
    alpha = folder(account_id, user_id, "Dash Alpha", at="2025-01-02 10:00:00")
    beta = folder(account_id, author_id, "Dash Beta", at="2025-01-03 10:00:00")
    sub = folder(account_id, user_id, "Dash Sub", beta, at="2025-01-04 10:00:00")
    empty = folder(account_id, user_id, "Dash Empty", at="2025-01-05 10:00:00")
    archived_folder = folder(account_id, user_id, "Dash Archived Only", at="2025-01-06 10:00:00")

    t = {
        "one": template(account_id, user_id, default, "Dash One", "2025-02-01 10:00:00"),
        "two": template(account_id, user_id, default, "Dash Two_part", "2025-02-02 10:00:00", SINGLE),
        "three": template(account_id, author_id, default, "Dash Three <&>", "2025-02-03 10:00:00"),
        "alpha1": template(account_id, user_id, alpha, "Dash Alpha T1", "2025-02-04 10:00:00"),
        "alpha2": template(account_id, author_id, alpha, "Dash Alpha T2", "2025-02-05 10:00:00", SINGLE),
        "sub": template(account_id, user_id, sub, "Dash Sub T", "2025-02-06 10:00:00"),
        "archived": template(account_id, user_id, archived_folder, "Dash Archived T", "2025-02-07 10:00:00",
                             archived=True),
    }
    for key, tid in t.items():
        index(account_id, "Template", tid, psql(f"SELECT name FROM templates WHERE id = {tid}"))

    me, other = EMAIL, "signer@example.com"
    subs = {}

    def add(key, template_key, at, parties, people, **kwargs):
        sid = submission(account_id, kwargs.pop("by", user_id), t[template_key], at, parties, **kwargs)
        subs[key] = sid
        for party, person in zip(parties, people):
            if person is None:
                continue
            sbid = submitter(account_id, sid, party["uuid"], at, **person)
            text = " ".join(str(v) for k, v in person.items() if k in ("email", "name", "phone") and v)
            index(account_id, "Submitter", sbid, text)
        if kwargs.get("name"):
            index(account_id, "Submission", sid, kwargs["name"])
        return sid

    day = "2025-03-{:02d} 1{}:00:00"
    add("awaiting", "two", day.format(1, 0), SINGLE, [{"email": other, "name": "Ann Awaiting"}])
    add("sent_me", "two", day.format(2, 0), SINGLE, [{"email": me, "sent_at": day.format(2, 1)}])
    add("opened", "two", day.format(3, 0), SINGLE,
        [{"email": "opener@example.com", "sent_at": day.format(3, 1), "opened_at": day.format(3, 2)}])
    add("completed", "two", day.format(4, 0), SINGLE,
        [{"email": "done@example.com", "name": "Dora Done", "sent_at": day.format(4, 1),
          "opened_at": day.format(4, 2), "completed_at": day.format(4, 3)}], completed_at=day.format(4, 3))
    add("declined", "two", day.format(5, 0), SINGLE,
        [{"email": "nope@example.com", "opened_at": day.format(5, 2), "declined_at": day.format(5, 3)}])
    add("expired", "two", day.format(6, 0), SINGLE, [{"phone": "+15551234567"}], expire_at=day.format(7, 0))
    add("partial", "one", day.format(8, 0), DOUBLE,
        [{"email": "first@example.com", "name": "Fay First", "completed_at": day.format(8, 2)},
         {"email": "second@example.com", "sent_at": day.format(8, 3)}])
    add("both", "one", day.format(9, 0), DOUBLE,
        [{"email": "first@example.com", "completed_at": day.format(9, 1)},
         {"email": "second@example.com", "completed_at": day.format(9, 3)}], completed_at=day.format(9, 3))
    add("expired2", "one", day.format(10, 0), DOUBLE,
        [{"email": "first@example.com"}, {"email": "second@example.com", "opened_at": day.format(10, 2)}],
        expire_at=day.format(11, 0))
    add("sign_now2", "alpha1", day.format(12, 0), DOUBLE,
        [{"email": "first@example.com", "completed_at": day.format(12, 1)}, {"email": me}])
    add("archived", "one", day.format(13, 0), DOUBLE,
        [{"email": "first@example.com"}, {"email": "second@example.com"}], archived_at=day.format(14, 0))
    add("of_archived", "archived", day.format(15, 0), DOUBLE,
        [{"email": "first@example.com"}, {"email": "second@example.com"}])
    add("named", "alpha2", day.format(16, 0), SINGLE, [{"email": "named@example.com", "name": "Ned Named"}],
        name="Custom Name_x", by=author_id)
    add("future", "sub", day.format(17, 0), DOUBLE,
        [{"email": "first@example.com"}, {"name": "Only Name"}], expire_at="2099-01-01 00:00:00")
    add("no_snapshot", "three", day.format(18, 0), DOUBLE,
        [{"email": "first@example.com", "declined_at": day.format(18, 1)}, {"email": "second@example.com"}],
        snapshot=False)
    add("missing_party", "one", day.format(19, 0), DOUBLE, [{"email": "lonely@example.com"}, None])
    started = add("started", "two", day.format(20, 0), SINGLE, [{"email": "starter@example.com"}])
    psql("INSERT INTO submission_events (account_id, submission_id, submitter_id, data, event_timestamp, "
         "event_type, created_at, updated_at) SELECT account_id, submission_id, id, '{}', now(), 'start_form', "
         f"now(), now() FROM submitters WHERE submission_id = {started}")

    return {
        "account_id": account_id, "user_id": user_id, "author_id": author_id,
        "folders": {"default": default, "alpha": alpha, "beta": beta, "sub": sub, "empty": empty,
                    "archived": archived_folder},
        "templates": t, "submissions": subs,
    }


def add_folders(data, count, prefix="Dash Extra", with_template=True):
    """Adds `count` top-level folders (with an active template each)."""
    ids = []
    for i in range(count):
        fid = folder(data["account_id"], data["user_id"], f"{prefix} {i:02d}", at=f"2025-04-{i + 1:02d} 10:00:00")
        if with_template:
            template(data["account_id"], data["user_id"], fid, f"{prefix} T{i:02d}", f"2025-04-{i + 1:02d} 11:00:00")
        ids.append(fid)
    return ids


def remove_folders(data, prefix="Dash Extra"):
    psql(f"DELETE FROM templates WHERE account_id = {data['account_id']} AND name LIKE {quote(prefix + ' T%')}")
    psql(f"DELETE FROM template_folders WHERE account_id = {data['account_id']} AND name LIKE {quote(prefix + ' %')}")


def add_templates(data, count, folder_key="default", prefix="Dash Bulk"):
    for i in range(count):
        template(data["account_id"], data["user_id"], data["folders"][folder_key], f"{prefix} {i:02d}",
                 f"2025-05-{(i % 28) + 1:02d} {10 + i // 28}:00:00")


def remove_templates(data, prefix="Dash Bulk"):
    psql(f"DELETE FROM templates WHERE account_id = {data['account_id']} AND name LIKE {quote(prefix + ' %')}")


if __name__ == "__main__":
    print(json.dumps(seed(), indent=1))

