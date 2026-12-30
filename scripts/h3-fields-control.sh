#!/usr/bin/env bash
# Keep the wire and field contracts fixed; change only executable statements.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
http=crates/ritsu-http-proto
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# framing.rs reads server steps and the shared UTF-8 contract.
mkdir -p "$tmp/ritsu-http-proto"
cp -R "$http/src" "$http/proofs" "$tmp/ritsu-http-proto/"
ln -s "$PWD/crates/ritsu-http" "$tmp/ritsu-http"
ln -s "$PWD/crates/verus-memory" "$tmp/verus-memory"
reject() {
    local src=src/h3/fields/$1.rs
    python3 scripts/mutate.py "$http/$src" "$tmp/ritsu-http-proto/$src" "$2" "$3"
    if "$verus" "$tmp/ritsu-http-proto/proofs/h3_fields.rs" --verify-only-module "$1" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${4:-postcondition not satisfied}" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$http/$src" "$tmp/ritsu-http-proto/$src"
    echo "Rejected HTTP/3 $1: $2 -> $3"
}
reject length 'framing::number(digits, 10)' 'framing::number(digits, 16)'
reject length 'if !framing::consistent(prev, n)' 'if !framing::consistent(None, n)'
reject check 'if fold(b) != b' 'if fold(b) == b'
reject check '&& scheme(v)' '&& !scheme(v)'
reject check 'q.regular || v.is_empty()' 'v.is_empty()'
reject check 'q.method.is_none()' 'true'
reject check '!same(v, b"CONNECT", false)' 'true'
reject check '|| same(n, b"upgrade", false)' '|| false'
reject check 'b"trailers", true' 'b"trailers", false'
reject check '!authority_matches(a.as_slice(), v)' 'false'
reject check '|| slots.path.is_none()' '|| false'
reject check 'slots.length.is_some() || slots.host.is_some()' 'slots.host.is_some()'
reject join 'C::decode(trailers, frame.payload)' 'C::decode(trailers, rest)'
reject join 'validate(fields.as_slice(), trailers)' 'validate(fields.as_slice(), false)'
reject join 'Error::DecompressionFailed' 'Error::Message'
reject join 'as u64, slots.length' 'as u64, None'
reject join 'frame.payload.len() as u64, None' '0, None'
reject join 'self.machine.finish(rest)' 'self.machine.finish(&[])'
