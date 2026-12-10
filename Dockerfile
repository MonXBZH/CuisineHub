# syntax=docker/dockerfile:1
#
# Image du serveur CuisineHub, multi-architecture (linux/amd64, linux/arm64).
# Compilation croisée sur l'architecture de la machine de build (pas d'émulation QEMU, lente
# pour Rust), puis binaire copié dans une image distroless sans shell, exécutée en non-root.
#
#   Image locale : docker buildx build --load -t cuisinehub:local .
#   Les images publiées (ghcr.io/monxbzh/cuisinehub) sont construites par la CI : .github/workflows/images.yml.

ARG RUST_IMAGE=rust:1.100-slim-trixie
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot

FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.10.0 AS xx

# ---------- Écran (WebAssembly) ----------
# Le wasm ne dépend pas de l'architecture cible : construit une fois sur la machine de build.
# Outils de crates/web/Trunk.toml [tools] pris de sources vérifiées (crates.io avec --locked, apt
# Debian signé pour binaryen 120 de trixie) ; `trunk build --offline` échoue s'il lui manque quoi
# que ce soit au lieu de le télécharger.
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS web
RUN apt-get update \
    && apt-get install -y --no-install-recommends binaryen \
    && rm -rf /var/lib/apt/lists/*
ARG TRUNK_VERSION=0.22.2
ARG WASM_BINDGEN_VERSION=0.2.130
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    rustup target add wasm32-unknown-unknown \
    && cargo install --locked trunk --version "$TRUNK_VERSION" --no-default-features --features rustls \
    && cargo install --locked wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION"
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=cuisinehub-target-wasm \
    cargo fetch --locked \
    && cd crates/web \
    && trunk build --release --offline --locked \
    && ./check-dist.sh \
    && rm -f dist/.trunk-lock \
    && cp -r dist /web

# ---------- Compilation ----------
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS build
COPY --from=xx / /
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang lld \
    && rm -rf /var/lib/apt/lists/*

ARG TARGETPLATFORM
# Bibliothèque C de la plateforme cible (SQLite est compilé depuis ses sources par rusqlite).
RUN xx-apt-get update \
    && xx-apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .
# Version affichée par l'appli (git describe, fournie par la CI) ; vide = build local, l'appli dit « dev ».
ARG VERSION=
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=cuisinehub-target-${TARGETPLATFORM} \
    CUISINEHUB_VERSION="$VERSION" xx-cargo build --release --locked -p cuisinehub-server \
    && bin="target/$(xx-cargo --print-target-triple)/release/cuisinehub-server" \
    && xx-verify "$bin" \
    && cp "$bin" /cuisinehub-server

# Dossier des données, possédé par l'utilisateur non-root de l'image finale (uid 65532) :
# un volume nommé neuf en hérite au premier montage.
RUN mkdir -p /data

# ---------- Exécution ----------
FROM ${RUNTIME_IMAGE}
LABEL org.opencontainers.image.title="CuisineHub" \
      org.opencontainers.image.description="Hub de cuisine : stock, recettes, planning, courses." \
      org.opencontainers.image.source="https://github.com/MonXBZH/CuisineHub"

COPY --from=build /cuisinehub-server /app/cuisinehub-server
COPY --from=web /web /app/web
COPY --from=build --chown=65532:65532 /data /data

ENV CUISINEHUB_ADDR=0.0.0.0:8080 \
    CUISINEHUB_DB=/data/cuisinehub.db \
    RUST_LOG=info

VOLUME ["/data"]
EXPOSE 8080
USER nonroot

# Sonde intégrée au binaire : l'image n'a ni shell ni curl.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/cuisinehub-server", "healthcheck"]

ENTRYPOINT ["/app/cuisinehub-server"]
