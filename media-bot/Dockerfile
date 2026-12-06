FROM rust:1.97-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release

FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /state /home/node/.quarkclouddrive \
    && chown -R node:node /state /home/node/.quarkclouddrive
COPY --from=build /build/target/release/media-bot /usr/local/bin/media-bot
USER node
WORKDIR /state
ENTRYPOINT ["/usr/local/bin/media-bot"]
