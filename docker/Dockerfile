# PlanCraft Server as a container image.
#
# Build from the repository root (the build context is the whole checkout):
#   docker build -f docker/Dockerfile --target server -t plancraft-server .
#
# The server target is plancraft-server only, on Debian slim. No desktop app, no graphics
# libraries. It runs as uid/gid 1000, and its /plans and /config start owned by it, so Docker's
# named volumes need no setup.

ARG PLANCRAFT_VERSION=dev

# ---- build plancraft-server from this checkout ----
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
# rust-toolchain.toml asks for the "stable" channel; use the stable compiler already in this
# image instead of downloading another (this only touches the build container's copy).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    rm -f rust-toolchain.toml \
 && cargo build --release --locked -p plancraft-server \
 && strip target/release/plancraft-server \
 && cp target/release/plancraft-server /plancraft-server

# ---- server ----
FROM debian:bookworm-slim AS server
ARG PLANCRAFT_VERSION
ENV PLANCRAFT_IMAGE_VERSION="${PLANCRAFT_VERSION}"
LABEL org.opencontainers.image.title="PlanCraft Server" \
      org.opencontainers.image.description="Shares a folder of PlanCraft plans for live co-editing (port 47340)." \
      org.opencontainers.image.version="${PLANCRAFT_VERSION}" \
      org.opencontainers.image.source="https://github.com/rallegretti/PlanCraft" \
      org.opencontainers.image.licenses="CC0-1.0"
RUN groupadd -g 1000 plancraft \
 && useradd -u 1000 -g 1000 -M -d /config -s /usr/sbin/nologin plancraft \
 && mkdir -p /plans /config && chown plancraft:plancraft /plans /config && chmod 700 /config
COPY --from=build /plancraft-server /usr/local/bin/plancraft-server
COPY --chmod=755 docker/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
USER plancraft
VOLUME ["/plans", "/config"]
EXPOSE 47340/tcp
ENTRYPOINT ["docker-entrypoint.sh"]
# --no-announce: mDNS doesn't cross Docker's default network, so people type the address.
# --background: also writes background.json (version, fingerprint) and server.log into /config.
CMD ["/plans", "--config", "/config", "--no-announce", "--background"]
