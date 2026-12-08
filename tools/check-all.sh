#!/usr/bin/env bash
set -euo pipefail
# The repository's root, from this script's own place: `git rev-parse` cannot be
# trusted for it, since git refuses a checkout it does not own (a container running
# as another user than the one that checked out: "detected dubious ownership").
cd -- "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# The GPU-backed tests refuse a missing adapter unless the skip is asked for
# explicitly; this flag makes it legal and the GPU-tests step below reports the
# actual state as its own line, so a green run never hides an untested renderer.
export WALLORA_ALLOW_GPU_SKIP=1
# The same rule for the tests that need Wallpaper Engine's own shaders: without
# the assets they refuse to pass silently, and the GPU-tests step below reports
# the skip instead of an OK.
export WALLORA_ALLOW_ASSET_SKIP=1
log=$(mktemp)
gpu_log=$(mktemp)
trap 'rm -f -- "$log" -- "$gpu_log"' EXIT
failed=0
step() {
    local label=$1
    shift
    if "$@" >"$log" 2>&1; then
        printf '%s OK\n' "$label"
    else
        printf '%s ECHEC\n' "$label"
        cat "$log" >&2
        failed=1
    fi
}
step Build cargo build --offline --release -j 24
step Tests cargo test --offline --release --workspace -j 24
step Clippy cargo clippy --offline --release --workspace --all-targets -j 24 -- -D warnings
step Privacy tools/check-privacy.sh
step Docs tools/check-docs.sh
# The GPU-backed renderer tests: a real device runs them again on their own so
# the skip can be seen in the output instead of passing unnoticed inside Tests.
# The guarded targets are discovered from the sources — every file that calls
# the shared guard `gpu_or_skip` maps to its crate's lib tests (`src/`) or
# integration test (`tests/<name>.rs`) — so a new GPU test file is covered
# without touching this script. An empty enumeration fails the step: a
# renderer without any guarded GPU test would leave this line saying nothing.
mapfile -t gpu_targets < <(
    grep -rl --include='*.rs' 'gpu_or_skip' crates | sed -E \
        -e 's|^crates/([^/]+)/src/.*|\1 lib|' \
        -e 's|^crates/([^/]+)/tests/([^/]+)/main\.rs$|\1 \2|' \
        -e 's|^crates/([^/]+)/tests/([^/]+)\.rs$|\1 \2|' |
    sort -u
)
if [ "${#gpu_targets[@]}" -eq 0 ]; then
    printf '%s ECHEC\n' 'GPU-tests'
    echo 'No test target uses the shared GPU guard (gpu_or_skip): nothing proves the renderer.' >&2
    failed=1
else
    gpu_args=()
    previous=''
    for entry in "${gpu_targets[@]}"; do
        crate=${entry%% *}
        tgt=${entry#* }
        if [ "$crate" != "$previous" ]; then
            gpu_args+=(-p "$crate")
            previous=$crate
        fi
        if [ "$tgt" = lib ]; then gpu_args+=(--lib); else gpu_args+=(--test "$tgt"); fi
    done
    if cargo test --offline --release "${gpu_args[@]}" -j 24 -- --nocapture >"$gpu_log" 2>&1; then
        if grep -q "GPU tests skipped (no adapter)" "$gpu_log"; then
            printf '%s\n' 'GPU-tests SKIPPED (no adapter)'
        elif grep -q "Wallpaper Engine assets tests skipped (no assets)" "$gpu_log"; then
            printf '%s\n' 'GPU-tests SKIPPED (no Wallpaper Engine assets)'
        else
            printf '%s OK\n' 'GPU-tests'
        fi
    else
        printf '%s ECHEC\n' 'GPU-tests'
        cat "$gpu_log" >&2
        failed=1
    fi
fi
exit "$failed"
