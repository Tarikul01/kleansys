#!/usr/bin/env bash
# Build the Windows installer on Linux; no Windows or Rust needed on the host.
# Usage: scripts/windows-build.sh [command...]   (default: build the installer)
set -euo pipefail
cd "$(dirname "$0")/.."
docker build -q -t kleansys-build-windows -f packaging/Dockerfile.windows packaging >/dev/null
mkdir -p .cache/cargo .cache/home-windows
[ $# -gt 0 ] || set -- bash -c 'npm ci && npm run tauri build -- --target x86_64-pc-windows-gnu --bundles nsis'
tty=(); [ -t 0 ] && tty=(-it)
exec docker run --rm "${tty[@]}" --user "$(id -u):$(id -g)" \
  -v "$PWD:/work" -e HOME=/work/.cache/home-windows -e CARGO_HOME=/work/.cache/cargo \
  kleansys-build-windows "$@"
