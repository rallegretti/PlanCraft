# Building and publishing the PlanCraft container images

For whoever cuts PlanCraft releases. Users read [INSTALL.md](INSTALL.md).

Everything here runs on your own machine with Docker. No GitHub Actions, no cloud builds: you build, you push, GitHub only stores the images.

## What's in `docker/`

| File | Purpose |
|---|---|
| `Dockerfile` | The `server` target: plancraft-server built from this checkout, on Debian slim. |
| `Dockerfile.dockerignore` | Keeps `target/`, `.git`, `dist/` out of the build context. |
| `docker-entrypoint.sh` | Creates the first admin (`admin` / `plancraft` unless set) when the config has no users, because plancraft-server refuses to start with nobody able to sign in. Then `exec plancraft-server "$@"`. |
| `compose.yaml` | What users download and run. Pulls from ghcr.io, uses named volumes. |
| `compose.build.yaml` | Override that builds from the checkout instead, for testing. |
| `publish.sh` | Builds the image for a release, tags `vX.Y.Z` and `latest`, pushes. |
| `INSTALL.md` | User instructions. |

The image runs as uid/gid 1000.

## Test a build locally

From the repository root:

```
docker compose -f docker/compose.yaml -f docker/compose.build.yaml up -d --build
docker compose -f docker/compose.yaml logs plancraft
```

The first build takes a few minutes (Rust compile); later ones reuse the cargo cache. Connect PlanCraft to `localhost:47340`. Clean up, data included:

```
docker compose -f docker/compose.yaml down -v
```

## One-time setup for publishing

1. **Token:** GitHub > Settings > Developer settings > Personal access tokens > **Tokens (classic)** > Generate new token, with the `write:packages` scope (it adds `read:packages`). Fine-grained tokens don't cover the container registry yet.
2. **Log in** on the build machine (the token is the password):
   ```
   echo YOUR_TOKEN | docker login ghcr.io -u rallegretti --password-stdin
   ```
   Docker keeps the login; you don't repeat this per release.

## Publishing a release

After the release is tagged and checked out:

```
sh docker/publish.sh v0.11.1
```

It checks that `Cargo.toml` says the same version, builds the image, tags it `v0.11.1` and `latest`, and pushes both tags to `ghcr.io/rallegretti/plancraft-server`. `PUSH=0 sh docker/publish.sh v0.11.1` builds and tags without pushing.

**First publish only:** new packages start private, which would make every user log in to pull. On GitHub: your profile > **Packages** > `plancraft-server` > **Package settings** > **Change visibility** > Public. The `org.opencontainers.image.source` label links each package to this repository, so they show on its page.

This can become a step in `cargo xtask dist` (it already drives Docker for the Linux packages) by calling `sh docker/publish.sh` with the release version.

## Platforms

Images are built for the build machine's architecture (x86_64 on a typical PC). For arm64 too (Raspberry Pi, Apple Silicon servers), use buildx: `docker buildx build --platform linux/amd64,linux/arm64 --push ...`. The Rust build then runs under emulation and takes several times longer. Not set up in `publish.sh`.

## Rust rule

`AGENTS.md` says features are written in Rust. The container packaging (Dockerfile, shell scripts) counts as adapters. 
