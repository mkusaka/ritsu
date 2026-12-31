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
    # 2 GiB for one allocation is the default of libFuzzer.
    local limit memory=2048
    case $1 in
        hpack|qpack|http_server|tls_accept) limit=65536 ;;
        # The HTTP/2 and HTTP/3 targets cap input at 4096 bytes.
        h2_connection|h2_driver|h2_frame|h3_frame|h3_request) limit=4096 ;;
        http_client) limit=16384 memory=16 ;;
        http_request|http_response|http_body|http_reference|http_upload|ws_handshake) limit=16384 ;;
        compat_budget|http_url|tls_stream|ws_frames|ws_encode|ws_opened|ws_session) limit=4096 ;;
        *) echo "Missing input limit for $1" >&2; return 1 ;;
    esac
    mkdir -p "fuzz/work/$1"
    # A slow input or one that allocates much also fails.
    cargo +nightly fuzz run "$1" "fuzz/work/$1" "fuzz/corpus/$1" -- \
        -max_total_time="$seconds" -max_len="$limit" -timeout=10 -malloc_limit_mb="$memory" \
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
