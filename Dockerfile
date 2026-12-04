FROM rust:1-slim-bookworm AS chef
WORKDIR /app

RUN cargo install cargo-chef --locked

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev cmake \
    && rm -rf /var/lib/apt/lists/*
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY . .
RUN cargo build --release --locked --bin hoopline

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates gosu libssl3 sqlite3 \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --create-home --uid 10001 appuser
WORKDIR /app

COPY --from=builder /app/target/release/hoopline /usr/local/bin/hoopline
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY scripts/backup-sqlite.sh /app/scripts/backup-sqlite.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh /app/scripts/backup-sqlite.sh

ENV DATABASE_URL=sqlite:///data/hoopline.db

USER root
EXPOSE 5050

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["hoopline"]
