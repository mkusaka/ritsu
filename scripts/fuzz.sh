#!/usr/bin/env bash
# Run the fuzz targets for a number of seconds each, starting from the stored
# corpus. New inputs go to fuzz/work, so the corpus stays small.
#
#     scripts/fuzz.sh SECONDS [TARGET...]
set -euo pipefail
cd "$(dirname "$0")/.."
seconds=${1:?usage: scripts/fuzz.sh SECONDS [TARGET...]}
shift
if (($# == 0)); then
    for source in fuzz/fuzz_targets/*.rs; do set -- "$@" "$(basename "$source" .rs)"; done
fi
failed=()
for target in "$@"; do
    mkdir -p "fuzz/work/$target"
    echo "Fuzzing $target for $seconds seconds"
    # A slow input or one that allocates much also fails.
    cargo +nightly fuzz run "$target" "fuzz/work/$target" "fuzz/corpus/$target" -- \
        -max_total_time="$seconds" -max_len=4096 -timeout=10 \
        -print_final_stats=1 || failed+=("$target")
done
if ((${#failed[@]})); then
    echo "Failed: ${failed[*]}. Inputs are in fuzz/artifacts." >&2
    echo 'Repeat one with: cargo +nightly fuzz run TARGET FILE' >&2
    exit 1
fi
