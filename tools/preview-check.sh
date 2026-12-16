#!/usr/bin/env bash
# preview-check.sh [--assets DIR] [--no-render] WALLPAPER_DIR... > out.tsv
#
# For each wallpaper: draws it offscreen (wallora-snapshot, t = 1 s), then compares its preview
# with the pictures of its package and with the drawing (crates/wallora-render/examples/
# previewcheck.rs). Separates « the package holds something else than its preview » from « the
# engine draws it wrong ». One TSV line per wallpaper:
#   id, type, textures, closest texture, texture score, render score, verdict
# verdict: render-matches | render-differs (look at it) | package-differs | flat-preview | no-preview
# (a video's drawing is compared with its own frame at 1 s, not with its preview)
# Uses the GPU offscreen only: no window, nothing on the desktop.
set -euo pipefail
cd -- "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
assets=() render=1 dirs=()
while [ $# -gt 0 ]; do
    case $1 in
        --assets) assets=(--assets "${2:?}"); shift 2 ;;
        --no-render) render=0; shift ;;
        -h|--help) sed -n 2,10p "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) dirs+=("$1"); shift ;;
    esac
done
[ ${#dirs[@]} -gt 0 ] || { echo "usage: tools/preview-check.sh [--assets DIR] [--no-render] WALLPAPER_DIR..." >&2; exit 2; }
target=${CARGO_TARGET_DIR:-target}
cargo build --offline --release -q -j 24 --example previewcheck -p wallora-render >&2
[ $render = 0 ] || cargo build --offline --release -q -j 24 --bin wallora-snapshot -p wallora-report >&2
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
printf 'id\ttype\ttextures\tclosest_texture\ttexture_score\trender_score\tverdict\n'
for dir in "${dirs[@]}"; do
    args=()
    if [ $render = 1 ] && timeout 120 "$target/release/wallora-snapshot" "$dir" "$work/render.png" "${assets[@]}" --time 1 --width 960 >/dev/null 2>&1; then
        args=(--render "$work/render.png")
    fi
    "$target/release/examples/previewcheck" "$dir" --time 1 "${args[@]}" || printf '%s\t?\t0\t-\t-\t-\terror\n' "$(basename "$dir")"
    rm -f -- "$work/render.png"
done
