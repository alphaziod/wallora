#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
out=$(realpath -m -- "${1:-$root/target/appimage}")
for tool in linuxdeploy appimagetool glib-compile-schemas; do
    command -v "$tool" >/dev/null || { printf 'Required tool missing: %s\n' "$tool" >&2; exit 1; }
done
mkdir -p -- "$out"
appdir=$(mktemp -d "$out/AppDir.XXXXXXXX")
cd "$root"
build_dir=$(realpath -m -- "${CARGO_TARGET_DIR:-target}")
# The build below runs offline, so the crates have to be in the local cache first, as the
# PKGBUILD and the CI do: without it a fresh clone fails on the very first dependency. A
# machine without network still builds from an already populated cache, so a failed fetch is
# reported and the build goes on.
if ! cargo fetch --locked; then
    printf 'cargo fetch failed: building from the crates already in the local cache\n' >&2
fi
cargo build --offline --locked --release --workspace --exclude wallora-steam -j 24
id=io.github.wallora.Wallora
install -Dm755 packaging/wallora "$appdir/usr/bin/wallora"
programs=()
for program in wallora-app wallora-view wallora-wayland wallora-inspect wallora-snapshot wallora-play wallora-report; do
    programs+=(--executable "$build_dir/release/$program")
done
install -Dm644 "data/$id.metainfo.xml" "$appdir/usr/share/metainfo/$id.metainfo.xml"
if [ -d /usr/share/glib-2.0/schemas ]; then
    mkdir -p "$appdir/usr/share/glib-2.0/schemas"
    for schema in /usr/share/glib-2.0/schemas/org.gtk.*.gschema.xml; do
        if [ -f "$schema" ]; then install -m644 -- "$schema" "$appdir/usr/share/glib-2.0/schemas/"; fi
    done
    glib-compile-schemas "$appdir/usr/share/glib-2.0/schemas"
fi
linuxdeploy --appdir "$appdir" "${programs[@]}" \
    --desktop-file "data/$id.desktop" --icon-file "data/icons/hicolor/256x256/apps/$id.png"
cat > "$appdir/AppRun.new" <<'EOF'
#!/usr/bin/env sh
set -eu
appdir=$(cd -- "$(dirname -- "$0")" && pwd)
export LD_LIBRARY_PATH="$appdir/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export XDG_DATA_DIRS="$appdir/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$appdir/usr/bin/wallora" "$@"
EOF
chmod +x "$appdir/AppRun.new"
mv -Tf -- "$appdir/AppRun.new" "$appdir/AppRun"
appimagetool "$appdir" "$out/Wallora-$(uname -m).AppImage"
