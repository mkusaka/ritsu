#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/tls.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/stream" "$tmp/proofs"
cp crates/ritsu-tls/proofs/transport.rs "$tmp/proofs/"
reject() {
    python3 scripts/mutate.py crates/ritsu-tls/src/stream/steps.rs "$tmp/src/stream/steps.rs" "$1" "$2"
    if "$verus" "$tmp/proofs/transport.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $4"
}
reject 'ReadStep::Return(Err(e))' 'ReadStep::Return(Ok(0))' 'match next' 'error as clean EOF'
reject 'Some(e)),' 'None),' 'match next' 'lost deferred error'
reject 'count + n' 'count' 'match next' 'replayed plaintext prefix'
reject 'let finished = !handshaking;' 'let finished = true;' 'out.0 == !handshaking' 'premature handshake exit'
reject 'return false;' 'return true;' 'out == !*old(closed)' 'repeated close notification'
