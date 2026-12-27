#!/usr/bin/env bash
# Run the fuzz targets for a number of seconds each, starting from the stored
# corpus. New inputs go to fuzz/work, so the corpus stays small.
# RITSU_FUZZ_JOBS targets run at the same time, one by default.
#
#     scripts/fuzz.sh SECONDS [TARGET...]
set -euo pipefail
cd "$(dirname "$0")/.."
seconds=${1:?usage: scripts/fuzz.sh SECONDS [TARGET...]}
shift
if (($# == 0)); then
    for source in fuzz/fuzz_targets/*.rs; do set -- "$@" "$(basename "$source" .rs)"; done
fi
for target in "$@"; do cargo +nightly fuzz build "$target"; done
logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
fuzz() {
    mkdir -p "fuzz/work/$1"
    # A slow input or one that allocates much also fails.
    cargo +nightly fuzz run "$1" "fuzz/work/$1" "fuzz/corpus/$1" -- \
        -max_total_time="$seconds" -max_len=4096 -timeout=10 \
        -print_final_stats=1 >"$logs/$1.log" 2>&1 && touch "$logs/$1.passed"
}
for target in "$@"; do
    while (($(jobs -rp | wc -l) >= ${RITSU_FUZZ_JOBS:-1})); do sleep 0.2; done
    echo "Fuzzing $target for $seconds seconds"
    fuzz "$target" &
done
wait
failed=()
for target in "$@"; do
    echo "== $target"
    if [[ -e $logs/$target.passed ]]; then tail -n 12 "$logs/$target.log"; else cat "$logs/$target.log"; failed+=("$target"); fi
done
if ((${#failed[@]})); then
    echo "Failed: ${failed[*]}. Inputs are in fuzz/artifacts." >&2
    echo 'Repeat one with: cargo +nightly fuzz run TARGET FILE' >&2
    exit 1
fi
