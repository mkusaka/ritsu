#!/usr/bin/env bash
# Run just these production controls, or as part of sync-control.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .tools
tmp=$(mktemp -d .tools/blocking.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
cp -R crates/ritsu/{src,proofs} "$tmp/"
reject() {
    local source=$1 root=$2 module=$3 routine=$4 before=$5 after=$6 reason=$7
    python3 scripts/mutate.py "crates/ritsu/src/$source" "$tmp/src/$source" "$before" "$after"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/$root.rs" --verify-only-module "$module" \
        --verify-function "$routine" >"$tmp/log" 2>&1 || ! grep -Fq "$reason" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $routine: $before -> $after ($reason)"
    cp "crates/ritsu/src/$source" "$tmp/src/$source"
}
reject uring/recovery_steps.rs recovery_window recovery_steps disconnect \
    'abandon(entry.reply.take());' 'abandon(entry.reply.take()); batch[i] = None;' 'invariant not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps reap \
    'retire_prefix(slots, confirmed, release)' 'retire_prefix(slots, true, release)' 'postcondition not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps reap \
    'claim_batch(slots, tag, token)' 'claim_batch(slots, tag % 256, token)' 'assertion failed'
