#!/usr/bin/env python3
"""Compares the stylesheets that Rails and the Rust server serve.

    rust/scripts/parity/assets.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"
    rust/scripts/parity/assets.py --dirs RAILS_PACKS_DIR RUST_PACKS_DIR

Tailwind keeps only the classes it finds in its `content` files. Rails' build scanned
`app/views/**/*.erb`; with the Rails code removed, it scans the Rust templates and the Rust
sources that write HTML. A class that a page uses but the new build drops would leave the
page unstyled without changing its HTML, so `signing.py` and the other page checks would
not notice.

The first form reads the stylesheets linked from the sign-in page (the application layout)
and from the share link `/d/:slug` of a copy of the template (the form layout) on both servers (RAILS_URL,
default http://127.0.0.1:3000, and RUST_URL, default http://127.0.0.1:8080). The second
compares the `css/*.css` files of two Shakapacker builds (`public/packs`), matched by entry
name through their `manifest.json`.

Each stylesheet is split into rules (selector and declarations, inside their at-rules).
Rules only the Rust server has fail. A rule only Rails has fails when every class of its selector
appears in a Rust template or in a class name that Rust code writes; otherwise it belongs to a page Rust does not
render yet (an unported page answers 422) and is listed without failing.
"""

import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

RAILS = os.environ.get("RAILS_URL", "http://127.0.0.1:3000")
RUST = os.environ.get("RUST_URL", "http://127.0.0.1:8080")
ROOT = Path(__file__).resolve().parents[3]

failures = 0


def report(ok, label, detail=""):
    global failures
    if not ok:
        failures += 1
    print(f"{'ok  ' if ok else 'FAIL'} {label}" + (f"\n     {detail}" if detail and not ok else ""))


def fetch(base, path, headers=None, method="GET", body=None):
    request = urllib.request.Request(base + path, headers=headers or {}, method=method, data=body)
    try:
        with urllib.request.urlopen(request) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as err:
        return err.code, err.read().decode(errors="replace")


def stylesheet_links(html):
    links = re.findall(r'<link[^>]*rel="stylesheet"[^>]*>', html)
    hrefs = [re.search(r'href="([^"]+)"', link) for link in links]
    return [h.group(1) for h in hrefs if h and "/packs/" in h.group(1)]


def entry_name(href):
    """`/packs/css/form-e607bf2d.css` -> `form`."""
    name = href.rsplit("/", 1)[-1].split("?")[0]
    return re.sub(r"-[0-9a-f]{8,}(\.css)$", "", name).removesuffix(".css")


def pair(rails, rust):
    """Pairs `{name: x}` maps by name. Webpack numbers shared chunks (`838-….css`) by module
    path, so numbered chunks are paired in their order instead."""
    def split(entries):
        named = {k: v for k, v in entries.items() if not k.isdigit()}
        numbered = [v for k, v in entries.items() if k.isdigit()]
        return named, numbered

    rails_named, rails_numbered = split(rails)
    rust_named, rust_numbered = split(rust)
    same = set(rails_named) == set(rust_named) and len(rails_numbered) == len(rust_numbered)
    pairs = [(k, rails_named[k], rust_named[k]) for k in sorted(set(rails_named) & set(rust_named))]
    pairs += [(f"chunk {i + 1}", a, b) for i, (a, b) in enumerate(zip(rails_numbered, rust_numbered))]
    return same, pairs


def strip_comments(css):
    return re.sub(r"/\*.*?\*/", "", css, flags=re.S)


def parse_rules(css, context=""):
    """Returns the set of `(at-rule context, selector, sorted declarations)` of a stylesheet."""
    rules = set()
    css = strip_comments(css)
    i = 0
    n = len(css)
    while i < n:
        brace = css.find("{", i)
        semi = css.find(";", i)
        if brace == -1:
            break
        if semi != -1 and semi < brace:
            statement = css[i:semi].strip()
            if statement:
                rules.add((context, statement, ""))
            i = semi + 1
            continue
        prelude = " ".join(css[i:brace].split())
        depth = 1
        j = brace + 1
        while j < n and depth:
            if css[j] == "{":
                depth += 1
            elif css[j] == "}":
                depth -= 1
            j += 1
        body = css[brace + 1 : j - 1]
        if prelude.startswith("@") and "{" in body:
            rules |= parse_rules(body, f"{context} {prelude}".strip())
        else:
            declarations = ";".join(sorted(d.strip() for d in body.split(";") if d.strip()))
            for selector in split_selectors(prelude):
                rules.add((context, selector, declarations))
        i = j
    return rules


def split_selectors(prelude):
    parts, depth, current = [], 0, ""
    for ch in prelude:
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append(current.strip())
            current = ""
        else:
            current += ch
    parts.append(current.strip())
    return [p for p in parts if p]


def selector_classes(selector):
    """The class names in a selector, with Tailwind's escapes removed (`md\\:w-80` -> `md:w-80`)."""
    return [re.sub(r"\\(.)", r"\1", c) for c in re.findall(r"\.((?:\\.|[\w-])+)", selector)]


_rust_sources = None

CLASS_LIST = re.compile(r"[\w:\-\[\]&>.!/%]*-[\w:\-\[\]&>.!/%]*(?: [\w:\-\[\]&>.!/%]+)*")


