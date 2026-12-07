#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The GPU-backed tests refuse a missing adapter unless the skip is asked for
# explicitly; this flag makes it legal and the GPU-tests step below reports the
# actual state as its own line, so a green run never hides an untested renderer.
export WALLORA_ALLOW_GPU_SKIP=1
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
if cargo test --offline --release -p wallora-render --lib --test effects -j 24 -- --nocapture >"$gpu_log" 2>&1; then
    if grep -q "GPU tests skipped (no adapter)" "$gpu_log"; then
        printf '%s\n' 'GPU-tests SKIPPED (no adapter)'
    else
        printf '%s OK\n' 'GPU-tests'
    fi
else
    printf '%s ECHEC\n' 'GPU-tests'
    cat "$gpu_log" >&2
    failed=1
fi
exit "$failed"
