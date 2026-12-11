#!/usr/bin/env bash
# Builds target/appimage/Wallora-x86_64.AppImage inside a Debian 13 container (see Containerfile).
# Needs podman and the network (the crates, V8's prebuilt library, the packaging tools).
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
image=wallora-appimage-build
podman build -t "$image" "$root/packaging/appimage"
mkdir -p "$root/target/appimage"
# The crates downloaded once are kept between builds; the container's own target folder too
# (its programs are linked against Debian's glibc, never mixed with the host's).
options=()
if [[ -n ${APPIMAGE_RUNTIME_FILE:-} ]]; then
    test -f "$APPIMAGE_RUNTIME_FILE"
    options+=(-v "$(realpath "$APPIMAGE_RUNTIME_FILE"):/runtime-x86_64:ro" -e APPIMAGE_RUNTIME_FILE=/runtime-x86_64)
fi
podman run --rm "${options[@]}" \
    -v "$root:/src:Z" \
    -v wallora-appimage-cargo:/opt/cargo/registry \
    -e CARGO_TARGET_DIR=/src/target/appimage/build \
    -w /src "$image" bash packaging/appimage/inside.sh "${JOBS:-$(( $(nproc) * 4 / 5 ))}"
ls -l "$root/target/appimage/"*.AppImage
