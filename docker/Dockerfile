# syntax=docker/dockerfile:1
# Targets:
#   minimal  - static musl sparrow binary (with embedded Web UI & rquickjs) on distroless/static (nonroot)
#   full     - minimal + bun runtime & sidecar/bun-host for OpenCode npm plugins

ARG RUST_VERSION=1.101

FROM docker.io/oven/bun:1-alpine AS web-builder
WORKDIR /web
COPY web/package.json web/bun.lock ./
RUN bun install --frozen-lockfile
COPY web ./
RUN bun run build

FROM docker.io/library/rust:${RUST_VERSION}-alpine AS builder
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
# Cache dependencies: build with manifests only first.
COPY Cargo.toml Cargo.lock ./
COPY crates/protocol/Cargo.toml crates/protocol/Cargo.toml
COPY crates/core/Cargo.toml crates/core/Cargo.toml
COPY crates/wiring/Cargo.toml crates/wiring/Cargo.toml
COPY crates/plugin-runtime/Cargo.toml crates/plugin-runtime/Cargo.toml
COPY crates/server/Cargo.toml crates/server/Cargo.toml
COPY crates/cli/Cargo.toml crates/cli/Cargo.toml
COPY crates/gui/Cargo.toml crates/gui/Cargo.toml
RUN for c in protocol core wiring plugin-runtime server; do mkdir -p crates/$c/src && echo "" > crates/$c/src/lib.rs; done \
 && mkdir -p crates/cli/src crates/gui/src web/dist && echo "fn main(){}" > crates/cli/src/main.rs && echo "fn main(){}" > crates/gui/src/main.rs \
 && cargo build --release -p sparrow-cli --locked \
 && rm -rf crates/*/src
COPY crates crates
COPY --from=web-builder /web/dist /src/web/dist
RUN touch crates/*/src/*.rs && cargo build --release -p sparrow-cli --locked \
 && mkdir -p /out/data && cp target/release/sparrow /out/sparrow

FROM gcr.io/distroless/static-debian12:nonroot AS minimal
COPY --from=builder /out/sparrow /usr/local/bin/sparrow
COPY --from=builder --chown=65532:65532 /out/data /data
ENV SPARROW_CONFIG=/data/config.toml \
    SPARROW_LISTEN=0.0.0.0:8787 \
    RUST_LOG=sparrow=info,sparrow_server=info
VOLUME ["/data"]
EXPOSE 8787
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/sparrow"]
CMD ["serve"]

FROM docker.io/oven/bun:1-alpine AS full
COPY --from=builder /out/sparrow /usr/local/bin/sparrow
COPY sidecar/bun-host /usr/local/share/sparrow/bun-host
COPY --from=builder --chown=1000:1000 /out/data /data
ENV SPARROW_CONFIG=/data/config.toml \
    SPARROW_LISTEN=0.0.0.0:8787 \
    SPARROW_BUN_HOST=/usr/local/share/sparrow/bun-host/host.js \
    RUST_LOG=sparrow=info,sparrow_server=info
VOLUME ["/data"]
EXPOSE 8787
USER 1000:1000
ENTRYPOINT ["/usr/local/bin/sparrow"]
CMD ["serve"]
