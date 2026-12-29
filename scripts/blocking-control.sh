#!/usr/bin/env bash
# Roots for affected selection: proofs/files.rs proofs/recovery_window.rs
# proofs/pool.rs proofs/pool_places.rs
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .tools
base=$(mktemp -d .tools/blocking.XXXXXXXX)
trap 'rm -rf "$base"' EXIT
tmp=$base/ritsu
mkdir "$tmp"
cp -R crates/ritsu/{src,proofs} "$tmp/"
cp -R crates/verus-memory "$base/"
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
reject file_access.rs files file_access access \
    'Transfer::Cancelled(buffer) => (buffer, Err(interrupted()))' 'Transfer::Cancelled(buffer) => (buffer, Ok(0))' 'postcondition not satisfied'
reject file_access.rs files file_access access \
    'read(context, buffer, len)' 'read(context, buffer, 0)' 'Call to non-static function fails to satisfy `callee.requires(args)`'
reject uring/recovery_steps.rs recovery_window recovery_steps disconnect \
    'abandon(entry.reply.take());' 'abandon(entry.reply.take()); batch[i] = None;' 'invariant not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps _VERUS_VERIFIED_reap \
    'retire_prefix(slots, confirmed, release)' 'retire_prefix(slots, true, release)' 'postcondition not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps _VERUS_VERIFIED_reap \
    'claim_batch(slots, tag, token)' 'claim_batch(slots, tag % 256, token)' 'assertion failed'
reject blocking/locked.rs pool locked 'State::admit' \
    'if self.threads == 0 {' 'if false {' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::next' \
    'timeout_exit(expired, self.queue.len() == 0)' 'expired' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::returned' \
    'self.idle += 1;' 'self.idle += 0;' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::resize' \
    'self.limit = limit;' 'self.limit = 1;' 'invariant not satisfied'
reject primitives/credit_steps.rs pool_places credit_steps give \
    '*free = available;' '*free = 0;' 'postcondition not satisfied'
reject blocking/elastic_steps.rs pool_places steps offer_job \
    'queue.push_back(job);' 'queue.push_front(job);' 'postcondition not satisfied'
reject channel_steps.rs pool jobs::channel_steps consume \
    'queue.pop_front()' 'queue.pop_back()' 'postcondition not satisfied'
reject channel_steps.rs pool jobs::channel_steps seal \
    '*closed = true;' '*closed = false;' 'postcondition not satisfied'
reject ../../verus-memory/src/transitions.rs pool transitions publish \
    '*slot = Slot::Full(value);' '*slot = Slot::Closed;' 'postcondition not satisfied'
