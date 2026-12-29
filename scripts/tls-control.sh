#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/tls.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/stream" "$tmp/proofs"
cp crates/ritsu-tls/proofs/transport.rs "$tmp/proofs/"
reject() {
    local routine=$1
    shift
    cp crates/ritsu-tls/src/stream/{steps,window,output,fault}.rs "$tmp/src/stream/"
    local file=${5:-steps}.rs
    python3 scripts/mutate.py "crates/ritsu-tls/src/stream/$file" "$tmp/src/stream/$file" "$1" "$2"
    if "$verus" "$tmp/proofs/transport.rs" --verify-only-module "${file%.rs}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $4"
}
reject more 'Poll::Ready(Err(error)) => return Poll::Ready(Err(error))' 'Poll::Ready(Err(_)) => return Poll::Ready(Ok(0))' 'event(*old(source)' 'error as clean EOF'
reject read 'Some(e));' 'None);' 'match out.0' 'lost deferred error'
reject read 'count += n' 'return (Poll::Ready(Ok(count)), None)' 'match out.0' 'unreported plaintext prefix'
reject read '    (Poll::Ready(Ok(count)), None)' '    (Poll::Ready(Ok(0)), None)' 'match out.0' 'full buffer reported as EOF'
reject handshake_exit 'let finished = !handshaking;' 'let finished = true;' 'out.0 == !handshaking' 'premature handshake exit'
reject begin_close 'if !*closed {' 'if true {' 'requests(*final(conn))' 'repeated close notification'
reject begin_close 'conn.notify();' '' 'requests(*final(conn))' 'lost close notification'
reject drain 'while conn.wants_write()' 'while false' 'queued(*final(conn)).len() == 0' 'skipping queued records' output
reject write 'let _ = records(io);' 'if !records(io) { return None; }' 'match out' 'pending after acceptance' output
reject records 'if !io.poll_idle()' 'if io.poll_idle()' 'ready == idle' 'busy sender reported idle' output
reject poll_fill 'self.refill(n)' 'self.refill(0)' 'unread(*final(self)' 'lost newly received bytes' window
reject consume 'self.start + count' 'self.end' 'final(self).start == old(self).start + count' 'discarded short-read suffix' window
reject check '*fault = Some(Fault::Reported(k));' '*fault = None;' 'final(fault).is_some()' 'cleared reported failure' fault
reject refill 'self.start = 0;' 'self.start = count;' 'final(self).start == 0' 'skipped input on refill' window
