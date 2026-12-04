#!/bin/sh
# Builds both PlanCraft container images on this machine and pushes them to ghcr.io.
#
#   sh docker/publish.sh v0.11.1          build, tag VERSION and latest, push
#   PUSH=0 sh docker/publish.sh v0.11.1   build and tag only (to test locally)
#
# Needs `docker login ghcr.io` once (see docker/BUILDING.md). Local only: no CI involved.
set -eu

VERSION="${1:?usage: sh docker/publish.sh vX.Y.Z}"
REGISTRY="${PLANCRAFT_REGISTRY:-ghcr.io/rallegretti}"
PUSH="${PUSH:-1}"

cd "$(dirname "$0")/.."

crate_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ "v$crate_version" != "$VERSION" ]; then
  echo "Cargo.toml says $crate_version, not ${VERSION#v}: check out the release first." >&2
  exit 1
fi
if [ -n "$(git status --porcelain --untracked-files=no 2>/dev/null)" ]; then
  echo "Warning: uncommitted changes; the images will include them." >&2
fi

for target in server status; do
  image="$REGISTRY/plancraft-$target"
  echo "== Building $image:$VERSION"
  docker build -f docker/Dockerfile --target "$target" \
    --build-arg PLANCRAFT_VERSION="$VERSION" \
    -t "$image:$VERSION" -t "$image:latest" .
done

if [ "$PUSH" = "1" ]; then
  for target in server status; do
    image="$REGISTRY/plancraft-$target"
    docker push "$image:$VERSION"
    docker push "$image:latest"
  done
  echo "Pushed $VERSION and latest. First publish only: make both packages public on GitHub."
else
  echo "Built and tagged $VERSION and latest (not pushed)."
fi
