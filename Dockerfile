# syntax=docker/dockerfile:1
# Multi-arch (linux/amd64, linux/arm64):
#   docker buildx build --platform linux/amd64,linux/arm64 -t IMAGE .

FROM rust:1.100-trixie AS builder
WORKDIR /src
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY database ./database
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --bin gateway \
    && install -D target/release/gateway /out/gateway

FROM debian:trixie-slim
# curl is used only by the container HEALTHCHECK (liveness on the management port).
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin gateway
COPY --from=builder /out/gateway /usr/local/bin/gateway
USER 10001:10001
# Containers must listen on all interfaces; publish ports on 127.0.0.1 only (see deploy/docker-compose.yml).
ENV BIND_HOST=0.0.0.0 \
    SUBSCRIPTION_PORT=3020 \
    MANAGEMENT_PORT=3021
EXPOSE 3020 3021
HEALTHCHECK --interval=15s --timeout=3s --start-period=20s --retries=3 \
    CMD ["curl", "-fsS", "-o", "/dev/null", "http://127.0.0.1:3021/healthz"]
ENTRYPOINT ["gateway"]
