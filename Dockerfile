FROM rust:1.100.1-bookworm AS build
WORKDIR /src
RUN rustup target add wasm32-unknown-unknown \
    && cargo install --locked --version 1.264.0 wasm-tools
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY extensions/ extensions/
COPY scripts/build-extensions.sh scripts/
COPY wit/ wit/
RUN cargo build --locked --release -p guyu --bin guyu \
    && cp Cargo.lock /tmp/guyu.Cargo.lock \
    && bash scripts/build-extensions.sh \
    && cmp Cargo.lock /tmp/guyu.Cargo.lock

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 /var/lib/guyu \
        /var/lib/guyu/extensions /var/lib/guyu/media /var/lib/guyu/staging /var/lib/guyu/state
COPY --from=build /src/target/release/guyu /usr/local/bin/guyu
# An empty Docker volume inherits these components and their ownership on first use.
COPY --from=build --chown=10001:10001 /src/dist/extensions/ /var/lib/guyu/extensions/
ENV GUYU_LISTEN_ADDR=0.0.0.0:5266 \
    EXTENSIONS_DIR=/var/lib/guyu/extensions \
    MEDIA_ROOT=/var/lib/guyu/media \
    STAGING_DIR=/var/lib/guyu/staging \
    STATE_DIR=/var/lib/guyu/state
WORKDIR /var/lib/guyu
VOLUME ["/var/lib/guyu"]
USER 10001:10001
EXPOSE 5266
ENTRYPOINT ["/usr/local/bin/guyu"]
