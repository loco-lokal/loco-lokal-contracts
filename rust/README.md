# Rust backend

A rewrite of the Rails backend in Rust. The Rails code has been removed from this repository (issue #26); it remains the reference implementation for the parity checks (see "Rails reference"). The Rust server uses the same PostgreSQL schema and stored files; PostgreSQL is the only supported database.

## Toolchain (macOS)

```sh
brew install rustup cargo-nextest bacon cargo-deny sqlx-cli
rustup-init -y --no-modify-path        # or: rustup default stable
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"   # add to ~/.zshrc
```

`rust-toolchain.toml` pins the compiler version. rustup installs it on first use.

## Native libraries

```sh
rust/scripts/fetch-pdfium.sh   # pinned, checksum-verified libpdfium -> rust/vendor/pdfium/lib
rust/scripts/fetch-onnx.sh     # field detection model and ONNX Runtime 1.24.4 -> rust/vendor/onnx
```

Set `PDFIUM_LIB_DIR` to use a libpdfium from somewhere else. `ONNX_MODEL_PATH` and `ORT_DYLIB_PATH` override the model and the ONNX Runtime library. Without them, the server uses `$APP_ROOT/tmp/model.onnx` (where the Docker image puts the model), then `rust/vendor/onnx`, and the system's `libonnxruntime.so.1` (the Rust image sets `ORT_DYLIB_PATH` to its copy in `/usr/lib/onnxruntime`). ONNX Runtime is loaded when field detection first runs, so the server starts without it.

## Dev services

```sh
docker compose -f compose.rust-dev.yml up -d --build
```

| Service | Address | Purpose |
| --- | --- | --- |
| postgres | `localhost:5435` (docuseal / docuseal_dev) | Shared dev database |
| rails | `http://localhost:3000` | Reference app, built from the last commit with the Rails code. Runs the Rails migrations on boot |
| mailpit | `http://localhost:8025`, SMTP `:1025` | Captured mail |

## Rails reference

The Rails code was removed in issue #26. Its last version is commit `499fb0e10a51c1edf8549f32fc19a12ef22ff0a5` on the `rust` branch, the code every parity check so far ran against. The `rails` service of `compose.rust-dev.yml` builds its image from that commit (a Git build context, so no checkout is needed). Read the Ruby source there when porting:

```sh
git show 499fb0e10a51c1edf8549f32fc19a12ef22ff0a5:app/controllers/dashboard_controller.rb
git worktree add ../rails-reference 499fb0e10a51c1edf8549f32fc19a12ef22ff0a5   # the whole tree
```

The parity scripts run Ruby (`bin/rails runner`, the `*_seed.rb` files) inside that container, so they need no Ruby on the host. Comments such as "port of `lib/pdfium.rb`" refer to files at that commit.

## Schema and migrations

`migrations/` owns the schema. `20261025120002_rails_schema_baseline.sql` is the Rails schema at the last Rails migration (`20261025120002`, `EXPECTED_SCHEMA_VERSION` in `crates/db/src/lib.rs`); the files after it add the Rust-only tables (the `rust_jobs` queue, `rust_sessions`) and later changes. The server applies them at boot (`loco_db::migrate`, skipped with `RUN_MIGRATIONS=false`):

- On an empty database, the baseline creates the Rails schema.
- On a database Rails migrated (production, the `rails` dev service), the baseline is recorded in `_sqlx_migrations` as applied without running it, but only if Rails' `schema_migrations` ends at exactly `20261025120002`. Any other version stops the boot with an error. Then the remaining migrations run. `20261214000001_schedule_pending_expirations.sql` schedules the expirations Sidekiq kept in Redis on `rust_jobs`.

Add schema changes as new files in `migrations/`, never as Rails migrations, and never edit an applied file (sqlx checks checksums). While the Rails image is the rollback target, keep changes additive so that it still runs on the database. Afterwards refresh the offline query data:

```sh
cargo run -p loco-server                    # once: takes over the dev database (build with SQLX_OFFLINE=true if the tables are missing)
cd rust && cargo sqlx prepare --workspace    # rust/.sqlx offline query data
```

Don't use `sqlx migrate run` on a database Rails migrated: it would run the baseline. CI applies the files with `psql` to an empty database.

## Docker image

`rust/Dockerfile` builds the server image from the repository root:

```sh
docker build -f rust/Dockerfile -t loco-lokal-contracts:rust .
```

It builds the Shakapacker assets with Node (`scripts/build-assets.sh production`), fetches pdfium, ONNX Runtime with the field detection model, and the fonts with the `fetch-*.sh` scripts (checksum-verified), and compiles `loco-server` with `SQLX_OFFLINE=true`. The runtime image is Debian slim. It runs as the Rails image's user (uid/gid 2000) with the same `WORKDIR` (`/data/docuseal`), port 3000, `/fonts` and `/app/tmp/model.onnx`, so it starts on the Rails image's volume and database. Like Rails, it generates `$WORKDIR/docuseal.env` with a new `SECRET_KEY_BASE` on first boot when none is set. It needs no Redis.

`compose.local.yml` builds this image. The `Build Docker Images` workflow publishes it as `ghcr.io/loco-lokal/loco-lokal-contracts`, which the chart deploys. No Rails image is built any more: the rollback target is the Rails image that ran before the switch (`docs/deployment.md`).

## Golden fixtures

`crates/rails-compat/tests/fixtures/golden.json` holds values that Rails produced with the dev `SECRET_KEY_BASE`: encrypted columns, signed ids, an encrypted SMTP config, and a bcrypt hash. Tests check that Rust reads and writes the same formats. `crates/pdf/tests/fixtures/upload-golden.json` holds the form fields and links Rails extracts from the `upload-*.pdf` fixtures (the PDFs of `uploads_seed.rb`). To regenerate the files, with the `rails` service running:

```sh
rust/scripts/generate-golden.sh
```

## Running

```sh
cd rust
export DATABASE_URL=postgresql://docuseal:docuseal_dev@localhost:5435/docuseal
export SECRET_KEY_BASE=rust-dev-secret-key-base-not-for-production-use-0123456789abcdef0123456789abcdef
cargo run -p loco-server         # http://127.0.0.1:8080/up
bacon clippy                     # watch mode
```

The server reads the same variables as Rails:

- `DATABASE_URL`, or `DATABASE_HOST`/`_PORT`/`_USER`/`_PASSWORD`/`_NAME`
- `SECRET_KEY_BASE`, or `$WORKDIR/docuseal.env`
- `ENCRYPTION_SECRET`, `WORKDIR`, `APP_URL`

- Storage: `S3_ATTACHMENTS_BUCKET`/`AWS_*`/`S3_ENDPOINT`, `GCS_*`, `AZURE_*`. Without any of these, files go to `$WORKDIR/attachments`; in production the stored storage settings apply instead.
- Mail: `SMTP_*`, including `SMTP_FROM`. Without these, the stored SMTP settings apply; with neither, mail is discarded.
- `RAILS_ENV=production`, which turns off template and asset-manifest reloading.
- `PDF_FORMAT` (`pdf/a-3b` for PDF/A-3b result documents and audit trails) and `CERTS` (signing certificates that replace the accounts' own).

It also reads these, which Rails doesn't use:

- `PORT` (default 8080) and `BIND_HOST` (default 127.0.0.1)
- `DATABASE_POOL`
- `JOB_CONCURRENCY` (default 5; 0 disables the in-process job worker)
- `APP_ROOT`: the directory with `app/`, `config/`, `public/`, and `rust/templates`; defaults to this checkout

To send development mail to Mailpit, add `SMTP_ADDRESS=localhost SMTP_PORT=1025 SMTP_ENABLE_STARTTLS=false`.

Pages are minijinja ports of the Rails views (`app/views` at the reference commit) in `rust/templates/`. They use the Shakapacker asset build from `public/packs/manifest.json`, the icons in `app/views/icons/`, and the translations in `config/locales/`. Build the assets once (and again after JavaScript or CSS changes) with Node and Yarn; no Ruby is needed:

```sh
scripts/build-assets.sh              # development; pass `production` for minified bundles
```

Tailwind keeps only the classes it finds in the `content` files of `tailwind.application.config.js` and `tailwind.form.config.js`: the JavaScript and Vue sources, the icons, `rust/templates` and the few Rust files that write class names into pages (add a file there when Rust code starts writing classes). The form stylesheet scans only the templates the form layout renders, as Rails' did, and has a short safelist and blocklist so it stays identical to the Rails one. `scripts/parity/assets.py` compares the stylesheets with the Rails ones.

## Checks (same as CI)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace       # needs DATABASE_URL and pdfium; MAILPIT_URL=http://localhost:8025 enables the SMTP test
cargo sqlx prepare --workspace --check
cargo deny check
```

Set `SQLX_OFFLINE=true` to build without a database.

## Parity checks

`scripts/parity/` runs the same requests against Rails (`RAILS_URL`, default `http://127.0.0.1:3000`) and the Rust server (`RUST_URL`, default `http://127.0.0.1:8080`), then compares the results. Ids, slugs, uuids, times and signed file tokens are normalized. Both servers share the dev database. The `rails` service bind-mounts `rust/tmp/rails-workdir`, so run the Rust server with `WORKDIR=rust/tmp/rails-workdir` to serve the same stored files.

```sh
eval "$(rust/scripts/parity/seed.sh)"     # PARITY_TOKEN, PARITY_TEMPLATE_ID (a two-party template)
cd rust/scripts/parity
./compare.py "$PARITY_TOKEN" GET /api/templates GET /api/submissions   # reads: method/path pairs, optional JSON body
./writes.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"    # template clone/update/archive, submission update/archive
./create.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"    # submission create modes and errors, submitter updates; compares stored rows
./signing.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"   # signing form /s/:slug: pages, view, upload, submit, decline; stored rows, result PDFs (also of the two-image template, with right-to-left text, with stamps, and of two documents with interactive forms), audit trail
./signing_configs.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"  # signed results and audit trails with timestamp servers and custom certificates
./emails.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"    # invitation, declined, next-party, completed, delegation and copy emails via Mailpit, email_events rows
./webhooks.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"  # webhook bodies, headers, signatures, event/attempt rows (API and signing form), submission.expired at expire_at
./downloads.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID" # /s/:slug/download, /s/:slug/documents, /submitters/:key/download; the linked files
./start_form.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID" # share link /d/:slug: pages, start/reopen, missing details, completed page, resubmit; stored rows
./form_extras.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID" # invite, metadata, remembered signatures, prefill_attachments, start_form_self; stored rows
./tools.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"     # /api/tools/merge (rendered pages) and /api/tools/verify (exact responses)
./combined.py                                        # combine_pdf_result_key, in its own account: combined PDF, rows, emails, downloads, API
./preview.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"   # submission preview /e/:slug (signed out, sig, signed in), /e/:slug/completed, /e/:slug/download, /p/:slug
./email_2fa.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"  # email one-time codes on /s/:slug and /d/:slug: pages, redirects, emails, otp_challenges and events
./uploads.py "$PARITY_TOKEN"                         # template uploads and added documents: responses, stored rows, preview PNGs
./previews.py                                        # /preview/:signed_key/:page, /templates/:id/preview, documents_page_objects (seeds its own template)
./documents.py "$PARITY_TOKEN"                       # documents_modify, GET documents, clone_and_replace: responses, stored rows, rendered PDFs, previews
./detect_fields.py                                   # /templates/:id/detect_fields event streams (seeds its own template)
./folders.py                                         # versions, folders, share link and QR page, test-mode sharing, restore, web clone, folder/archived/shared lists (seeds its own account)
./submissions.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID" # submission page, event log, download, archive/delete/unarchive, resend, send email, resubmit, edit recipient, autocomplete
./settings.py                                        # account and personal settings, configs, certificates, signatures (seeds its own accounts)
./users.py                                           # users, invitations, reset emails, profile, two-factor setup, test mode, SSO/SMS (seeds its own accounts)
./integrations.py                                    # API token, webhooks and their events, email SMTP, storage, search reindex, timestamp server, signature verification (seeds its own accounts)
./embed_scripts.py                                   # /js/:filename: the placeholder script, route matching, ETag and 304 (needs no seed)
./exports.py                                         # submission exports: the modal, CSV and XLSX with each search and filter (seeds its own accounts)
./cutover.py check                                   # the Rust server on a database Rails produced: takeover, logins, API tokens, signer links, stored files
./assets.py "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"     # the stylesheets of the application and form layouts: rules and declarations
```

`cutover.py` checks the cutover on a copy of production (or, in development, a database only Rails has used, filled by `cutover.py seed "$PARITY_TOKEN" "$PARITY_TEMPLATE_ID"` before the Rust server first boots on it). The Rust server takes the copy over at boot; then `check` compares both servers on it: the recorded migrations and scheduled expirations, sign-in with the `CUTOVER_LOGINS` credentials, every API token (decrypted with `SECRET_KEY_BASE` or `ENCRYPTION_SECRET`) on `/api/user`, `/api/templates` and `/api/submissions`, `/s/:slug` for parties in each state and `/d/:slug` for share links, and the bytes of every file those API responses link to. `docs/deployment.md` describes the run against production data.

`assets.py` compares the stylesheets that the sign-in page and the share link `/d/:slug` link to, rule by rule. Rules only the Rust server has fail, and so do Rails-only rules whose classes a Rust template or Rust code uses; Rails-only rules for classes no Rust page uses yet (those of unported pages) are listed without failing. `assets.py --dirs A B` compares two `public/packs` builds instead, such as one from the reference commit and one from this tree.

`documents.py` uses the user and the PDFs of `uploads.py` (with `documents_seed.rb`'s files) and needs Pillow and poppler (`pdftoppm`, `pdftotext`). `DOCUMENTS_KEEP=1` keeps the templates it creates.

`uploads.py` signs in on both servers as a user that `uploads_seed.rb` creates with a known password, and uploads PDFs (form fields, links, 18 pages, a password) and images that the seed builds with HexaPDF and libvips. It needs Pillow, and reads the stored previews through the `rails` service. `UPLOADS_EXTRA_PDFS` (paths separated by `:`) adds uploads of more PDFs, such as forms found in the wild.

`signing.py` compares HTML pages after normalizing tokens, nonces, slugs, origins and indentation; pack tags differ because the Rust server reads the dev asset manifest. `signing.py`, `emails.py` and `webhooks.py` need both job workers: Sidekiq runs inside the `rails` service, and the Rust server needs `JOB_CONCURRENCY` > 0. For the email check, the Rust server needs the same SMTP settings as the `rails` service (`SMTP_ADDRESS=localhost SMTP_PORT=1025 SMTP_ENABLE_STARTTLS=false SMTP_FROM='Contracts <contracts@example.com>'`). `webhooks.py` listens on this machine's `en0` address (`HOOK_HOST`/`HOOK_PORT` override it), which both servers can reach.

`signing_configs.py` stores each signing setting through the `rails` service and restores it afterwards. Its timestamp server (`openssl ts -reply`) listens on `TSA_HOST:TSA_PORT` (default `HOOK_HOST` or 127.0.0.1, port 4598), which both servers must reach. To check PDF/A output, start both servers with `PDF_FORMAT=pdf/a-3b` and run `signing.py` again; it compares the XMP metadata and output intents of the result documents and audit trails.

## Status

Phase 3 ported the JSON API under `/api`: templates, submissions, submitters, form views, the user endpoint, full-text search, invitation emails and webhooks.

Phase 4a ports the recipient signing form at `/s/:slug`:

- The page itself.
- The awaiting, archived, expired, declined and completed pages, and `/success`.
- The view, click_email, values and upload endpoints.
- Saving and completing values (`Submitters::SubmitValues` with conditions, defaults, validation and invite-by-field).
- Declining, with the declined email.
- The completion job: completed submitters, next-party invitations, and the `form.*` and `submission.completed` webhooks.
- Active Storage disk URLs (`/disk/:encoded_key/*filename`).

Phase 4b generates the result documents in the completion job (`signing/results.rs`, a port of `Submissions::GenerateResultAttachments` and `EnsureResultGenerated`). The PDF editing behind it is in `loco_pdf::edit`:

- HexaPDF's text layout, with the same metrics, line wrapping and alignment.
- GoNoto embedded as subset fonts, and Times, Helvetica and Courier with a custom encoding.
- Rotating and flattening pages, annotations and form fields.
- Incremental updates that keep earlier signatures valid.
- `adbe.pkcs7.detached` signatures with the account's `esign_certs`.

`scripts/fetch-fonts.sh` downloads the fonts into `rust/vendor/fonts`. Without them, text falls back to Helvetica, as it does in Rails. The PDFs differ from HexaPDF's byte for byte, so `signing.py` compares rendered pages and checks the signatures with poppler.

Phase 4c adds the audit trail and the completed emails:

- `signing/audit.rs` ports `Submissions::GenerateAuditTrail` and `EnsureAuditGenerated`: documents and checksums, the parties with their verification details and values, and the event log. It is PDF/A-3u with GoNoto, signed like the results, and attached to the submission as `audit_trail`, so `audit_log_url` is filled in the API and webhooks.
- `loco_pdf::edit::compose` is the part of HexaPDF's composer the audit trail uses: frames with floats, text and image boxes, rules, column and table boxes that split across pages.
- `signing/emails.rs` sends `SubmitterMailer#completed_email` to the sender and the BCC addresses, and `#documents_copy_email` to the parties, with the result documents, the audit trail and uploaded files attached (up to 10 MB, `document_filename_format` applied).

`signing.py` compares the audit trails word by word (positions to 0.01 pt; ids, checksums and addresses may differ in text only), as rendered pages (with those words blanked), by metadata and by signature. It compares the words, metadata and signatures of the result PDFs too. Saved documents carry HexaPDF's `Producer` and its zone-less UTC dates, as the Rails documents do.

The rest of Phase 4 adds the links around the signing form:

- `signing/downloads.rs`: `/s/:slug/download` (documents signed so far), `/s/:slug/documents` and `/submitters/:slug/download` (with the `sig` link of documents copy emails), and `/submitters/:id/download` for signed-in users. Links are `/file/…` blob proxy paths with `document_filename_format` applied.
- `signing/start_form.rs`: the share link `/d/:slug` (start, reopen with the `start_form_slug` cookie, the private and completed pages) and resubmitting from the completed pages (`/resubmit_form`). New submissions get the defined and linked parties and the `submission.created` webhook.
- `signing/send_email.rs`: `/send_submission_email`, a documents copy email with a signed download link, once per 30 minutes.
- Delegating (`/s/:slug/delegate`), with the `submitter_versions` row, the invitation to the new email, and the `/s/:slug/delegated` page.
- `loco_rails_compat::cookies` reads and writes Rails' `cookies.encrypted` values, so the `start_form_slug` and `email_2fa_slug` cookies work across both servers. Like Rails, the Rust server does not write these secure cookies on plain-http requests in production.
- Devise's sign-in redirect is now an absolute URL, as in Rails.

- `signing/preview.rs`: the submission preview `/e/:slug` (the target of documents copy links and `{{documents.link}}`), signed out, with the `sig` link, and with the extra controls a signed-in user of the account sees (edit, send email/SMS, sign in person, resubmit, unarchive, the event log, revealing masked values); the 40 minute window and two-factor parties that redirect to `/e/:slug/completed`; the completed page with the copy-to-email form (`?status=error`, `email`); `/e/:slug/download`; and `/p/:slug`, the page a phone opens to draw a signature.

`downloads.py`, `start_form.py` and `preview.py` cover these; `emails.py` also covers delegating and `/send_submission_email`. `start_form.py` sends `X-Forwarded-Proto: https` so that Rails, which runs in production mode, writes its cookies. `preview.py` signs in on both servers as `parity-viewer@example.com`, a user that `seed.rb` creates (run `seed.sh` again on an existing database).

Email two-factor verification (`signing/email_2fa.rs`, `otp.rs`):

- The signing form with `require_email_2fa` renders `submit_form/email_2fa`. `PUT /submit_form_email_2fa` queues `SubmitterMailer#otp_verification_email` (and the `send_2fa_email` event), at most once per 15 seconds; `POST /submit_form_email_2fa` checks the code, records `email_verified` and sets the `email_2fa_slug` cookie.
- The share link asks for a code with `shared_link_2fa`, and when a pending party is reopened without the `start_form_slug` cookie: `start_form/email_verification`, `TemplateMailer#otp_verification_email`, the resend button (`POST /start_form_email_2fa_send`) and `?email_verification`. Resubmitting (`/resubmit_form`) with `shared_link_2fa` asks for a code too.
- `OtpChallenges`: the same HOTP codes, nonces and `otp_challenges` rows as Rails, so a code sent by one server verifies on the other. Codes are reused for 5 minutes and expire after 10; 20 failed attempts in 23 hours (100 overall) answer "too many attempts".
- The `RateLimit` calls of these endpoints (two per 45 seconds, per process) apply as in Rails, which enables them outside multitenant mode too. The bounced-email checks and the `custom_otp_email` sender are multitenant-only and not ported, so `start_form/error` (shown for a bounced address) is never rendered.

`email_2fa.py` covers these. It reads the codes from Mailpit and waits out the send limits between cases.

Result documents and their signatures, continued (issue #5):

- Two or more image documents are also merged into one more result PDF named after the submission, with the pages of the signed image PDFs (and so their signature fields) as HexaPDF imports them (`Editor::merge`).
- `PDF_FORMAT=pdf/a-3b` makes results and audit trails PDF/A-3b (`loco_pdf::edit::pdfa`): HexaPDF's XMP metadata from the information dictionary, the sRGB output intent, and the rebuilt `hmtx` tables of the TrueType fonts in loaded documents (`fix_glyph_widths`). The audit trail's level 3u uses the same code.
- Timestamp servers (`signing/timestamp.rs`, `Submissions::TimestampHandler`): each signature carries the server's RFC 3161 token, with the fallback after a comma and basic-auth credentials from the URL. A failed request embeds the current time instead, as in Rails.
- Custom signing certificates: the PKCS#12 file selected as the default (with OpenSSL's choice of key and certificate), and the `CERTS` environment variable.
- A later party's fonts and images no longer reuse the resource names of an earlier party's. That replaced the earlier text and signature images in multi-party results.
- Interactive forms in the documents get their field appearances as `maybe_flatten_pdf` has HexaPDF create them (`loco_pdf::edit::appearances`), then are flattened: a forced pass with `NeedAppearances`, then the regular one of `flatten` (text fields without appearances, every combo and list box, check boxes and radio buttons without two state appearances). Single-line, comb and multiline text, list boxes, check marks and radio dots, borders, backgrounds, `MK /R` rotation and the `AFNumber_Format`/`AFPercent_Format` actions follow HexaPDF and DocuSeal's patches (no push button appearances).
- Stamp fields (`signing/stamp.rs`, `Submitters::CreateStampAttachment`): completing a party adds its stamp image (`stamp.png`, reused by checksum) as the field's value. The logo and the half transparent white layer are composited as libvips does, and the text is laid out like `Vips::Image.text` (`loco_pdf::text_image`): Pango's runs, wrapping (hyphens inside words), line metrics and the autofit search, shaped with `harfrust` and hinted as fontconfig's `hintslight` has FreeType do. Its font is GoNoto Kurrent, which fontconfig picks for `sans` in the Docker image. The anti-aliasing differs slightly from FreeType's, so the PNG is close to Rails' but not identical: `signing.py` compares stamps with a tolerance and the rest of the result pages exactly.
- Right-to-left text (`loco_domain::bidi`, `TextUtils.maybe_rtl_reverse`) in result documents and the audit trail: Arabic letters in their presentation forms (`ArabicLetterConnector`), then TwitterCldr's own Bidi algorithm with its quirks, and right alignment where Rails uses it. The bidi classes and the `RTL_REGEXP` code points come from Rails (`scripts/dump-bidi-classes.sh`, which also refreshes the test fixture of Rails' output for sample texts).

Combined result documents (`combine_pdf_result_key`):

- `signing/combined.rs` ports `Submissions::GenerateCombinedAttachment` and `EnsureCombinedGenerated`: the last party's documents as `generate_pdfs` fills them, in schema order, then the audit trail in the account's locale, in one PDF signed like the results and attached to the submission as `combined_document`. The completion job generates it before the audit trail, so `combined_document_url` is filled in the API and webhooks.
- `loco_pdf::edit::Editor::import_pages` copies pages with what they reference into another document, as `HexaPDF::Importer` does.
- Downloads (`Submitters.select_attachments_for_download` and `?combined=true` with `build_combined_url`, also on `/e/:slug/download`) and the completed and documents copy emails use the combined document; the emails then leave out the separate audit trail.
- `GET`/`PUT /api/submissions/:id` and `GET /api/submissions` with `include=combined_document_url` generate missing combined documents.
- Unported branches reached from a request (custom certificates, timestamp servers, `PDF_FORMAT=pdf/a-3b`, right-to-left text in the audit trail, …) answer 422 with their "not supported yet" message.

`combined.py` covers these, in its own account so that the setting does not change what the other checks see.

Issue #7 ports the remaining signing-form endpoints and API gaps:

- `POST /s/:slug/invite`, `GET /s/:slug/metadata` (text runs from PDFium, cached in `document_metadata`), `POST /s/:slug/prefill_attachments` and `PUT /start_form_self/:id`.
- The remember-signature cookie (`signature_uuids`, written on upload with `remember_signature=true`) and `signed_signature_uuids` on the form page (`Submitters::FindRememberedSignature`).
- `completed` recipients in `POST /api/submissions` and `PUT /api/submitters/:id`, with default, formula and date values, invite-by-field, the `api_complete_form` event and the completion jobs.
- Prefilled attachment fields: base64 data or `https` URLs (with `DownloadUtils`' checks) of PNG and JPEG images and PDF files; blobs are reused by checksum.
- Share link starts without the requested details render the form with Rails' `field_error_proc` markup, and resubmitting copies the attachments the `default_values` refer to.
- Email message bodies of 2 KB or more have their styles and base64 data stored as `email_message_assets`.
- `POST /api/tools/merge` and `POST /api/tools/verify` (`loco_pdf::signatures` and `loco_pdf::cms`, a PKCS#7 reader that checks RSA signatures as `OpenSSL::PKCS7#verify` does).
- HTML errors without an error page (the 400 of a missing parameter) answer Rails' plain-text failsafe 500.

`create.py` covers the API changes, `start_form.py` the share link changes, and `form_extras.py` and `tools.py` the rest.

Template uploads port `TemplatesUploadsController#create` (`POST /templates_upload`), `TemplateDocumentsController#create` (`POST /templates/:id/documents`), `Templates::CreateAttachments` and `Templates::ProcessDocument` (`templates/`, `loco_pdf::upload`):

- PDFs and images (PNG, JPEG, ICO, BMP; other image types fail as in Rails). Password-protected PDFs get the password prompt and are stored decrypted.
- Form fields extracted from the PDF (`Templates::FindPdfiumAcroFields`), and its `http(s)` links in `metadata.pdf.annotations` (`Templates::BuildPdfiumAnnotations`). See the AcroForm detection paragraph below.
- Blob and attachment rows with Rails' metadata, key order included. Uploaded files are identified by content, as Marcel does.
- `preview_images`: up to 16 pages, with select placeholders hidden and form fields flattened, rendered 1400 px wide. They are written as libvips writes them: quantized by libimagequant 4.2.2 (the version in Rails' image) to a 2-, 4- or 8-bit palette, with the same `eXIf` and `pHYs` chunks. Images are turned upright and scaled to 1400 px.
- The `template.created` webhook and the search entry. A failed upload keeps the template and documents created so far, as in Rails.
- `Templates::BuildImagePagePdf` (`loco_pdf::image_page`), byte for byte. Nothing calls it yet; Rails uses it to edit documents in the template builder.
- `POST /api/templates` does not exist in this edition: like Rails, the Rust server answers 404, and `{"message": "This feature is not available in this edition"}` for `/api/templates/pdf`, `…/docx` and the other enterprise paths. Unrouted methods now answer 404 instead of 405, and unrouted paths pick HTML or JSON from the `Accept` header, as `ErrorsController` does.

AcroForm field detection (issue #10, `loco_pdf::upload`) gives the same fields and links as Rails:

- Field types: text, cells (comb fields with `MaxLen`, as `cell_w`), dates (`AFDate_` actions, with the format from the format or keystroke script), checkboxes, radio groups (from `/Opt` or from the export values; numeric and single export values become empty options; an `/Opt` that does not match the widgets is replaced with empty options), selects (combo boxes without placeholders; the value only counts when the appearance draws it), signatures and initials. List boxes and push buttons are skipped, and so are fields with a default value.
- Areas: widgets grouped into fields as Rails groups them (by field, by widget for detached widgets and unnamed fields), ordered by control index, on rotated pages and on media and crop boxes that do not start at 0,0. Zero-sized widgets are dropped.
- Names, descriptions (`TU`), `required`, alignment (`Q`), and widgets that are not in the form's field tree (read from their own dictionary when the file has an AcroForm or contains `/Form`).
- Links: `http(s)` URIs only, with the 250-link limit checked before each page, as in Rails (so a page can take the count past 250).
- Rails' `PDFium` build reads checkbox and radio states and export values through its own "raw" functions; the Rust server loads the page's form view so that the standard functions return the same values.

`uploads.py` compares these through uploads and added documents, including the HexaPDF fixtures for each branch and, with `UPLOADS_EXTRA_PDFS`, real forms (IRS W-9, W-4, W-8BEN, 1040, 4506-T, SS-4, 8822, GSA SF1449, OPM SF2809 matched). `crates/pdf/tests/upload.rs` checks the fixtures against Rails' stored JSON, float digits included. Replacing documents with `clone_and_replace` uses it too (see below); MCP's `create_template` is ported with its endpoint (#21).

Preview pages of PDFs come out pixel for pixel as in Rails, although the two `PDFium` builds differ. Rails' build reads checkbox and radio states through its own "raw" functions; the Rust server loads the page's form view instead, so the standard functions see them too. Previews of uploaded images differ slightly (mean difference below 0.3 of 255), because `image`'s filters replace libvips' resize, so their palettes can have a few more or fewer colors. The PNG compression differs as well, so preview byte sizes and checksums are not the same as Rails'.

The document page endpoints around the template builder:

- `template_preview.rs`: the lazy `/preview/:signed_key/:page` images (`PreviewDocumentPageController`). A page without a stored preview is rendered with PDFium and stored as `"#{page}.jpg"` with Rails' blob metadata; stored previews redirect to their disk URL.
- `loco_pdf::jpeg` writes these JPEGs as libvips with libjpeg-turbo does (`interlace: true, Q: PAGE_QUALITY`): its EXIF block, 4:2:0, the islow DCT, the simple progression script and optimized Huffman tables. The files are byte for byte Rails'.
- `/templates/:id/preview` (`TemplatesPreviewController`): the read-only builder in the `plain` layout, with `Templates.serialize_for_builder` as `data-template`.
- `/templates/:id/documents_page_objects` (`TemplateDocumentsPageObjectsController`): `loco_pdf::pages` flattens the page, unwraps form XObjects and applies the rotation through PDFium, as `lib/pdfium.rb` does, and sorts the characters with musl's `qsort_r` (what Ruby's `sort` calls in the Rails image).
- `loco_rails_compat::json` writes floats as the `json` gem (2.21, `fpconv`) does, so `render json:` bodies match Rails' digits. `api::rails_json` uses it for every response.

`previews.py` covers these. `/templates/:id/preview` in the Hotwire Native apps answers 422.

The template builder's document edits (issue #12):

- `templates/modify.rs` ports `TemplateDocumentsModifyController` and `Templates::ModifyDocuments`. The layout is validated as Rails validates it (422 `unable_to_save`; 400 without `documents`). Unchanged documents are kept, and changed ones are built again. Pages are reordered, moved between documents (`replaced_page`), turned and redacted. Field areas follow their pages (turned with them), fields left without areas are removed, and so are the conditions on them.
- `loco_pdf::modify` builds the PDFs with `PDFium` as `lib/pdfium.rb` does: `FPDF_ImportPages` per run of pages, then `Pdfium::Page#redact` (flatten, unwrap the form XObjects under a box, remove the covered characters and rewrite the rest of their text objects in Helvetica, redact image objects, draw the black boxes, drop blank text), then the turns.
- Rails' `PDFium` build adds `FPDF_ImportAcroForm` and `FPDF_RemoveOrphanObjects`, which the public builds lack. `loco_pdf::acroform` does their work on the saved file with lopdf. It copies the field trees whose `/Parent` the public `FPDF_ImportPages` leaves pointing into the source. It registers the root fields in page order (`name_1` for a taken name) with `/DA`, `/DR`, `/Q` and `/NeedAppearances` from the sources. Flattened fields leave `/Fields`, and after a redaction unreferenced objects (the redacted text's fonts) are removed. Without widgets there is no `/AcroForm`, as in Rails.
- Images follow `ModifyDocuments` and libvips (`templates/images.rs`). An image page in a PDF entry is its first preview, flattened, redacted and turned, as a palette PNG in a page (`BuildImagePagePdf`). The page takes the entry's PDF paper size, the image's own shape, or the account's paper for scans. An image alone is turned or redacted and written again as JPEG (Q 90) or PNG. Redacted image objects in PDFs become JPEGs (Q 50). `loco_pdf::jpeg::encode_baseline` writes these JPEGs byte for byte as libvips does with `strip: true`: baseline, standard Huffman tables, 4:2:0 below Q 90.
- `GET /templates/:id/documents` (`TemplateDocumentsController#index`): the schema documents' signed proxy paths, valid for five minutes.
- `templates/clone_replace.rs` ports `TemplatesCloneAndReplaceController`, `Templates::Clone`, `Templates::ReplaceAttachments` and `Templates::CloneAttachments`. The new template is named after the first file. The uploads replace the first documents and take over their areas, and an upload whose pages no field uses brings its form fields (inserted at Rails' index, `pending_fields` for the first). The other documents are copied. It answers HTML (redirect to the builder, or the password prompt) or JSON.

`documents.py` covers these. The PDFs differ from Rails' in their bytes (another `PDFium` build, and lopdf's rewrite), so it compares their rendered pages, text, field names, and the objects that still hold redacted text. After a redaction, Rails' `FPDF_RemoveOrphanObjects` can leave a cross-reference entry without its object; readers rebuild the table, and the Rust files don't have this. Previews of image documents are resized by `image` instead of libvips (as for uploads), so a 2-bit (four color) preview can get another palette from the same image. The script reports that as known.

Field detection (`POST /templates/:id/detect_fields`, issue #11) ports `TemplatesDetectFieldsController`, `Templates::DetectFields` and `Templates::ImageToFields` (`templates/detect_fields.rs`, the `detect` crate):

- The same ONNX model (`model_704_int8`, docusealco/fields-detection 2.0.0) runs through `ort`, with the inputs Rails gives it: pages rendered by PDFium at the model's resolution, or the image document's first preview, trimmed, padded and resized as libvips does it.
- The detections are filtered, merged and sorted as in Rails (non-maximum suppression, overlapping boxes, Numo's sort order). They are then joined with the page's characters and lines (`loco_pdf::pages::detect_page`), which give fields their labels, types (date, signature, number, checkbox, …) and underscore blanks.
- The response is the same server-sent event stream, one `{attachment_uuid, page, fields}` event per page and then `{completed: true}`. As with `ActionController::Live`, an error ends the stream without `completed`, and signed-out requests get the 500 page.
- `scripts/fetch-onnx.sh` provides the model and runtime for development and CI. The Dockerfile now checks the model's checksum.

`detect_fields.py` compares the event streams with Rails' for whole templates, single pages, image documents, parameter variants, errors in the stream and authorization. `crates/detect/tests/golden.rs` checks the fields against Rails' output for fixture files. ONNX Runtime picks its int8 kernels by CPU, so there each box only has to overlap Rails' by an intersection over union of at least 0.95; the number, order and types of the fields are compared exactly, and the fixtures' detections score well clear of the confidence thresholds.

The template builder page and its editing endpoints (issue #14, `templates/builder.rs`):

- `GET /templates/:id/edit` (`TemplatesController#edit`): the builder in the `plain` layout, with `Templates.serialize_for_builder` as `data-template`, the account's custom fields, date formats and autosave configs, the revisions menu when the template has versions, and the app tour for users created in the last two weeks or with `?tour=true` (the `show_app_tour` user config, `t('app_tour')` in file order, and the start-tour form).
- `GET /templates/new` and `POST /templates`: the new template modal (`templates/_file_form`, filled from `template[name]` and `folder_name`), and the empty template it creates in the found or created folder, with the `template.created` webhook and the search entry, then the redirect to the builder.
- `PUT`/`PATCH /templates/:id` (`#update`): the builder's save, permitted as `template_params` permits it (schema, parties, fields with their areas, conditions, options, validation and preferences, `variables_schema`). As with Active Record's dirty tracking, a column is written only when its JSON text changes, and `updated_at` only moves when something was written. Every save enqueues `template.updated`; a new name reindexes the search entry. 400 without `template`.
- `DELETE /templates/:id` (`#destroy`): archives with `template.archived`, or deletes with `permanently=true`, then redirects back (`redirect_back` with Rails' same-host check on the `Referer`) with the notice.
- `POST /templates/:id/recipients` (`TemplatesRecipientsController`): the recipients form, with the `option` values (`is_requester`, `not_set`, `linked_to_…`, `invite_by_…`, `optional_invite_by_…`), blank values dropped, `order` kept only when it differs from the position, and the keys in Rails' order.
- `GET /templates/:id/form` (`TemplatesFormPreviewController`): the signing form of a party (`uuid`, else the first) as unsaved records, in dry-run mode under the preview banner with the party switcher. `submit_form/show.html` takes the banner and the `dry_run`, `expand` and `scroll_padding` locals.
- `templates/settings.rs` ports `TemplatesPreferencesController`. That is the preferences modal (`GET /templates/:id/preferences`, as a page or a `Turbo-Frame` modal) with its email, form, recipients, prefillable-field and API tabs. Saving (`POST`) follows the controller: the permitted keys, `true`/`false` cast to booleans, blank values dropped, per-party emails only with `request_email_per_submitter=1`, and `default_expire_at` parsed in the account's time zone and stored in UTC. Resetting the email preferences (`DELETE ?config_key=`) answers Rails' turbo-stream replace of the form.
- `POST /templates/:id/prefillable_fields` (`TemplatesPrefillableFieldsController`) toggles `prefillable`/`readonly` and answers the `prefillable_fields_list` turbo-stream.
- `GET /templates/:id/code_modal` (`TemplatesCodeModalController`) uses the application layout, or turbo-rails' frame layout (`layouts/turbo_rails_frame.html`) for `Turbo-Frame` requests, with the test-mode sharing toggle.
- Saved JSON columns are written as Active Support encodes them (`<`, `>`, `&` escaped) and only when the stored text differs.
- JSON bodies are deep-munged (`null`s leave arrays) and wrapped under `template` (`wrap_parameters`) as in Rails. `permit` keeps `fields_for`-style hashes (`{"0" => {...}}`) as hashes (`Rule::EachElement`), and an array `default_value` follows `preferences`, as in Rails' key order.
- HTML redirects now carry Rails' `Content-Type: text/html; charset=utf-8`.
- `loco_views::I18n::section` returns a hash of translations in file order, as `t('app_tour').to_json` does.
- `TemplatesDebugController` is routed only in development, so `/templates/:id/debug` answers 404 on both servers.

`builder.py` and `template_settings.py` cover these. Each write runs on one backend, then the template row is restored and the same request runs on the other. The script compares the responses, the stored columns, whether `updated_at` moved, the search entry and the captured webhooks. The new template modal, the builder, the form preview, the code modal and the preferences modal outside a frame answer 422 in the Hotwire Native apps. So do form previews of templates with dynamic documents, and `default_expire_at` values other than `datetime-local` and `YYYY-MM-DD[ HH:MM[:SS]]` strings, which Rails reads with `Time.zone.parse`.

Template versions, folders, sharing and the archive (issue #15):

- `templates/versions.rs` ports `TemplatesVersionsController` and `TemplateVersions`: the builder's revisions menu (index, `show` as `TemplateVersions.serialize`) and `POST`, which finds or creates the `template_versions` row for the current state and answers `head :ok`.
- `templates/folders.rs` ports `TemplateFoldersController` (`/folders/:id/edit` and renaming with `PUT`/`PATCH`, refused for the default folder), `TemplatesFoldersController` (moving a template into `parent / name`, creating the folders that are missing) and `TemplateFoldersAutocompleteController` (top-level names, `parent / name`, `parent_name=`), with Rails' notices, alerts and redirects.
- `templates/sharing.rs` ports `TemplatesShareLinkController` (the modal in its states, and `POST` turning the link on or off with `head :ok` or a redirect to `redir`), `TemplatesShareLinkQrController` (the printable QR page for A4 and Letter, and its disabled page) and `TemplateSharingsTestingController` (creating the linked testing account when needed, sharing and unsharing).
- `qr.rs` ports `rqrcode_core` 2.1.0 and `rqrcode`'s SVG export: the share link QR code is byte for byte Rails' `RQRCode::QRCode.new(url, level: :m).as_svg(viewbox: true)`. `rqrcode_core` picks the mask with its own penalty rules, so QR crates that follow ISO 18004 would pick other masks. `tests/fixtures/qr-golden.json` holds SVGs Rails generated.
- `templates/clone.rs` ports `TemplatesCloneController` (the clone modal, and `POST` with `Templates::Clone` and `Templates::CloneAttachments`, the `template.created` webhook and the search entry, then the redirect to the builder) and `TemplatesRestoreController` (unarchiving with `template.updated`).
- `templates/listings.rs` ports `TemplateFoldersController#show` (`/folders/:id`: subfolders and templates, search, ordering by name, last use or creation, the `dashboard_templates_order` cookie, pagination), `TemplatesArchivedController` and `TemplatesSharedController`, with the `templates/_template` cards, `shared/_pagination` and `shared/_search_input`.
- The flash is taken from the session when a request first reads or sets it, as in Rails, so a request that does neither (such as `head :ok`) leaves it for the next page.

`folders.py` covers these. `folders_seed.rb` creates a user with a known password in an account of its own, templates in nested folders, an archived template with submissions, and a template of another account. Each write runs on Rails, the database is put back, and the same request runs on the Rust server; the script compares the responses, the stored rows and the webhooks. Every endpoint is also checked with another account's records, missing ids and signed out.

The submission and submitter pages (issue #17, `submissions/`, `submitters/`):

- `GET /submissions/:id` (`SubmissionsController#show`): `submissions/show` in the `plain` layout, rendered by the same code as the signed-in submission preview (`signing/preview.rs`), for submissions in progress, completed, declined, expiring and archived.
- `DELETE /submissions/:id`: archiving with `submission.archived`, or deleting with `permanently=true` (rows and attachments, files purged later), then back to the `Referer` on the same host, else the template page or `/`.
- `POST /submissions/:id/unarchive` (`updated_at` moves only when it was archived) and `POST /submissions/:id/resend_email`, which this edition always denies (`:manage, :resend_all` is never granted).
- `GET /submissions/:id/download` (`SubmissionsDownloadController`): the last completed party's documents, generated when missing, or `?combined=true`; 404 before any party completes.
- `GET /submissions/:id/events` (`SubmissionEventsController`): the event log modal, with the creation line, events in the account's time zone, devices from the user agent, emails, delegations and the contact changes recorded in `submitter_versions`.
- `POST /submitters/:id/send_email` (the invitation again, marking it sent), `PUT /submitters_resubmit/:id` (a new submission with the party's values, attachments and documents, for the party's own user within a month of completing) and `GET /submitters_autocomplete` (full-text and plain search by email, name or phone, as `Submitters.search`).
- `GET /submitters/:id/edit` and `PUT`/`PATCH /submitters/:id` (`SubmittersController`): the edit recipient modal (with `submissions/_send_email` without per-party messages), and saving the name, email and phone. A changed email or phone (or the name of a party known only by name) gives the party a new link: the old slug and contact details go to `submitter_versions`, and the values lose the party's signatures, initials, phone and verification fields. A custom message (`is_custom_message=1`) is stored as an `email_message`; `send_email=1` sends the invitation again. Parties that started or finished the form, and submissions that are completed, archived or expired, or whose template is archived, are refused with Rails' alert. 400 (Rails' failsafe 500) without `submitter`.
- `SubmissionsDebugController` is routed only in development, so `/s/:slug/debug` answers 404 on both servers.

`submissions.py` covers these. Writes run on a submission of their own per backend; the script compares the responses, the flash, the stored rows, the Mailpit messages and the webhooks.

Account and personal settings (issue #18, `settings/`):

- `GET /settings` (`SettingsController`): the settings menu, with the links of `shared/_settings_nav` as this edition shows them outside multitenant and demo mode (email and storage only without `SMTP_ADDRESS` or a storage bucket in the environment).
- `/settings/account` (`AccountsController`): the account form with the preferences toggles, the time zone select (`ActiveSupport::TimeZone.all`, with an IANA zone that is not one of them first, as `TZInfo` names it), `?reindex=true` and the app tour (`shared/_app_tour`). Saving checks the app URL as `URI.parse` does and stores it encrypted; the notice is in the new locale. `DELETE` fails with 500 before changing anything, as in Rails (`skip_reconfirmation!` does not exist without `:confirmable`).
- `/settings/personalization` (`PersonalizationSettingsController`): the email templates (falling back to the first account's), the completed form message and button, the policy links and the confetti toggle; saving drops blank hash values and removes a blank config.
- `/settings/notifications` (`NotificationsSettingsController`): the completed-email toggle, the BCC address and the reminder durations.
- `/settings/esign` (`EsignSettingsController`): the signing certificates and their expiry, the upload modal (`/settings/esign/new`, and its turbo-stream with errors), uploading a PKCS#12 file as the default (`loco_pdf::pkcs12` picks the certificate OpenSSL picks and gives OpenSSL's errors for a wrong password or a file that is not PKCS#12; legacy RC2 files work), choosing the default and removing a certificate.
- `POST`/`DELETE /account_configs`, `POST /account_custom_fields`, `POST /user_configs` and `DELETE /encrypted_user_configs/:id`, with their allowed keys, the `"1"`/`"0"` booleans and CanCan's alert.
- `/user_signature` and `/user_initials` (`UserSignaturesController`, `UserInitialsController`): the edit modal or page, saving an uploaded or drawn image as an attachment of the user with its `user_configs` row, and removing it.

`settings.py` covers these, with `ar_encryption.py` to read and write the encrypted configs without Ruby. It seeds its own accounts over SQL; each write runs on Rails, the database is put back, and the same request runs on the Rust server. The script compares the pages (in English and German, with a Rails and an IANA time zone, as pages and in a Turbo frame), the responses, the flash and the stored rows, attachments and blobs.

These settings branches answer 422: the settings pages and modals in the Hotwire Native apps; app URLs whose host is an IP literal in brackets; policy links that are not text; certificate uploads without a password field; and PKCS#12 files `loco_pdf::pkcs12` cannot read as OpenSSL would (BER or non-DER encodings, a blank password with a MAC that needs OpenSSL's retry without one, non-RSA keys).

Users, the profile and the authentication settings (issue #19, `settings/users.rs`, `settings/profile.rs`):

- `GET /settings/users`, `/settings/users/archived`, `/settings/users/integration` and any other `/settings/users/:status` (`UsersController#index`): the active, archived and embedding users of the account with their menus, last sessions in the account's time zone and locale, the bottom links and pagination. `.csv` (or `Accept: text/csv`) sends `Users.generate_csv` of the whole list (`CSVSafe`, Ruby's quoting, times as `Time#to_s`); `.json` answers 406, and signed-out CSV and JSON requests get Devise's 401.
- `GET /users/new` and `/users/:id/edit` (the modal as a page or in a Turbo frame) with `users/_form`: the two-factor select for other users who have it on, the role select, and the reset password link.
- `POST /users`: a new user (a random password when none is given, always the admin role), or an archived user of the account with that email invited again (new names, a new random password, unarchived). Then `UserMailer#invitation_email` runs as a job: a reset-password token, the email in the account's locale, and a `user_invitation` email event. An active user with that email gets "already exists"; other errors are Devise validatable's and the model's (presence, uniqueness, both email formats, password length), shown with `field_error_proc` in the turbo-stream modal.
- `PUT`/`PATCH /users/:id`: names, email, role and two-factor (not one's own two-factor or role), `compact_blank` of the values, unarchiving with `user[archived_at]=`, and `user[account_id]` limited to the current account (404 otherwise). Passwords are never changed here. `DELETE /users/:id` archives (not oneself).
- Saving users strips every name and email as the `strip_attributes` gem does (Unicode whitespace and zero-width characters, blank becomes `NULL`), then Devise downcases and strips the email. As with Active Record's dirty tracking, `updated_at` only moves when a value changed.
- `PUT /users/:id/send_reset_password` (`UsersSendResetPasswordController`): Devise's reset email unless one was sent in the last ten minutes. Reset emails (also from `POST /password`) now record their `reset_password_instructions` email event, as `devise_mail` tags them.
- `/settings/profile` (`ProfileController`): the profile page with the saved signature and initials and the two-factor state; `update_contact` (names and email, with the unsaved values and errors on the page, including in the navbar); `update_password` (Devise's `update_with_password`, then `bypass_sign_in`, so the session keeps working). `PATCH /settings/profile/update_app_url` is routed in Rails without an action, so it answers 404 on both servers.
- `/mfa_setup` (`MfaSetupController`): the setup page and modal with the secret generated and saved on first view and the provisioning URI as `RQRCode`'s level H SVG (`qr.rs` takes `svg_attributes`), the removal modal, enabling and removing with `validate_and_consume_otp!` (one code per timestep, the current timestep stored), the turbo-stream errors, failed removal codes counted by Lockable, and the per-user limit of five tries in five minutes ("Too many requests").
- `POST /testing_account` switches to the account's testing user (creating the testing account and its user as `Accounts.find_or_create_testing_user` does); `DELETE` switches back.
- `/settings/sso` and `/settings/sms`: this edition's placeholders.
- Failed sign-in and two-factor removal attempts no longer move `updated_at` unless they lock the account, as Devise's `increment_counter` leaves it. The test mode banner links to `/testing_api_settings` and renders its exit button as Rails does.
- `SendConfirmationInstructionsJob` is never enqueued: `User` is not `:confirmable`, so `pending_reconfirmation?` is `nil` after every email change, and the unconfirmed-email notes in the views never show. Nothing is ported for it.

`users.py` covers these. It seeds its own accounts over SQL; each write runs on Rails, the database is put back, and the same request runs on the Rust server. The script compares the pages (in English and German, paginated, as pages and in a Turbo frame), the CSV, the responses, the flash, the stored rows, the email events and the Mailpit messages. It reads the secret Rails generates with `ar_encryption.py` to compute two-factor codes. The Rails service needs a working Sidekiq for the invitation emails: a Redis that cannot save its snapshot (`MISCONF`) makes `POST /users` fail with 500 after saving the user.

These users and profile branches answer 422: the users, profile, two-factor, SSO and SMS pages and modals in the Hotwire Native apps; `user[archived_at]` set to a time (Rails parses it); creating a user with `archived_at` or with two-factor on; re-inviting an archived user whose stored email fails the model's format; list formats other than HTML, CSV and JSON; changing the password while impersonating; confirming two-factor before a secret exists; and a wrong removal code that would lock the account (Lockable then sends Devise's unlock email, which this app cannot build).

Integration settings (issue #20, `settings/api_tokens.rs`, `settings/webhooks.rs`, `settings/integrations.rs`):

- `/settings/api` (`ApiSettingsController`): the obscured token (created on first view, as `user.access_token` does), the test mode toggle and the three curl samples, highlighted as `HighlightCode` does (`highlight.rs` ports Rouge 4.7's `Shell` and `JSON` lexers and its `HTMLInline` formatter with `base16.dark`). `POST` rotates the token. `/settings/reveal_access_token` (`RevealAccessTokenController`): the password modal, the token stream for the right password, the 422 modal stream for a wrong one, and the four tries a minute per user. `/testing_api_settings` (`TestingApiSettingsController`): the test mode modal with the token and the webhook form; outside a testing account, CanCan's alert.
- `/settings/webhooks` (`WebhookSettingsController`): the list with several webhooks, else the one webhook's page (or the new webhook form): the URL form, the event toggles, the event log with its status tabs and Pagy's countless pagination (`page`, `limit`), or the example `form.completed` payload of the last completed party (`JSON.pretty_generate`, highlighted) with the test button. `new`, `create` (`events` default to none, `sha1`, a `whsec_` HMAC secret), `update`, `destroy` and `resend`, which runs `SendTestWebhookRequestJob` (signed, with the extra header, no event recorded; CanCan's alert without a completed party).
- `WebhookEventsController`: the event drawer (attempts with Rack's status texts, the next retry with `distance_of_time_in_words`, the payload as the job would send it), `resend` (the event's job again with `MANUAL_ATTEMPT`, and the stream with the polling form) and `refresh` (`head :ok` until a new attempt, then the row and drawer streams).
- `WebhookSecretController` (one extra header, validated as `\A[\w-]+\z`), `WebhookHmacController` and `WebhookPreferencesController`.
- `/settings/email` (`EmailSmtpSettingsController`): the SMTP form, saving with `SettingsMailer#smtp_successful_setup` through the new settings (the mailer now reloads the stored settings after they change, as Rails reads them for every email), the 422 page with Ruby's error message for missing parameters, and `DELETE`.
- `/settings/storage` (`StorageSettingsController`): the four service forms, and saving with `LoadActiveStorageConfigs.reload` (the storage services can now be replaced at runtime).
- `POST /settings/search_entries_reindex`: `ReindexAllSearchEntriesJob` (`SearchEntries.reindex_all`) and the first account's `fulltext_search` config.
- `POST /timestamp_server` (`TimestampServerController`): the test `TimeStampReq` (SHA-256 of `test`, basic auth from the URL, without the query), then saving, the `invalid_timeserver` alert for a non-200 or empty answer, or removing it for a blank value.
- `POST /verify_pdf_signature` (`VerifyPdfSignatureController`): the `verify_pdf_signature/_result` stream for each file, sharing `VerifyPdfSignature` with `/api/tools/verify` (`api::tools::verify_pdf`), or `invalid_pdf`.
- Encrypted configs and webhook columns are written with Active Support's JSON escaping, as `coder: JSON` does in this app.

`integrations.py` covers these. It seeds its own accounts over SQL (and through Rails for encrypted rows); each write runs on Rails, the database is put back, and the same request runs on the Rust server. It compares the pages (en-US, de-DE, en-GB, as pages and in Turbo frames), the responses, the flash, the stored rows (encrypted columns decrypted), the requests a capture server receives (test webhooks, resent events, timestamp requests, with the signatures checked) and the Mailpit messages. `python3 integrations.py api webhooks …` runs only some sections (`pages`, `webhook_pages`, `api`, `webhooks`, `email`, `storage`, `reindex`, `timestamp`, `verify`, `native`). The storage check switches Rails to the saved services for a moment and back to disk.

These integration branches answer 422: the pages and modals in the Hotwire Native apps; SMTP settings whose test email fails (Rails shows the `Net::SMTP` error; the settings are saved first, as in Rails); timestamp server URLs that are not `http(s)` URLs with a host; and the `/verify_pdf_signature` cases `/api/tools/verify` does not support (timestamp signatures, revisions ending in `%%EOF` after the last signature, custom and `CERTS`/`TRUSTED_CERTS` certificates).

Embed scripts (issue #22, `routes/embed_scripts.rs`): `GET /js/:filename` (`EmbedScriptsController`). This edition has no embedded components, so Rails answers every file name with the same placeholder script, which defines `docuseal-builder` and `docuseal-form` elements saying they are not available; the Rust server serves the same script as `application/javascript`. The route matches as Rails' `/js/:filename(.:format)` does (one optional extension, a trailing slash allowed; other paths 404), with `Rack::ETag`'s weak ETag and `Cache-Control` and `Rack::ConditionalGet`'s 304. No branch is left unported; the real embedding components (`docuseal-builder`, `docuseal-form`) are not part of this edition in either backend. `embed_scripts.py` covers this.

Submission exports (issue #23, `submissions/export.rs`, `xlsx.rs`, `csv.rs`):

- `GET /templates/:id/submissions_export/new` (`SubmissionsExportController#new`): the export modal, whose XLSX and CSV buttons pass on the search and filter parameters (`button_to`'s hidden fields, sorted by name, the path's `template_id` included).
- `GET /templates/:id/submissions_export` with `format=csv` or `format=xlsx`, or `.csv`/`.xlsx` (`#index`, `Submissions::GenerateExportFiles`): the template's submissions in the account, active or archived (`archived=true`), with `q` (`Submissions.search` with `search_values: true`; Arel casts the term through the JSON `values` column, so the values only match when stored as a string) and `Submissions::Filter`, ordered by id. Columns are built as in Rails: per party (in the submitters' physical order, as Rails' unordered preload returns them, not by id; prefixed with the party's name when there are several) the non-blank name, email, phone, status, completion time (`Time#to_s`) and signing link, then each field (named, or numbered by type with `I18n.t("#{type}_field")`, Rails' "Translation missing" text included), with signature and image fields as file links and file fields as lists of links, then the documents of the last party to complete. The header is every column name in order of appearance; a row takes the first value of each name.
- CSV as `CSVSafe` writes it (`'` before `- = + @ % |`, CR and tab; numbers left alone; lists and objects as Ruby's `inspect`), with Ruby's quoting. XLSX as `xlsxtream` 3.1 writes it: one worksheet named after today's date, inline strings with its XML and `_xHHHH_` escaping, numbers and booleans as typed cells, the same parts in the same order (deflated; zip timestamps differ).
- `send_data`'s headers: `text/csv` or `application/octet-stream`, `Content-Transfer-Encoding: binary`, and `Content-Disposition` with the template name transliterated as `I18n.transliterate` does in the account's locale (rails-i18n's rules for German, French and Portuguese) for the plain `filename`.
- Signed out: Devise's 401 for CSV (`text/csv`), XLSX (`text/html`) and JSON, the sign-in redirect otherwise. A missing template in a CSV request gets the 404 page as `text/csv`.
- `csv.rs` now holds `CSVSafe`'s full list of formula characters, which the users CSV (`/settings/users.csv`) uses too.

`exports.py` covers these. It seeds its own accounts over SQL and compares the modal (as a page and in a Turbo frame), the CSV and every part of the XLSX for each search and filter, in English and German, the headers, and the signed-out, missing and other-account responses.

These export branches answer 422: formats other than CSV and XLSX (Rails answers 204 for JSON and fails with 500 without a format), the modal in the Hotwire Native apps, and template names with non-ASCII characters in Ukrainian accounts (rails-i18n transliterates those with a Proc that is not ported).

Expiration and the remaining background jobs (issue #24):

- `expiration.rs` ports `ProcessSubmissionExpiredJob`. Creating a submission with an `expire_at` (`POST /api/submissions`, `/api/submissions/init`, `/api/submissions/emails` and `/api/templates/:id/submissions`, and the share link `/d/:slug` with the template's default expiration) and changing `expire_at` through `PUT /api/submissions/:id` schedule it on the `rust_jobs` queue with `run_at` set to `expire_at`, as `perform_at` does in Sidekiq. At that time it sends `submission.expired` (`SendSubmissionExpiredWebhookRequestJob`: the API serialization of the submission, retried after `2^attempt` minutes up to 10 times), unless the submission is gone, archived or completed, a party declined, its template was archived, or its `expire_at` changed since (`expire_at.to_i` is in the payload; the job for the new time sends it).
- Scheduled jobs: `loco_jobs::enqueue` with `EnqueueOptions { run_at }` keeps a job in `rust_jobs` until `run_at`; workers poll every second, so it runs within about a second of its time. Rails has no recurring jobs in this edition (its `recurrent` queue is empty), so there is no cron-like scheduler.
- `submission.archived` and `template.archived` are sent everywhere Rails sends them: the API (`PUT` with `archived` and `DELETE`), the submission page (`DELETE /submissions/:id`) and the template page (`DELETE /templates/:id`).
- With these, every Sidekiq job of this edition has a Rust counterpart, except `SendConfirmationInstructionsJob`, which Rails only enqueues for Devise's `:confirmable`, a module `User` does not use.

`webhooks.py` covers these: `submission.expired` after creating through the API and the share link, after a `PUT` that moves `expire_at` (one webhook, for the new time), and none after archiving or declining first.

Cutover packaging (issue #25):

- `rust/Dockerfile` builds the server image with the assets, pdfium, the fonts and the ONNX model (see "Docker image"). `compose.local.yml` and the chart use it; the chart's env drops Puma, Sidekiq and Redis settings for `JOB_CONCURRENCY` and `DATABASE_POOL`.
- `migrations/` starts with the Rails schema as a baseline, which the server adopts on a database Rails migrated (see "Schema and migrations"). Expirations that Sidekiq scheduled in Redis are scheduled again on `rust_jobs`. The server refuses to start on a database at another Rails version.
- Without `SECRET_KEY_BASE`, production boot writes `$WORKDIR/docuseal.env` as `config/dotenv.rb` does. `DATABASE_HOST`/`_USER`/`_PASSWORD`/`_NAME` are escaped in the connection URL.
- `cutover.py` passes on a database Rails produced, except for `/` (below). It found three differences, now fixed: the order of a submission's parties in the API and webhooks (Rails' unordered preload returns them as Postgres scans them, not by id), Devise 5's "Invalid email or password." (the key is lowercased), and line breaks before `</button>` on the sign-in, password, two-factor and setup pages.
- Rails sessions and remember-me cookies are not carried over: users sign in again after the cutover. Jobs waiting in Sidekiq's queues (other than expirations) are not moved; stop Rails' workers once its queues are empty.

Removing the Rails backend (issue #26):

- The Ruby code, the Gemfile, the Rails configuration, `db/`, `spec/`, `bin/`, the Procfiles and the Rails `Dockerfile` are gone, and so are the RuboCop, Erblint, Brakeman and RSpec CI jobs and the Rails image of the `Build Docker Images` workflow. What the Rust server and the asset build read stays where it was: `app/javascript`, `app/views/icons`, `app/views/errors`, `config/locales`, `config/webpack`, `config/shakapacker.yml`, `public/`, `package.json` and the Tailwind and PostCSS configuration. `docs/` stays.
- `lib/pdf_icons` (the check mark, paperclip and logos drawn into result documents and the audit trail) moved to `rust/data/pdf_icons`. Before, `rust/Dockerfile` copied only `rust/` into its build stage, so those `include_bytes!` paths were outside it. The sample PDF, image and Word document of `spec/fixtures` moved to `rust/fixtures` for the tests and parity scripts.
- Tailwind scans `rust/templates` and the Rust code that writes classes instead of the ERB views (see "Running"). The form stylesheet builds byte for byte as before. The application stylesheet keeps every rule a Rust page uses, and Rails' `shared/_classes.html.erb` list of classes set from code becomes its safelist. It drops 116 selectors whose classes only unported pages and branches use: the landing page, the dashboard and its filters, search, the template page, the add recipients modal and the Hotwire Native layouts. Those return when their templates are ported.
- A new CI job, `Assets`, builds the bundles, which the RSpec job used to do.
- The `rails` dev service builds from the last commit with the Rails code (see "Rails reference").
- Apart from the smaller application stylesheet, the Rust server is unchanged: no route, page or job changed, and no new branch answers 422.

`assets.py` covers the stylesheets.

These parts return 422 ("not supported yet") or are still missing:

- The dashboard at `/` (`DashboardController#index`: the template list, folders and uploads) is a placeholder page until issue #16 ports it; `cutover.py` reports it as a difference.

- Field detection with a model other than the v2 one (without an `orig_target_sizes` input), and image documents whose first preview is a JPEG, a grayscale PNG or a 16-bit PNG.

- These result documents fail the completion job with "not supported yet":
  - dynamic documents;
  - form field appearances where HexaPDF would fail and Rails would leave the form unflattened: text the field's font cannot encode, embedded TrueType or symbol fonts, CMYK text, `AFTime_Format`, combo boxes with several values, and list box values that are not options;
  - signing with the `docuseal_aatl` certificate without `CERTS`, with a certificate without its private key, or with a non-RSA key.
- Share link email two-factor verification for a party without an email (a `link_form_fields` without `email`) answers 422.
- The submission preview `/e/:slug` in the mobile app (`Hotwire Native` user agents) and for dynamic documents answers 422.
- The signed-out landing page at `/` (Rails renders it; the Rust server redirects to sign-in).
- Dynamic documents (422 on the page; Phase 5).
- `/templates/:id/preview` in the Hotwire Native apps (422).
- Presigned URLs for cloud storage services (cloud blobs go through the blob proxy instead).
- Prefilling attachment fields with typed text (Rails renders it in a font) or with file types other than PNG, JPEG and PDF.
- Stamp fields of a recipient that `POST /api/submissions` creates as `completed` answer 422.
- `/api/tools/merge` with documents that have form fields; `/api/tools/verify` with RFC 3161 timestamp signatures, signatures without RSA keys, revisions after the last signature that end with `%%EOF` (`FPDF_HasOnlyDSSChanges`), and trusted certificates other than the generated ones (custom certificates, `CERTS`, `TRUSTED_CERTS`).
- Extracting email assets from message bodies of 2 KB or more.
- Uploading Word documents (Rails converts them with the closed-source `WordCraft` gem), ZIP archives, and documents from a URL (`/templates_upload/new`, `params[:url]`) answer 422.
- The template builder itself (`/templates/:id/edit`, where uploads redirect) and MCP's `create_template`.
- Cropping photographed pages (`GET` and `POST /templates/:id/documents_crop`, `Templates::CreateDocumentCrop`): Rails finds the corners, warps, turns and dewarps with Leptonica, and resizes and decodes with libvips. Both answer 422 once the template and the document are found.
- `GET /templates/:id/documents` with dynamic documents, and `clone_and_replace` of templates with dynamic documents, answer 422.
- `/templates/:id/archived` (`TemplatesArchivedSubmissionsController`) answers 422 once the template is found and authorized. It is a variant of the template page (`TemplatesController#show`, with `templates/_title`, `templates/_submission` and the submission filters), which is not ported yet.
- A search on `/templates/archived` that finds no templates (Rails then lists the matching archived submissions), Turbo infinite scroll of the template lists, and the folder, archive, rename, move, share link and clone pages in the Hotwire Native apps answer 422.
- Versions and web clones of templates with dynamic documents answer 422.
- `GET /submissions/archived` (`SubmissionsArchivedController`) answers 422. Its list is the dashboard's submission list (`templates/_submission`, `Submissions.search`, `Submissions::Filter`), which is not ported yet (issue #16).
- The add recipients modal (`GET /templates/:id/submissions/new`) and adding recipients from it (`POST /templates/:id/submissions`, `SubmissionsController#create`) answer 422.
- `PUT /submitters/:id` with `send_sms=1` for a party with a phone answers 422: this edition has no SMS job, and Rails fails with a 500 after saving.
- The submission page, the event log, the edit recipient modal and archiving from a list in the Hotwire Native apps answer 422; so does `GET /submissions/:id` for a submission without parties.

## Layout

| Crate | Replaces |
| --- | --- |
| `server` | Controllers, routes, middleware, error pages, boot |
| `views` | ERB views (minijinja), `I18n.t`, pack tags, `svg_icon` |
| `mailer` | ActionMailer delivery and the SMTP settings interceptor |
| `db` | ActiveRecord models and queries |
| `domain` | `lib/submissions`, `lib/submitters`, `lib/templates` |
| `rails-compat` | AR encryption, `MessageVerifier`, Devise bcrypt, CSRF |
| `storage` | Active Storage |
| `jobs` | Sidekiq (Postgres-backed queue) |
| `pdf` | PDFium, HexaPDF (rendering, modification, signing, audit trail) |
| `detect` | `Templates::DetectFields`, `Templates::ImageToFields` (ONNX field detection) |
