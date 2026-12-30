#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=crates/ritsu-http/proofs/h2_refunds.rs
src=crates/ritsu-http/src/h2
tmp=$(mktemp -d .tools/h2-refunds.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/proofs" "$tmp/src/h2"
cp "$root" "$tmp/proofs/"
cp "$src"/{ledger,settlement}.rs "$tmp/src/h2/"
reject() {
    local copy=$tmp/src/h2/$1.rs
    python3 scripts/mutate.py "$src/$1.rs" "$copy" "$3" "$4"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/h2_refunds.rs" \
        --verify-only-module "$1" --verify-function "$2" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${6:-postcondition not satisfied}" "$tmp/log" ||
        ! grep -Fq "$5" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$src/$1.rs" "$copy"
    echo "Rejected $2: $4 (${6:-postcondition not satisfied}: $5)"
}
refund='ledger::shrink(server, used, queued, amount, 0);'
reject settlement refund "$refund" 'return;' 'final(amount).n == 0'
reject settlement refund "$refund" "let n = amount.n; $refund server.release(n);" \
    'n <= net(*old(self))' 'precondition not satisfied'
# Checking the old value detects excess only on the next attempt.
reject ledger add 'if total <= limit' 'if used <= limit' 'r.is_some() == (used + n <= limit)'
reject settlement grant 'Err(Full::Output) => Ok(None),' \
    'Err(Full::Output) => Ok(Some(Amount { n: 0, output: true })),' 'Full::Output) ==> r == Ok'
