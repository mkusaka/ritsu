#!/usr/bin/env bash
# Mutate the same Rust that Cargo builds, leaving all contracts in place.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/qpack.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
http=crates/ritsu-http-proto
src=src/h3/qpack
mkdir -p "$tmp/proofs" "$tmp/$src"
cp "$http/proofs/qpack.rs" "$tmp/proofs/"
cp "$http/$src/"*.rs "$tmp/$src/"
control() {
    local file=$src/$1.rs
    python3 scripts/mutate.py "$http/$file" "$tmp/$file" "$2" "$3"
    if "$verus" "$tmp/proofs/qpack.rs" >"$tmp/log" 2>&1 || ! grep -Fq "$4" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$http/$file" "$tmp/$file"
    echo "Rejected QPACK $1: $3 ($4)"
}
control stream 'b != 0x20' 'b > 0x20' 'postcondition not satisfied'
control stream 'self.0 = step(self.0, data[i]);' 'self.0 = step(State::Decoder, data[i]);' 'invariant not satisfied'
