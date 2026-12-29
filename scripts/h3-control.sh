#!/usr/bin/env bash
# Mutate only executable statements, leaving all contracts in place.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src" "$tmp/proofs"
cp crates/ritsu-http-proto/proofs/h3_frame.rs "$tmp/proofs/"
cp -R crates/ritsu-http-proto/src/h3 "$tmp/src/"
reject() {
    local src=crates/ritsu-http-proto/src/h3/$1.rs dst=$tmp/src/h3/$1.rs
    python3 scripts/mutate.py "$src" "$dst" "$2" "$3"
    if "$verus" "$tmp/proofs/h3_frame.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${4:-postcondition not satisfied}" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$src" "$dst"
    echo "Rejected HTTP/3 $1: $2 -> $3"
}
reject varint 'Some((n, &input[i..]))' 'Some((n, &input[..]))'
reject varint 'write(out, n, 4, 2)' 'write(out, n, 4, 1)'
reject frame 'if rest.len() < n' 'if rest.len() <= n'
reject frame '&rest[n..]' '&rest[..]'
reject frame 'len > 1_048_576' 'len > 2_097_152'
reject frame '2 | 5 | 6 | 8 | 9' '2 | 5 | 6 | 8'
reject frame 'if !rest.is_empty()' 'if rest.len() > 1'
reject frame 'bytes.extend_from_slice(body)' 'bytes.extend_from_slice(&[])' 'assertion failed'
reject settings 'ids[i] == id' 'ids[i] == 0'
reject settings 'count == 64' 'count == 63'
reject settings '(2..=5)' '(2..=4)' 'invariant not satisfied at end of loop body'
