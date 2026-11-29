#!/usr/bin/env bash
# Build a Linux AppImage for TagRex in a Podman container.
# Usage: bash build-appimage.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMAGE="tagrex-appimage-builder:latest"

echo "==> Building the container image"
podman build -f "${REPO_ROOT}/Dockerfile.appimage" -t "${IMAGE}" "${REPO_ROOT}"

echo "==> Bundling the AppImage"
podman run --rm \
  --device /dev/fuse \
  --security-opt label=disable \
  -v "${REPO_ROOT}:/src:Z" \
  -w /src \
  "${IMAGE}" \
  bash -lc '
    set -euo pipefail
    rustc --version
    cargo tauri --version
    cargo tauri build --bundles appimage --config app/tauri.conf.json
  '

echo "==> Artifacts"
find "${REPO_ROOT}/target/release/bundle/appimage" -maxdepth 1 \
  -type f -name '*.AppImage' -printf '%p %s bytes\n'
