# Image of the Rust server. Build from the repository root:
#
#   docker build -f rust/Dockerfile -t loco-lokal-contracts:rust .
#
# The server reads the icons and error pages in `app/views`, the locales, `public/` and
# `rust/templates` from APP_ROOT (/app), so those are copied as they are.

ARG RUST_VERSION=1.99.1
ARG NODE_VERSION=20.19.0

# The Shakapacker bundles in public/packs (`rust/scripts/build-assets.sh`), without Ruby.
# The output does not depend on the platform, so this stage runs on the build machine's.
FROM --platform=$BUILDPLATFORM node:${NODE_VERSION}-bookworm AS assets

WORKDIR /app

COPY package.json yarn.lock ./
RUN yarn install --frozen-lockfile --network-timeout 1000000

COPY config/webpack ./config/webpack
COPY config/shakapacker.yml ./config/shakapacker.yml
COPY postcss.config.js tailwind.config.js tailwind.form.config.js tailwind.dynamic.config.js tailwind.application.config.js ./
COPY app/javascript ./app/javascript
# Tailwind keeps the classes it finds in these (the `content` of tailwind.*.config.js).
COPY app/views/icons ./app/views/icons
COPY rust/templates ./rust/templates
COPY rust/crates/server/src ./rust/crates/server/src
COPY rust/scripts/build-assets.sh ./rust/scripts/build-assets.sh

RUN rust/scripts/build-assets.sh production

# Pinned, checksum-verified libpdfium, ONNX Runtime with the field detection model, and the
# fonts: the same scripts as for development, into /src/rust/vendor.
FROM rust:${RUST_VERSION}-trixie AS native

RUN apt-get update && apt-get install -y --no-install-recommends unzip && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY rust/scripts/fetch-pdfium.sh rust/scripts/fetch-onnx.sh rust/scripts/fetch-fonts.sh ./rust/scripts/
RUN rust/scripts/fetch-pdfium.sh && rust/scripts/fetch-onnx.sh && rust/scripts/fetch-fonts.sh && \
    wget -q -O /src/DancingScript-Regular.otf https://github.com/impallari/DancingScript/raw/master/fonts/DancingScript-Regular.otf && \
    wget -q -O /src/OFL.txt https://raw.githubusercontent.com/impallari/DancingScript/master/OFL.txt && \
    wget -q -O /src/LICENSE https://raw.githubusercontent.com/notofonts/noto-fonts/refs/heads/main/LICENSE

FROM rust:${RUST_VERSION}-trixie AS build

RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*

WORKDIR /src/rust
COPY rust/rust-toolchain.toml ./
RUN rustup show active-toolchain || rustup toolchain install

COPY rust ./
# Queries are checked against rust/.sqlx; no database is needed to build.
ENV SQLX_OFFLINE=true
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/rust/target,sharing=locked \
    cargo build --release --locked -p loco-server && \
    cp target/release/loco-server /usr/local/bin/loco-server

FROM debian:trixie-slim AS app

RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates libstdc++6 curl && \
    rm -rf /var/lib/apt/lists/*

# The Rails image's user, so the files on an existing volume stay readable.
RUN groupadd -g 2000 docuseal && useradd -u 2000 -g docuseal -s /bin/sh -m -d /home/docuseal docuseal

WORKDIR /app

COPY --from=build /usr/local/bin/loco-server /usr/local/bin/loco-server
COPY --from=native /src/rust/vendor/pdfium/lib/ /usr/lib/pdfium/
COPY --from=native /src/rust/vendor/pdfium/LICENSE /usr/lib/pdfium/licenses/
COPY --from=native /src/rust/vendor/onnx/lib/ /usr/lib/onnxruntime/
COPY --chown=docuseal:docuseal --from=native /src/rust/vendor/onnx/model.onnx /app/tmp/model.onnx
COPY --chown=docuseal:docuseal --from=native /src/rust/vendor/fonts/GoNotoKurrent-Regular.ttf /src/rust/vendor/fonts/GoNotoKurrent-Bold.ttf /src/DancingScript-Regular.otf /src/OFL.txt /src/LICENSE /fonts/

COPY --chown=docuseal:docuseal app/views/icons ./app/views/icons
COPY --chown=docuseal:docuseal app/views/errors ./app/views/errors
COPY --chown=docuseal:docuseal config/locales ./config/locales
COPY --chown=docuseal:docuseal public ./public
COPY --chown=docuseal:docuseal rust/templates ./rust/templates
COPY --chown=docuseal:docuseal rust/data/locales ./rust/data/locales
COPY --chown=docuseal:docuseal --from=assets /app/public/packs ./public/packs
COPY --chown=docuseal:docuseal LICENSE LICENSE_ADDITIONAL_TERMS README.md .version ./
COPY --chown=docuseal:docuseal .version ./public/version

RUN mkdir -p /app/public/fonts && ln -s /fonts/DancingScript-Regular.otf /app/public/fonts/

USER docuseal

WORKDIR /data/docuseal
ENV HOME=/home/docuseal \
    WORKDIR=/data/docuseal \
    APP_ROOT=/app \
    RAILS_ENV=production \
    BIND_HOST=0.0.0.0 \
    PORT=3000 \
    FONTS_DIR=/fonts \
    PDFIUM_LIB_DIR=/usr/lib/pdfium \
    ORT_DYLIB_PATH=/usr/lib/onnxruntime/libonnxruntime.so \
    ONNX_MODEL_PATH=/app/tmp/model.onnx

EXPOSE 3000
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s \
    CMD curl -fsS -H 'X-Forwarded-Proto: https' "http://127.0.0.1:${PORT}/up" >/dev/null || exit 1
CMD ["/usr/local/bin/loco-server"]
