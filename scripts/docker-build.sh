#!/usr/bin/env bash
# Build KleanSys in a container; no Rust or WebKit headers needed on the host.
# Usage: scripts/docker-build.sh [command...]   (default: build .deb and .AppImage)
set -euo pipefail
cd "$(dirname "$0")/.."
docker build -q -t kleansys-build -f packaging/Dockerfile.build packaging >/dev/null
mkdir -p .cache/cargo .cache/home
[ $# -gt 0 ] || set -- bash -c 'npm ci && npm run tauri build'
tty=(); [ -t 0 ] && tty=(-it)
exec docker run --rm "${tty[@]}" --user "$(id -u):$(id -g)" \
  -v "$PWD:/work" -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
  kleansys-build "$@"
