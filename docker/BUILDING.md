# Building the PlanCraft container image

For whoever works on the image. Users read [INSTALL.md](INSTALL.md).

Everything here runs on your own machine with Docker. No GitHub Actions, no cloud builds. Releases go through `cargo xtask dist`.

## What's in `docker/`

| File | Purpose |
|---|---|
| `Dockerfile` | The `server` target: plancraft-server built from this checkout, on Debian slim. |
| `Dockerfile.dockerignore` | Keeps `target/`, `.git`, `dist/` out of the build context. |
| `docker-entrypoint.sh` | Creates the first admin when the config has no users, from `PLANCRAFT_ADMIN_PASSWORD_FILE` or `PLANCRAFT_ADMIN_PASSWORD` (no default password; without one it prints how to add an admin and exits), because plancraft-server refuses to start with nobody able to sign in. Then `exec plancraft-server "$@"`. |
| `compose.yaml` | What users download and run. Pulls from ghcr.io, uses named volumes. |
| `compose.host.yaml` | Standalone alternative to `compose.yaml` for Linux: host networking, and the server announces itself on the network. |
| `compose.build.yaml` | Override that builds from the checkout and runs it as a separate test install (own project name, port and volumes). |
| `INSTALL.md` | User instructions. |

The image runs as uid/gid 1000.

## Test a build locally

`compose.build.yaml` makes a separate test install: project `plancraft-test`, container `plancraft-test`, port 47341 and volumes `plancraft-test-plans` and `plancraft-test-config`. None of those is used by a real install (`compose.yaml` uses project `plancraft`, container `plancraft` and volumes `plancraft-plans` and `plancraft-config`), so `down -v` here can never remove real data. Always give both files; `compose.yaml` alone is the real install.

From the repository root:

```
export PLANCRAFT_VERSION=test ADMIN_PASSWORD=choose-one-here
docker compose -f docker/compose.yaml -f docker/compose.build.yaml up -d --build
docker logs plancraft-test
```

The first build takes a few minutes (Rust compile); later ones reuse the cargo cache. Connect PlanCraft to `localhost:47341`. Clean up, test data included:

```
docker compose -f docker/compose.yaml -f docker/compose.build.yaml down -v
```

Before `down -v` on any other project, check what it will remove with `docker compose ... config | grep name:`.

## Platforms

The image is built for the build machine's architecture (x86_64 on a typical PC). For arm64 too (Raspberry Pi, Apple Silicon servers), use buildx: `docker buildx build --platform linux/amd64,linux/arm64 ...`. The Rust build then runs under emulation and takes several times longer.

## Rust rule

`AGENTS.md` says features are written in Rust. The container packaging (Dockerfile, shell scripts) counts as adapters. 
