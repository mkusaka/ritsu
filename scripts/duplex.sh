#!/usr/bin/env bash
# Repeat the alternating TLS exchanges in parallel under CPU load, each case with
# each I/O driver for a number of seconds.
#
#     scripts/duplex.sh SECONDS
set -euo pipefail
cd "$(dirname "$0")/.."
seconds=${1:?usage: scripts/duplex.sh SECONDS}
logs=${RITSU_CI_OUT:-.tools/ci-out}/duplex
rm -rf "$logs"
mkdir -p "$logs"
uname -a
# Every rhythm of an unsplit stream with exact timing
cargo +stable test --locked -p ritsu-tls --features test-clock --test rhythm
binary=$(cargo +stable test --locked -p ritsu-tls --test duplex --no-run --message-format=json |
    jq -r 'select(.reason == "compiler-artifact" and .target.name == "duplex") | .executable')
burners=()
trap 'kill "${burners[@]}" 2>/dev/null || true' EXIT
for _ in $(seq "$(nproc)"); do
    while :; do :; done &
    burners+=("$!")
done
copies() {
    local round=0 log
    while ((SECONDS < end)); do
        round=$((round + 1))
        log=$logs/$name-$1-$round.log
        if "$binary" --exact "$case" --nocapture >"$log" 2>&1 && grep -Fq '1 passed' "$log"; then
            rm "$log"
        else
            echo "$name: copy $1 failed in round $round" | tee -a "$logs/failures"
            break
        fi
    done
    echo "$name: copy $1 finished $round rounds"
}
for case in alternating_with_an_echo_server_finishes{,_unsplit,_without_tls}; do
    for driver in reactor worker; do
        export RITSU_TEST_IO_DRIVER=$driver
        name=$case-$driver end=$((SECONDS + seconds)) pids=()
        for copy in $(seq 16); do
            copies "$copy" &
            pids+=("$!")
        done
        wait "${pids[@]}"
    done
done
if [[ -e $logs/failures ]]; then
    for log in "$logs"/*.log; do echo "== $log"; cat "$log"; done
    exit 1
fi
