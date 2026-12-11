#!/usr/bin/env bash
# Runs in the container (see build.sh): builds the programs and packs them.
set -euo pipefail
jobs=$1
cargo build --locked --release --workspace -j "$jobs"
bin=$CARGO_TARGET_DIR/release
out=/src/target/appimage
appdir=$(mktemp -d)
id=io.github.wallora.Wallora
install -Dm755 packaging/wallora "$appdir/usr/bin/wallora"
# The five programs that draw wallpapers are one, wallora-engine (each embedded V8: five copies
# made the AppImage 310 MB unpacked); links of their names run it as each (see crates/wallora-engine).
programs=()
for program in wallora-app wallora-engine wallora-inspect; do
    programs+=(--executable "$bin/$program")
done
install -Dm644 "data/$id.metainfo.xml" "$appdir/usr/share/metainfo/$id.metainfo.xml"
DEPLOY_GTK_VERSION=4 linuxdeploy-x86_64.AppImage --appdir "$appdir" "${programs[@]}" --plugin gtk \
    --desktop-file "data/$id.desktop" --icon-file "data/icons/hicolor/256x256/apps/$id.png"
# The GTK plugin forces GDK_BACKEND=x11 (an old GTK 3 workaround): Wallora's GTK 4 runs natively
# on Wayland, as installed builds do.
sed -i '/GDK_BACKEND=x11/d' "$appdir/apprun-hooks/linuxdeploy-plugin-gtk.sh"
for program in wallora-view wallora-wayland wallora-play wallora-report wallora-snapshot; do
    ln -s wallora-engine "$appdir/usr/bin/$program"
done
# wallora-steam goes in as it is, after linuxdeploy: Valve's libsteam_api.so must not be packed
# (its licence allows it only to Steam partners); the app finds it in the user's folder.
install -m755 "$bin/wallora-steam" "$appdir/usr/bin/wallora-steam"
find "$appdir" -name 'libsteam_api.so*' -delete
chmod -R a+rX "$appdir"
# A local runtime makes repacking possible offline. Keep the last good build on failure.
options=()
if [[ -n ${APPIMAGE_RUNTIME_FILE:-} ]]; then
    options+=(--runtime-file "$APPIMAGE_RUNTIME_FILE")
fi
packed=$(mktemp -d "$out/.pack.XXXXXXXX")
ARCH=x86_64 appimagetool-x86_64.AppImage "${options[@]}" "$appdir" "$packed/Wallora-x86_64.AppImage"
mv "$packed/Wallora-x86_64.AppImage" "$out/Wallora-x86_64.AppImage"
rmdir "$packed"
