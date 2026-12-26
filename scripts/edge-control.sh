#!/usr/bin/env bash
# Reject a lost direct observer and a stale cancellation that removes its successor.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
model=crates/ritsu/proofs/edge.rs
mkdir -p .tools
log=$(mktemp .tools/edge.XXXXXXXX)
trap 'rm -f "$log"' EXIT
"$verus" "$model"
for mutation in lose_edge_capture cancel_edge_successor; do
    case $mutation in
        lose_edge_capture) expected='invariant not satisfied' ;;
        cancel_edge_successor) expected='assertion failed' ;;
    esac
    if "$verus" "$model" --cfg "$mutation" --verify-root --verify-function settle >"$log" 2>&1 ||
       ! grep -Fq "$expected" "$log" ||
       ! grep -Fq 'verification results::' "$log"; then
        cat "$log" >&2
        exit 1
    fi
    echo "Rejected direct listener mutation $mutation"
done
