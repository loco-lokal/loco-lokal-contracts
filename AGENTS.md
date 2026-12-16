# Repository guide for agents

## Purpose and scope

This repository contains the DocuSeal document filling and electronic signing application, with its backend rewritten in Rust (`rust/`). Despite the checkout directory name `loco-lokal-docs`, it is a complete application, not only a documentation site. The README, package metadata and product constants retain DocuSeal branding; do not infer a Loco Lokal rebranding requirement from the directory name.

The Rails backend has been removed (issue #26). Its last version is commit `499fb0e10a51c1edf8549f32fc19a12ef22ff0a5` on the `rust` branch. It remains the reference implementation: the `rails` service of `compose.rust-dev.yml` builds it from that commit, and its Ruby source can be read with `git show 499fb0e10a51c1edf8549f32fc19a12ef22ff0a5:<path>` (see `rust/README.md`, "Rails reference"). Do not add Ruby code or Rails files back.

## Stack and execution model

- Rust (toolchain pinned in `rust/rust-toolchain.toml`), a Cargo workspace with `axum`, `sqlx` (PostgreSQL only) and `minijinja`. `rust/README.md` documents setup, configuration and checks.
- Server-rendered pages are minijinja templates in `rust/templates/`, ports of the Rails ERB views, with Turbo. Vue 3 components provide the template builder and signer interface; smaller behaviors use custom elements in `app/javascript/elements/`.
- Shakapacker 9.5's webpack configuration and Webpack 5 build JavaScript and SCSS without Ruby (`rust/scripts/build-assets.sh`). Tailwind CSS 3 and DaisyUI provide styling. Yarn **1.22.22** is declared in `package.json`; CI uses Node **20.19.0**.
- PostgreSQL is the only supported database. `rust/migrations` owns the schema.
- Files use the Active Storage layout and tables. Backends: disk, S3, Google Cloud Storage and Azure.
- Background work (completion, emails, webhooks, expiration) runs in-process on a PostgreSQL queue (`rust_jobs`, `JOB_CONCURRENCY`). There is no Redis or Sidekiq.
- PDF processing uses PDFium and a port of the HexaPDF parts Rails used (`crates/pdf`). Field detection uses ONNX Runtime and an external model. `rust/scripts/fetch-*.sh` download the native libraries, fonts and model; `rust/Dockerfile` installs them in the image.

## Code map

| Location | Responsibility |
| --- | --- |
| `rust/crates/server/src/` | Routes (`lib.rs`), pages, JSON API (`api/`), signing flow (`signing/`), templates (`templates/`), submissions, settings, auth, sessions, mail, webhooks, expiration |
| `rust/crates/db`, `domain`, `pdf`, `detect`, `storage`, `mailer`, `jobs`, `views`, `rails-compat` | Queries, authorization and validation logic, PDF work, field detection, Active Storage, SMTP, the job queue, template rendering and i18n, Rails-compatible encryption, signed ids and Devise hashes (`rust/README.md`, "Layout") |
| `rust/templates/` | minijinja page and email templates |
| `rust/migrations/`, `rust/.sqlx/` | Schema migrations and sqlx offline query data |
| `rust/scripts/parity/` | Parity checks against the Rails reference app |
| `rust/data/`, `rust/fixtures/` | Data embedded in the binary (time zones, bidi classes, PDF icons) and sample files for tests and parity scripts |
| `app/javascript/application.js` | Main application entry point, custom-element registration, and Vue template-builder mounting |
| `app/javascript/form.js`, `app/javascript/submission_form/` | Signer entry point and Vue signing steps |
| `app/javascript/template_builder/` | Vue document/field editor, dynamic document editor, and builder translations |
| `app/views/icons/`, `app/views/errors/` | SVG icons and static error pages, read by the Rust server at runtime |
| `config/locales/` | Translations (the Rails locale files), read by the Rust server; client components also have their own `i18n.js` files |
| `config/webpack/`, `config/shakapacker.yml`, `tailwind*.config.js` | Asset compilation and separate application, form and dynamic-editor style scopes |
| `public/` | Static files and the built `public/packs` |
| `docs/` | OpenAPI specification, API examples, embedding guides, webhook payload examples, deployment runbook |
| `charts/` | Helm chart for the Kubernetes deployment |
| `.github/workflows/` | ESLint, asset build and Rust CI; Docker image builds |

The Rust server reads `app/views/icons`, `app/views/errors`, `config/locales` and `public/` from `APP_ROOT` at runtime. Keep them in place or update the server and `rust/Dockerfile` together.

## Domain model and main workflows

`Account` owns users, templates, submissions, submitters, configuration, and webhook destinations. Linked testing accounts are distinct accounts; API access must preserve the separation between testing and production data.

`Template` is a reusable signing form. Its JSON-serialized text columns contain document schema, fields, recipient roles (`submitters`), preferences, and variable definitions. Documents are Active Storage attachments; folders, sharing/access records, and versions support organization and reuse.

`Submission` is an individual signing request, associated with an account and optionally a template. It carries snapshots such as `template_fields`, `template_schema`, and `template_submitters`, plus preferences, variables, recipient ordering, expiration, and completion state. Do not assume its template is always present or that editing the current template should alter an existing request.

`Submitter` is one recipient in a submission. It holds recipient contact information, field values, preferences, metadata, a public slug, timestamps, and attachments. Field UUIDs and recipient UUIDs connect the serialized schema to recipient values; preserve these relationships when changing builder or signer data structures.

The principal flow is:

1. Upload/prepare documents and define fields and recipient roles in a template (`server/src/templates/`).
2. Create a submission and recipients through the web interface, a template share link, or the API (`server/src/api/`, `server/src/submissions/`).
3. A template share link starts at `/d/:slug` (`signing/start_form.rs`); a recipient signs at `/s/:slug` (`signing/pages.rs`), which checks access, verification, ordering, expiration, archival, and completion conditions.
4. Submitting values (`signing/submit.rs`, `domain/src/submit.rs`) normalizes and validates them, records events, saves completion data, and queues the completion job.
5. Completion (`signing/completion.rs`) generates result documents and audit trails (`signing/results.rs`, `signing/audit.rs`), records completed recipients/documents, advances ordered recipients, and queues emails and webhooks.

Some API reads ensure missing generated artifacts exist, so document-generation changes can affect both requests and jobs.

## Authentication and integration boundaries

- Web authentication uses sessions in `rust_sessions` with Devise-compatible password hashes and two-factor support. Pages normally require a signed-in user and authorization; public signing routes deliberately apply separate access checks.
- The API accepts a signed-in user or an `X-Auth-Token` header (tokens are looked up by SHA-256 digest). Authorization rules are ports of the Rails CanCanCan abilities (`domain/src/ability.rs`).
- Preserve account scoping and test/production account boundaries when changing queries, serializers, downloads, or jobs. Public signer slugs must continue to pass the existing signing authorization and verification checks.
- `webhook_urls`, `webhook_events` and `webhook_attempts` track destinations, events and attempts. Webhook requests carry `X-Docuseal-Signature`. Preserve signing, retry behavior and event tracking.
- `/js/:filename` serves the placeholder embedding script: this edition has no embedded components. MCP (`/mcp`) is not ported yet (issue #21).
- `docs/openapi.json` describes hosted API servers and paths; local API routes are under `/api`. Cross-check documentation against the routes in `server/src/lib.rs` when changing a contract.

## Local development

See `rust/README.md` for the toolchain, native libraries, configuration and commands. In short:

```sh
docker compose -f compose.rust-dev.yml up -d postgres mailpit   # add --build for the Rails reference app
rust/scripts/fetch-pdfium.sh && rust/scripts/fetch-onnx.sh && rust/scripts/fetch-fonts.sh
rust/scripts/build-assets.sh            # public/packs; again after JavaScript or CSS changes
cd rust && cargo run -p loco-server     # with DATABASE_URL and SECRET_KEY_BASE set
```

For a persistent local instance of this checkout, run `docker compose -f compose.local.yml up -d --build` and open `http://localhost:3000`. This configuration builds the Rust server from the local source (`rust/Dockerfile`), runs PostgreSQL privately, and keeps documents/configuration and database data in named volumes. The app is bound to the local machine only. Complete initial account setup in the browser and configure SMTP in settings if email delivery is needed.

Use `docker compose -f compose.local.yml stop` to stop it, `docker compose -f compose.local.yml up -d` to restart it, and `docker compose -f compose.local.yml logs -f app` to inspect logs. Avoid `down -v` unless intentionally deleting the local contracts and database.

The checked-in `docker-compose.yml` runs the published upstream `docuseal/docuseal:latest` image with PostgreSQL 18 and Caddy. It does **not** build this checkout.

## Validation

Choose checks that exercise the changed behavior. CI (`.github/workflows/ci.yml`) is the authoritative reference.

```sh
cd rust
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace            # needs DATABASE_URL with rust/migrations applied, and pdfium
cargo sqlx prepare --workspace --check
cargo deny check

# From the repository root:
./node_modules/.bin/eslint 'app/javascript/**/*.{js,vue}'
rust/scripts/build-assets.sh production
```

The ESLint CI job checks JavaScript files only; the command above also covers Vue components. `yarn eslint` runs with `--fix` and modifies files, so use the direct command for a read-only check.

If prerequisites prevent execution, report the missing dependency and the checks left unrun. Do not describe source inspection as a passing test.

## Rust backend rules

- `rust/migrations` owns the schema. Its first migration is the Rails schema at the last Rails migration (`20261025120002`); the Rust server records it as applied on a database Rails migrated to that version and refuses any other Rails version. Add schema changes as new files in `rust/migrations`, and never edit an applied migration (sqlx checks checksums). Keep them additive while a Rails image is the rollback target. After a migration, refresh `rust/.sqlx` (`cargo sqlx prepare --workspace`).
- Rust code must stay compatible with Rails-produced data: the existing tables, the Active Storage layout, encrypted columns, signed ids, and Devise hashes. `crates/rails-compat` is checked against values Rails generated (`rust/scripts/generate-golden.sh`, run against the `rails` service).
- Rust-only tables (such as the `rust_jobs` queue and `rust_sessions`) are in `rust/migrations` too.
- `rust/Dockerfile` builds the server image (assets, pdfium, fonts, the ONNX model). `compose.local.yml`, the chart and the `Build Docker Images` workflow use it. No Rails image is built any more; the rollback target is the Rails image that ran before the switch (`docs/deployment.md`).
- Templates in `rust/templates/` are ports of the Rails views. Tailwind keeps only the classes it finds in the `content` files of `tailwind.application.config.js` and `tailwind.form.config.js`; when Rust code starts writing class names into pages, add its file there. `rust/scripts/parity/assets.py` compares the stylesheets with Rails'.
- CI runs the `Rust` job (fmt, clippy `-D warnings`, nextest, sqlx offline check, cargo-deny).
- A ported endpoint, email, or webhook must match Rails' observable output, not just its intent. `rust/scripts/parity/` compares the two backends (responses, stored rows, Mailpit messages, webhook requests, stylesheets). Extend those scripts when porting behavior, and run them against the `rails` service rather than trusting a reading of the Ruby source.
- An unported branch of a ported endpoint returns 422 with a "not supported yet" message, never a silently different result. `rust/README.md` ("Status") lists what is deferred.

## Contribution conventions

- Rust: `cargo fmt`, clippy with `-D warnings` (`rust/clippy.toml`), and `cargo deny` (`rust/deny.toml`). JavaScript uses Standard style and the Vue 3 recommended rules (`.eslintrc`).
- Keep browser behavior in the existing custom-element and Vue structure. Respect custom-element connection/disconnection and Turbo cache cleanup when adding browser behavior.
- Keep builder fields, signer rendering, server validation, PDF output, API serializers, and webhook payloads consistent when changing a field type or document schema.
- Update relevant translations, API examples/specification, embedding guides, and webhook examples when changing a public contract or visible copy.
- Keep generated assets (`public/packs`), attachments, database files, secrets, `rust/target`, `rust/vendor`, `rust/tmp` and ONNX models out of commits. Check `.gitignore` before adding generated artifacts; retain `rust/Cargo.lock` and `yarn.lock` when intentionally changing dependencies.
- Preserve DocuSeal attribution required by `LICENSE_ADDITIONAL_TERMS` and consult `LICENSE` for the AGPLv3 terms. Follow `SECURITY.md` for vulnerability reporting.

## Useful starting points by task

| Task | Start here |
| --- | --- |
| Template builder or field editing | `app/javascript/template_builder/`, `rust/crates/server/src/templates/` |
| Recipient signing behavior | `app/javascript/submission_form/`, `rust/crates/server/src/signing/`, `rust/crates/domain/src/submit.rs` |
| Submission API contract | `rust/crates/server/src/api/`, `docs/openapi.json` |
| PDF output or audit trail | `rust/crates/server/src/signing/{results,audit}.rs`, `rust/crates/pdf/` |
| Webhooks | `rust/crates/server/src/webhooks.rs`, `docs/webhooks/`, `rust/scripts/parity/webhooks.py` |
| Permissions or account isolation | `rust/crates/domain/src/ability.rs`, `rust/crates/server/src/auth.rs` |
| Schema changes | `rust/migrations/`, `rust/crates/db/` |
| Runtime/deployment issues | `rust/crates/server/src/config.rs`, `rust/Dockerfile`, `charts/`, `docs/deployment.md` |
| Porting a Rails feature | `rust/README.md` ("Rails reference", "Status"), the Ruby source at the reference commit, `rust/scripts/parity/` |
