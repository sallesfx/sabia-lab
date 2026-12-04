# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder
WORKDIR /build

# Cache de dependências separadamente do código-fonte
COPY Cargo.toml Cargo.lock* ./
RUN mkdir -p src migrations \
    && echo 'fn main() {}' > src/main.rs \
    && echo 'pub fn placeholder() {}' > src/lib.rs \
    && touch migrations/001_init.sql \
    && cargo build --release \
    && rm -rf src

# Compilação final da aplicação
COPY src ./src
COPY migrations ./migrations
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --system --gid 1000 sabia \
    && useradd --system --uid 1000 --gid sabia --home-dir /app --create-home sabia

WORKDIR /app

COPY --from=builder /build/target/release/sabia-lab /usr/local/bin/sabia-lab
COPY web /app/web

RUN mkdir -p /app/data /courses \
    && chown -R sabia:sabia /app

ENV SABIA_BIND_ADDR=0.0.0.0:8080 \
    COURSES_DIR=/courses \
    DATA_DIR=/app/data \
    WEB_DIR=/app/web \
    SABIA_TRANSCODE_CACHE_MB=1024 \
    SABIA_TRANSCODE_THREADS=2 \
    RUST_LOG=sabia_lab=info,tower_http=info

USER sabia

EXPOSE 8080

VOLUME ["/app/data"]

ENTRYPOINT ["/usr/local/bin/sabia-lab"]
