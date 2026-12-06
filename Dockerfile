FROM node:24-bookworm-slim AS web
WORKDIR /source/web
COPY web/package*.json ./
RUN npm ci --ignore-scripts
COPY web/ ./
RUN npm run build

FROM rust:1.97.1-bookworm AS backend
RUN apt-get update \
    && apt-get install --no-install-recommends -y libclang-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /source
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY docs/onebot-actions.json docs/onebot-local-extensions.json ./docs/
RUN cargo build --locked --release -p tong-server -p tong-media-tool

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install --no-install-recommends -y ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /data /app/wwwroot \
    && chown 10001:65534 /data \
    && chmod 0700 /data
WORKDIR /app
COPY --from=backend /source/target/release/tong-server /app/tong-server
COPY --from=backend /source/target/release/tong-media-tool /app/tong-media-tool
COPY --from=web /source/web/dist/ /app/wwwroot/
ENV TONG_BOT_HOST=0.0.0.0 TONG_BOT_PORT=8080 TONG_BOT_DATA=/data TONG_BOT_WEB_DIR=/app/wwwroot
USER 10001:65534
EXPOSE 8080 3001 3002
ENTRYPOINT ["/app/tong-server"]
