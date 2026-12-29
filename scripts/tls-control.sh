#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/tls.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/stream" "$tmp/proofs"
cp crates/ritsu-tls/proofs/{transport,sender_history}.rs "$tmp/proofs/"
reject() {
    cp crates/ritsu-tls/src/stream/{steps,window,output,fault,send_slot,session_steps}.rs "$tmp/src/stream/"
    local file=${5:-steps}.rs
    python3 scripts/mutate.py "crates/ritsu-tls/src/stream/$file" "$tmp/src/stream/$file" "$1" "$2"
    if "$verus" "$tmp/proofs/${6:-transport}.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${7:-postcondition not satisfied}" "$tmp/log" ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $4"
}
reject 'Poll::Ready(Err(error)) => return Poll::Ready(Err(error))' 'Poll::Ready(Err(_)) => return Poll::Ready(Ok(0))' 'event(*old(source)' 'error as clean EOF'
reject 'Some(e));' 'None);' 'match out.0' 'lost deferred error'
reject 'count += n' 'return (Poll::Ready(Ok(count)), None)' 'match out.0' 'unreported plaintext prefix'
reject '    (Poll::Ready(Ok(count)), None)' '    (Poll::Ready(Ok(0)), None)' 'match out.0' 'full buffer reported as EOF'
reject 'let finished = !handshaking;' 'let finished = true;' 'out.0 == !handshaking' 'premature handshake exit'
reject 'if !*closed {' 'if true {' 'requests(*final(conn))' 'repeated close notification'
reject 'conn.notify();' '' 'requests(*final(conn))' 'lost close notification'
reject 'while conn.wants_write()' 'while false' 'queued(*final(conn)).len() == 0' 'skipping queued records' output
reject 'let _ = records(io);' 'if !records(io) { return None; }' 'match out' 'pending after acceptance' output
reject 'if !io.poll_idle()' 'if io.poll_idle()' 'ready == idle' 'busy sender reported idle' output
reject 'self.refill(count);' 'self.refill(0);' 'if old(self).start < old(self).end' 'ignored async input count' window
reject 'self.refill(n)' 'self.refill(0)' 'unread(*final(self)' 'lost newly received bytes' window
reject 'self.start + count' 'self.end' 'final(self).start == old(self).start + count' 'discarded short-read suffix' window
reject '*fault = Some(Fault::Reported(k));' '*fault = None;' 'final(fault).is_some()' 'cleared reported failure' fault
reject 'self.start = 0;' 'self.start = count;' 'final(self).start == 0' 'skipped input on refill' window

slot() { reject "$1" "$2" "$3" "$4" send_slot sender_history "${5:-postcondition not satisfied}"; }
slot 'self.available.take()' 'None' 'r == old(self).available' 'lost sender'
slot 'self.available = held.take();' 'self.available = None;' 'final(self).available == *old(held)' 'skipped return'
slot 'g.lock().claim_or_wait(waker)' '{ let _ = g.lock(); (None, Some(waker)) }' 'if state(*old(g)).available.is_some()' 'skipped retry after cloning'
slot 'self.waiting = Some(waker);' 'self.waiting = None;' 'taken(*old(self), waker)' 'lost replacement waiter'
slot 'self.notify = true;' 'self.notify = false;' 'final(self).notify == old(self).available.is_none()' 'lost failure during loan'
slot 'self.notify = false;' 'self.notify = true;' 'clean(*final(self))' 'repeated failure on return'
slot 'sender.idle()' 'true' 'idle(self.available.unwrap())' 'busy extraction'
slot 'g.wake(w);' 'g.retire(w);' 'delivery(state(*old(g)).waiting' 'retired rather than woken'
slot 'let notify = g.lock().fail();' 'let notify = g.lock().fail(); let notify = None;' 'delivery(None' 'lost immediate broadcast'
slot $'g.lock().restore(held);\n    g.unlock();' 'g.lock().restore(held);' 'g.broadcast(n)' 'broadcast under lock' 'precondition not satisfied'
slot 'g.wake(w);' 'let _ = g.lock(); g.wake(w); g.unlock();' 'g.wake(w)' 'wake under lock' 'precondition not satisfied'
slot $'g.unlock();\n    if let Some(old) = unused {\n        g.retire(old);\n    }' $'if let Some(old) = unused { g.retire(old); }\n    g.unlock();' 'g.retire(old)' 'drop under lock' 'precondition not satisfied'
slot 'let waker = g.duplicate(w);' 'let _ = g.lock(); let waker = g.duplicate(w); g.unlock();' 'g.duplicate(w)' 'clone under lock' 'precondition not satisfied'
slot 'if !failed {' 'if failed {' 'state(*final(g)).notify ==' 'reversed failure forwarding'
reject 'return (0, true);' 'return (0, false);' 'r.1 == final(failure).is_some()' 'hidden input error' session_steps sender_history
reject 'if let Some(error) = conn.process()' 'if let Some(error) = None' 'match input::<C,F>' 'ignored packet error' session_steps sender_history
reject '(None, Some(error))' '(_, Some(error))' 'r == if read.is_some()' 'error before plaintext' session_steps sender_history
reject 'return Err(error.convert());' 'return Ok(());' 'r == if failure.is_some()' 'write after packet failure' session_steps sender_history
