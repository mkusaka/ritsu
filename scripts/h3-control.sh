#!/usr/bin/env bash
# Mutate only executable statements, leaving all contracts in place.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src" "$tmp/proofs/specs"
cp crates/ritsu-http-proto/proofs/specs/{h3,h3_trace}.rs "$tmp/proofs/specs/"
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
reject varint 'input.split_at(i).1' 'input.split_at(i).0'
reject varint 'input.split_at(i).1' 'input.split_at(i+1).1' 'precondition not satisfied'
reject varint 'write(out, n, 4, 2)' 'write(out, n, 4, 1)'
reject varint 'out.len() > isize::MAX as usize - 8' 'out.len() == isize::MAX as usize - 8'
reject varint 'out.len() > isize::MAX as usize - 8' 'out.len() >= isize::MAX as usize - 8'
reject varint 'out.len() > isize::MAX as usize - 8' 'out.len() > isize::MAX as usize + 8' 'precondition not satisfied'
reject varint 'out.len() > isize::MAX as usize - 8' 'out.len() > isize::MAX as usize / 8'
reject frame 'if rest.len() < n' 'if rest.len() <= n'
reject frame 'Ok(Some((frame, tail)))' 'Ok(Some((frame, rest)))'
reject frame 'len > 1_048_576' 'len > 2_097_152'
reject frame '2 | 5 | 6 | 8 | 9' '2 | 5 | 6 | 8'
reject frame 'if !rest.is_empty()' 'if rest.len() > 1'
reject frame 'bytes.extend_from_slice(body)' 'bytes.extend_from_slice(&[])' 'assertion failed'
reject settings 'ids[i] == id' 'ids[i] == 0' 'invariant not satisfied at end of loop body'
reject settings 'count == 64' 'count == 63'
reject settings 'matches!(id, 2..=5)' 'matches!(id, 2..=4)' 'invariant not satisfied at end of loop body'
reject mod 'Self::Message | Self::Incomplete' 'Self::Incomplete'
reject streams '0 if !self.control' '0 if self.control'
reject streams '2 if !self.encoder' '2 if !self.decoder'
reject streams 'matches!(role, Uni::Ignore)' 'matches!(role, Uni::Encoder)'
reject streams 'if kind == 4' 'if kind == 0'
reject streams '3 => Error::Id' '3 => return Ok(())'
reject streams 'id > last' 'id < last'
reject streams 'id < last' 'id > last'
reject streams '(Stage::Body, 0)' '(Stage::Trailers, 0)'
reject streams 'self.total += n' 'self.total += n / 2'
reject streams 'self.total > 1_048_576 - n' 'self.total >= 1_048_576 - n'
reject streams 'n != self.total' 'n < self.total'
reject streams 'return Ok(false)' 'return Ok(true)'
reject streams 'self.apply(f.kind, f.payload.len() as u64, length)' 'self.apply(f.kind, 0, length)'
reject streams 'if !rest.is_empty()' 'if rest.len() > 1'
