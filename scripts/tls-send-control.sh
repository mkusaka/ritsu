#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/tls-send.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/stream" "$tmp/proofs"
cp crates/ritsu-tls/proofs/suspended_send.rs "$tmp/proofs/"
reject() {
    python3 scripts/mutate.py crates/ritsu-tls/src/stream/transfer_slot.rs "$tmp/src/stream/transfer_slot.rs" "$1" "$2"
    if "$verus" "$tmp/proofs/suspended_send.rs" --verify-only-module transfer_slot --verify-function advance >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'ensures match out' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $3"
}
reject $'            Poll::Pending\n' $'            *slot = Slot::Vacant; Poll::Pending\n' 'discarded suspended operation'
reject '*slot = Slot::Idle(done.io);' '*slot = Slot::Vacant;' 'lost completed writer'
reject 'Poll::Ready((done.buffer, done.result))' 'Poll::Ready((Vec::new(), done.result))' 'substituted batch'
reject 'Poll::Ready((done.buffer, done.result))' 'Poll::Ready((done.buffer, Ok(())))' 'partial failure reported complete'

# Challenge the history conclusion with the unmodified production slot.
cp crates/ritsu-tls/src/stream/transfer_slot.rs "$tmp/src/stream/"
for start in 0 'cursor(next)'; do
    python3 scripts/mutate.py crates/ritsu-tls/proofs/suspended_send.rs "$tmp/proofs/suspended_send.rs" \
        'wire(next) == wire(start) + batch(start).subrange(cursor(start),' \
        "wire(next) == wire(start) + batch(start).subrange($start,"
    if "$verus" "$tmp/proofs/suspended_send.rs" --verify-root --verify-function cancellation >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq "subrange($start," "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected resumed history starting at $start"
done
