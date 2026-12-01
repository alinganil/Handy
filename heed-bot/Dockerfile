# heed-bot-server: Heed's meeting bot as a service.
#
#   docker build -t heed-bot .
#   docker run --env-file .env -p 8056:8056 -v heed-bot-data:/data --shm-size 1g heed-bot

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY tests ./tests
RUN cargo build --release --locked --features server --bin heed-bot-server

FROM debian:bookworm-slim
# Chromium drives the calls; the fonts render names and chat in any script.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        chromium \
        ca-certificates \
        curl \
        fonts-liberation \
        fonts-noto-core \
        fonts-noto-cjk \
        fonts-noto-color-emoji \
        tini \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --create-home --uid 10001 heed \
    && mkdir -p /data \
    && chown heed:heed /data
COPY --from=build /src/target/release/heed-bot-server /usr/local/bin/heed-bot-server

USER heed
# Chromium's sandbox needs user namespaces most container runtimes don't
# give, so it runs without; the container is the boundary (see README.md).
ENV HEED_BOT_BIND=0.0.0.0:8056 \
    HEED_BOT_DATA=/data \
    HEED_BOT_BROWSER=/usr/bin/chromium \
    HEED_BOT_NO_SANDBOX=1 \
    KEEP_AUDIO=false \
    RUST_LOG=info
VOLUME ["/data"]
EXPOSE 8056
HEALTHCHECK --interval=30s --timeout=5s CMD curl -fsS http://127.0.0.1:8056/health || exit 1
# tini reaps Chromium's child processes and forwards SIGTERM, so a stop
# lets every bot leave its call and finish its transcript.
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["heed-bot-server"]
