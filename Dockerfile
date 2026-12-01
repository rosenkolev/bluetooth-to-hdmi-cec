# syntax=docker/dockerfile:1
# Build and run on the same Alpine release so the musl versions match.
ARG ALPINE=3.22

FROM rust:1-alpine${ALPINE} AS build
RUN apk add --no-cache musl-dev
# Empty without the build argument: the binary then reports its Cargo.toml version.
ARG APP_VERSION=""
ENV APP_VERSION=${APP_VERSION}
WORKDIR /src
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY crates crates
COPY src src
COPY web web
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
    && cp target/release/bluetooth-to-hdmi-cec /usr/local/bin/

FROM alpine:${ALPINE}
ARG APP_VERSION=dev
LABEL org.opencontainers.image.title="Bluetooth to HDMI-CEC" \
      org.opencontainers.image.description="Bluetooth <-> HDMI-CEC <-> MQTT gateway for TVs and receivers" \
      org.opencontainers.image.source="https://github.com/rosenkolev/bluetooth-to-hdmi-cec" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${APP_VERSION}"
RUN apk add --no-cache libgcc ca-certificates
COPY --from=build /usr/local/bin/bluetooth-to-hdmi-cec /usr/local/bin/bluetooth-to-hdmi-cec
ENV DATA_DIR=/data
VOLUME /data
EXPOSE 8781
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD wget -q -O /dev/null "http://127.0.0.1:${HTTP_PORT:-8781}/api/info" || exit 1
ENTRYPOINT ["/usr/local/bin/bluetooth-to-hdmi-cec"]
