#!/usr/bin/env bash
# Package the release binaries built against the Debian 13 baseline (see ../appimage).
# Use the installed runtime directly. No compiler, SDK download or host installation.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
bin=${1:-"$root/target/appimage/build/release"}
out=${2:-"$root/target/flatpak"}
mkdir -p "$out"
work=$(mktemp -d "$out/build.XXXXXXXX")
work=$(realpath "$work")
manifest="$work/io.github.wallora.Wallora.json"
cp "$root/packaging/flatpak/io.github.wallora.Wallora.json" "$manifest"
id=$(jq -er '."app-id"' "$manifest")
runtime=$(jq -er .runtime "$manifest")
version=$(jq -er '."runtime-version"' "$manifest")
stage="$work/stage"
for program in wallora-app wallora-engine wallora-inspect; do
    install -Dm755 "$bin/$program" "$stage/bin/$program"
done
install -Dm755 "$root/packaging/wallora" "$stage/bin/wallora"
for program in wallora-view wallora-wayland wallora-play wallora-report wallora-snapshot; do
    ln -s wallora-engine "$stage/bin/$program"
done
install -Dm644 "$root/data/$id.desktop" "$stage/share/applications/$id.desktop"
install -Dm644 "$root/data/$id.metainfo.xml" "$stage/share/metainfo/$id.metainfo.xml"
cp -r "$root/data/icons" "$stage/share/"
# Run the manifest's simple copy step with flatpak itself, also on machines without flatpak-builder.
app="$work/app"
flatpak build-init "$app" "$id" "$runtime" "$runtime" "$version"
flatpak build --runtime --bind-mount="/run/build/wallora=$stage" --build-dir=/run/build/wallora \
    "$app" sh -ec "$(jq -er '.modules[0]."build-commands" | join("\n")' "$manifest")"
for program in wallora-app wallora-engine wallora-inspect; do
    flatpak build --runtime "$app" ldd "/app/bin/$program" > "$work/$program.ldd" 2>&1
    if grep 'not found' "$work/$program.ldd"; then exit 1; fi
done
mapfile -t args < <(jq -r '."finish-args"[]' "$manifest")
flatpak build-finish --command="$(jq -er .command "$manifest")" "${args[@]}" "$app"
flatpak build-export "$work/repo" "$app"
flatpak build-bundle "$work/repo" "$work/$id.flatpak" "$id"
mv "$work/$id.flatpak" "$out/$id.flatpak"
printf 'Local bundle %s/%s.flatpak\n' "$out" "$id"
