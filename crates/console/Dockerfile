FROM rust:1.100.1-bookworm AS build
WORKDIR /src
RUN rustup target add wasm32-unknown-unknown
COPY . .
RUN cargo install --locked wasm-bindgen-cli --version 0.2.130 && ./scripts/build-console-web.sh

FROM nginxinc/nginx-unprivileged:1.28-alpine
ENV GUYU_UPSTREAM=guyu:5266
ENV NGINX_ENVSUBST_FILTER=^GUYU_UPSTREAM$
COPY crates/console/web/default.conf.template /etc/nginx/templates/default.conf.template
COPY --from=build /src/dist/console/ /usr/share/nginx/html/
EXPOSE 8080
