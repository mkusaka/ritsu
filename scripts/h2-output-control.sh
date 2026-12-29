#!/usr/bin/env bash
# Each substitution changes one production rule, never the contract.
set -euo pipefail
cd "$(dirname "$0")/.."
root=${1:-crates/ritsu-http/proofs/h2_output.rs}
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/h2-output.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/proofs" "$tmp/src/h2"
cp "$root" "$tmp/proofs/"
src=crates/ritsu-http/src/h2
cp "$src/output.rs" "$tmp/src/h2/"
reject() {
    local copy=$tmp/src/h2/$1.rs
    python3 scripts/mutate.py "$src/$1.rs" "$copy" "$2" "$3"
    if "$verus" "$tmp/proofs/h2_output.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq "${5:-postcondition not satisfied}" "$tmp/log" ||
       ! grep -Fq "$4" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$src/$1.rs" "$copy"
    echo "Rejected HTTP/2 output rule: $3"
}
reject output '9 + data.len() as u64' '8 + data.len() as u64' '*final(selected) == *old(selected) + 9 + data.len()'
reject output '*p = Some((cmd, offset));' '*p = None;' 'valid(*final(c), *final(p))'
reject output '*pos += n - header;' '*pos += 0;' 'assert(remaining(*c, *p)' 'assertion failed'
reject output 'c.advance(header)' 'c.advance(0)' 'assert(remaining(*c, *p)' 'assertion failed'
reject output '*flushed = selected - pending as u64;' '*flushed = selected;' '*final(flushed) == covered'
