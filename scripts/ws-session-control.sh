#!/usr/bin/env bash
# Break the production transition, never its specification.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ws=crates/ritsu-ws
mkdir -p "$tmp/ws"
cp -R "$ws/src" "$ws/proofs" "$tmp/ws/"
control() {
    local source=$ws/src/$2.rs dest=$tmp/ws/src/$2.rs
    python3 scripts/mutate.py "$source" "$dest" "$3" "$4"
    if "$verus" "$tmp/ws/proofs/$1.rs" --verify-only-module "$2" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'postcondition not satisfied|assertion failed|invariant not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$dest"
    echo "Rejected $2: $3 -> $4"
}
control port chunk 'self.sent += count' 'self.sent += 0'
control port chunk 'self.sent == self.bytes.len() && !self.unflushed' 'self.sent == self.bytes.len() || !self.unflushed'
control port chunk 'self.sent..]' '0..]'
control port chunk '*closed |= self.closes' '*closed = self.closes'
control port port_steps 'slot.take()' 'None'
control port port_steps '*slot = held.take()' '*slot = None'
control port port_steps 'pending || !finished' 'pending && !finished'
control port port_steps 's.released();' 's.residue();'
control port port_steps 'if s.pending()' 'if !s.pending()'
