# PlanCraft Server and its status page as container images.
#
# Build from the repository root (the build context is the whole checkout):
#   docker build -f docker/Dockerfile --target server -t plancraft-server .
#   docker build -f docker/Dockerfile --target status -t plancraft-status .
# or use sh docker/publish.sh, which builds both, tags them and pushes them to ghcr.io.
#
# Two targets share one Rust build:
#   server  plancraft-server only, on Debian slim. No desktop app, no graphics libraries.
#   status  the status page (docker/status), which also carries plancraft-server so account
#           changes go through PlanCraft's own `user` commands.
# Both run as uid/gid 1000, and their /plans and /config start owned by it, so Docker's named
# volumes need no setup.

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
# --background: also writes background.json (version, fingerprint) and server.log into /config
# for the status page; the server still runs in the foreground and saves every plan on stop.
CMD ["/plans", "--config", "/config", "--no-announce", "--background"]

# ---- status page ----
FROM python:3.12-slim-bookworm AS status
ARG PLANCRAFT_VERSION
LABEL org.opencontainers.image.title="PlanCraft Status" \
      org.opencontainers.image.description="HTTPS status page, accounts and file library for PlanCraft Server (port 8443)." \
      org.opencontainers.image.version="${PLANCRAFT_VERSION}" \
      org.opencontainers.image.source="https://github.com/rallegretti/PlanCraft" \
      org.opencontainers.image.licenses="CC0-1.0"
WORKDIR /app
COPY docker/status/requirements.txt .
RUN pip install --no-cache-dir -r requirements.txt
COPY --from=build /plancraft-server /usr/local/bin/plancraft-server
COPY docker/status/app.py docker/status/tls.py ./
COPY docker/status/templates templates
COPY docker/status/static static
COPY assets/logo.svg static/logo.svg
# Readable by the plancraft user whatever permissions the files had on the build machine.
RUN chmod -R a+rX /app \
 && groupadd -g 1000 plancraft \
 && useradd -u 1000 -g 1000 -M -d /app -s /usr/sbin/nologin plancraft \
 && mkdir -p /plans /config /library /certs \
 && chown plancraft:plancraft /plans /config /library /certs && chmod 700 /config /certs
USER plancraft
VOLUME ["/library", "/certs"]
EXPOSE 8443/tcp
HEALTHCHECK --interval=30s --timeout=3s CMD python -c "import ssl,urllib.request; urllib.request.urlopen('https://127.0.0.1:8443/healthz', context=ssl._create_unverified_context())" || exit 1
CMD ["python", "tls.py"]