def rust_sources():
    """The Rust templates, and the class names Rust code writes: `class="…"` attributes and
    string literals that look like class lists (`"bg-red-200"`, `"text-right"`), not every
    word of the sources (`stat` of a shell-command list, `time.ordinal()`)."""
    global _rust_sources
    if _rust_sources is None:
        parts = [f.read_text(errors="replace") for f in (ROOT / "rust/templates").rglob("*.html")]
        for f in (ROOT / "rust/crates").glob("*/src/**/*.rs"):
            text = f.read_text(errors="replace")
            parts += re.findall(r'class=\\?"([^"\\]*)', text)
            parts += [lit for lit in re.findall(r'"((?:\\.|[^"\\])*)"', text) if CLASS_LIST.fullmatch(lit)]
        _rust_sources = "\n".join(parts)
    return _rust_sources


def used_by_rust(cls):
    return re.search(r"(?<![\w:-])" + re.escape(cls) + r"(?![\w.:/-])", rust_sources()) is not None


def by_selector(rules):
    """`{(context, selector): declarations}`; the minifier splits and merges rules differently
    depending on its neighbours, so declarations of the same selector are unioned."""
    out = {}
    for context, selector, declarations in rules:
        out.setdefault((context, selector), set()).update(d for d in declarations.split(";") if d)
    return out


def describe(keys, rules):
    return "\n     ".join(f"{c} {s} {{{';'.join(sorted(rules[(c, s)]))}}}".strip() for c, s in keys[:20])


def compare(label, rails_css, rust_css):
    rails_rules = by_selector(parse_rules(rails_css))
    rust_rules = by_selector(parse_rules(rust_css))
    changed = sorted(k for k in rails_rules.keys() & rust_rules.keys() if rails_rules[k] != rust_rules[k])
    report(not changed, f"{label}: same declarations for the {len(rails_rules.keys() & rust_rules.keys())} common selectors",
           "\n     ".join(f"{c} {s}: rails {sorted(rails_rules[(c, s)] - rust_rules[(c, s)])}, "
                          f"rust {sorted(rust_rules[(c, s)] - rails_rules[(c, s)])}" for c, s in changed[:20]))
    only_rust = sorted(rust_rules.keys() - rails_rules.keys())
    report(not only_rust, f"{label}: no selectors only the Rust server has", describe(only_rust, rust_rules))
    only_rails = sorted(rails_rules.keys() - rust_rules.keys())
    missing = [k for k in only_rails if selector_classes(k[1]) and all(map(used_by_rust, selector_classes(k[1])))]
    report(not missing, f"{label}: no selector a Rust page uses is missing", describe(missing, rails_rules))
    unused = [k for k in only_rails if k not in missing]
    if unused:
        names = sorted({c for k in unused for c in selector_classes(k[1])} or {k[1] for k in unused})
        print(f"     {len(unused)} Rails-only selectors for classes no Rust page uses yet: {' '.join(names)}")


def compare_dirs(rails_dir, rust_dir):
    def entries(packs):
        manifest = json.loads((Path(packs) / "manifest.json").read_text())
        out = {}
        for name, path in manifest.items():
            if name.endswith(".css") and not name.startswith("entrypoints"):
                out[entry_name(name)] = Path(packs) / path.split("/packs/", 1)[-1]
        return out

    rails_entries, rust_entries = entries(rails_dir), entries(rust_dir)
    same, pairs = pair(rails_entries, rust_entries)
    report(same, "same stylesheet entries", f"rails {sorted(rails_entries)}, rust {sorted(rust_entries)}")
    for name, rails_path, rust_path in pairs:
        compare(name, rails_path.read_text(), rust_path.read_text())


def compare_page(label, path):
    sheets = {}
    for base in (RAILS, RUST):
        status, html = fetch(base, path)
        report(status == 200, f"{label}: GET {path} on {base} -> {status}")
        sheets[base] = {entry_name(h): h for h in stylesheet_links(html)}
    same, pairs = pair(sheets[RAILS], sheets[RUST])
    report(same and bool(pairs), f"{label}: same stylesheets linked ({len(pairs)})",
           f"rails {sorted(sheets[RAILS])}, rust {sorted(sheets[RUST])}")
    for name, rails_href, rust_href in pairs:
        css = {}
        for base, href in ((RAILS, rails_href), (RUST, rust_href)):
            status, css[base] = fetch(base, href if href.startswith("/") else "/" + href.split("/", 3)[-1])
            report(status == 200, f"{label}: GET {href} on {base} -> {status}")
        compare(f"{label} {name}", css[RAILS], css[RUST])


def main(argv):
    if len(argv) == 3 and argv[0] == "--dirs":
        compare_dirs(argv[1], argv[2])
    elif len(argv) == 2:
        token, template_id = argv
        compare_page("application layout", "/sign_in")
        # A share link of a copy of the template, which is archived afterwards.
        headers = {"X-Auth-Token": token, "Content-Type": "application/json"}
        status, body = fetch(RAILS, f"/api/templates/{template_id}/clone", headers, "POST",
                             json.dumps({"name": "assets.py share link"}).encode())
        report(status == 200, f"POST /api/templates/{template_id}/clone -> {status}")
        clone = json.loads(body)
        status, _ = fetch(RAILS, f"/api/templates/{clone['id']}", headers, "PUT",
                          json.dumps({"shared_link": True}).encode())
        report(status == 200, f"PUT /api/templates/{clone['id']} shared_link -> {status}")
        compare_page("form layout", f"/d/{clone['slug']}")
        fetch(RAILS, f"/api/templates/{clone['id']}", headers, "DELETE")
    else:
        sys.exit(__doc__)
    print(f"\n{failures} failure(s)")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main(sys.argv[1:])
