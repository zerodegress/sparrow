# syntax=docker/dockerfile:1
# Targets:
#   minimal  - static musl sparrow binary on distroless/static (nonroot)
#   full     - (M3) minimal + bun for OpenCode npm plugins

ARG RUST_VERSION=1.101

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
RUN for c in protocol core wiring plugin-runtime server; do mkdir -p crates/$c/src && echo "" > crates/$c/src/lib.rs; done \
 && mkdir -p crates/cli/src && echo "fn main(){}" > crates/cli/src/main.rs \
 && cargo build --release -p sparrow-cli --locked \
 && rm -rf crates/*/src
COPY crates crates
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
