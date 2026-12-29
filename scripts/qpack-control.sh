#!/usr/bin/env bash
# Mutate the same Rust that Cargo builds, leaving all contracts in place.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/qpack.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
http=crates/ritsu-http-proto
src=src/h3/qpack
mkdir -p "$tmp/proofs/specs" "$tmp/$src" "$tmp/src/h2/hpack"
cp "$http/proofs/"{qpack,hpack}.rs "$tmp/proofs/"
cp "$http/proofs/specs/"{qpack,hpack_bits,hpack_round_trip}.rs "$tmp/proofs/specs/"
cp "$http/src/packed.rs" "$tmp/src/"
cp "$http/src/h2/hpack/"{bits,bounds,decode,encode}.rs "$tmp/src/h2/hpack/"
cp "$http/$src/"*.rs "$tmp/$src/"
control() {
    local file=$src/$1.rs
    python3 scripts/mutate.py "$http/$file" "$tmp/$file" "$2" "$3"
    if "$verus" "$tmp/proofs/qpack.rs" --verify-only-module "$1" >"$tmp/log" 2>&1 || ! grep -Fq "$4" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$http/$file" "$tmp/$file"
    echo "Rejected QPACK $1: $3 ($4)"
}
control number '128 + (rest % 128)' '127 + (rest % 128)' 'assertion failed'
control line 'if written > room' 'if false' 'precondition not satisfied'
control line 'if n > w.len() - k' 'if n > w.len()' 'precondition not satisfied'
control line '(copy(name), rest, never)' '(copy(name), rest, false)' 'postcondition not satisfied'
control line 'Ok((t[i], &w[k..]))' 'Ok((t[0], &w[k..]))' 'postcondition not satisfied'
control stream 'w[0] != 0' 'w[0] > 1' 'postcondition not satisfied'
control decode 'used = total;' 'used = total - 1;' 'invariant not satisfied'
control decode 'w = rest;' 'w = &w[..];' 'decreases not satisfied'
control encode 'if !f.sensitive {' 'if true {' 'invariant not satisfied'
control encode 'out.extend_from_slice(&f.value);' 'out.extend_from_slice(&f.name);' 'assertion failed'
control stream 'b != 0x20' 'b > 0x20' 'postcondition not satisfied'
control stream 'self.0 = step(self.0, data[i]);' 'self.0 = step(State::Decoder, data[i]);' 'invariant not satisfied'
