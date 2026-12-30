#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=crates/ritsu-http/proofs/h2_refunds.rs
src=crates/ritsu-http/src/h2
tmp=$(mktemp -d .tools/h2-refunds.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/proofs/support" "$tmp/src/h2"
owners=crates/ritsu-http/proofs/support/budget_owners.rs
cp "$owners" "$tmp/proofs/support/"
cp "$root" "$tmp/proofs/"
cp "$src"/{ledger,settlement}.rs "$tmp/src/h2/"
reject() {
    local source=$src/$1.rs
    if [[ $1 == owners ]]; then source=$owners; fi
    local copy=$tmp/${source#crates/ritsu-http/}
    python3 scripts/mutate.py "$source" "$copy" "$3" "$4"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/h2_refunds.rs" \
        --verify-only-module "$1" --verify-function "$2" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${6:-postcondition not satisfied}" "$tmp/log" ||
        ! grep -Fq "$5" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$copy"
    echo "Rejected $2: $4 (${6:-postcondition not satisfied}: $5)"
}
reject settlement release_base 'server.release(bytes);' 'return;' 'net(*final(server)) == 0'
reject settlement release_page '(page, start)' '(page, 0)' 'r == (taken.0, taken.2)'
reject owners '*claim' 'let ghost i = self.next@;' 'let ghost i = 0nat;' \
    'insert(i,amount)' 'precondition not satisfied'
reject owners '*settle' 'renewed = self.live.borrow_mut().insert(i,amount);' \
    'renewed = self.live.borrow_mut().insert(i,h.amount);' 'self.live@@ =~=' 'assertion failed'
reject owners '*page' 'self.settle(owner,None);' 'self.settle(owner,None); self.settle(owner,None);' \
    'owner' 'use of moved value'
refund='ledger::shrink(server, used, queued, amount, 0);'
reject settlement refund "$refund" 'return;' 'final(amount).n == 0'
reject settlement refund "$refund" "let n = amount.n; $refund server.release(n);" \
    'n <= net(*old(self))' 'precondition not satisfied'
# Checking the old value detects excess only on the next attempt.
reject ledger add 'if total <= limit' 'if used <= limit' 'r.is_some() == (used + n <= limit)'
reject settlement grant 'Err(Full::Output) => Ok(None),' \
    'Err(Full::Output) => Ok(Some(Amount { n: 0, output: true })),' 'Full::Output) ==> r == Ok'
