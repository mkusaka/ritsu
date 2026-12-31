#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/tls.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/stream" "$tmp/proofs"
cp crates/ritsu-tls/proofs/{transport,sender_history,split_wake}.rs "$tmp/proofs/"
reject() {
    local routine=$1
    shift
    cp crates/ritsu-tls/src/stream/{steps,window,output,fault,send_slot,session_steps,fanout,turn}.rs "$tmp/src/stream/"
    local file=${5:-steps}.rs
    python3 scripts/mutate.py "crates/ritsu-tls/src/stream/$file" "$tmp/src/stream/$file" "$1" "$2"
    if "$verus" "$tmp/proofs/${6:-transport}.rs" --verify-only-module "${file%.rs}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq "${7:-postcondition not satisfied}" "$tmp/log" ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $4"
}
reject poll_turn 'next.is_none() || *next == Some(side)' 'true' 'if old(stream).is_some()' 'taking the other turn' turn split_wake
reject waiter 'waiting[side]' 'waiting[1 - side]' 'ensures *slot' 'borrowing the other waiter' turn split_wake
reject register 'Side::Read => &mut pair.0' 'Side::Read => &mut pair.1' 'ensures match side' 'reader overwriting writer' fanout split_wake
reject detach 'pair.1.take()' 'None' 'out == *old(pair)' 'lost detached writer' fanout split_wake
reject deliver 'd.send(reader);' '' 'ensures calls' 'missing reader wake' fanout split_wake
reject deliver 'd.send(writer);' '' 'ensures calls' 'missing writer wake' fanout split_wake
reject deliver 'if !matches!(running, Some(Side::Write))' 'if true' 'ensures calls' 'waking running writer' fanout split_wake
reject record '*fault = Some(Fault::Fresh(error));' '*fault = None;' 'ensures *final(fault)' 'unlatched send error' fault
reject more 'Poll::Ready(Err(error)) => return Poll::Ready(Err(error))' 'Poll::Ready(Err(_)) => return Poll::Ready(Ok(0))' 'event(*old(source)' 'error as clean EOF'
reject read 'Some(e));' 'None);' 'match out.0' 'lost deferred error'
reject read 'count += n' 'return (Poll::Ready(Ok(count)), None)' 'match out.0' 'unreported plaintext prefix'
reject read '    (Poll::Ready(Ok(count)), None)' '    (Poll::Ready(Ok(0)), None)' 'match out.0' 'full buffer reported as EOF'
reject handshake_exit 'let finished = !handshaking;' 'let finished = true;' 'out.0 == !handshaking' 'premature handshake exit'
reject flight 'if shortcut {' 'if tickets {' 'out is Tickets' 'tickets during handshake or failure'
reject flight 'AfterFlush(finished && !failed, shared)' 'AfterFlush(true, shared)' 'finished(next)' 'premature flush permission'
reject resume 'Ok(()) if next.0' 'Ok(()) if true' 'match out' 'publication on incomplete flush state'
reject resume 'Err(error) => Err(error),' 'Err(_) => Ok(Resume::Done(Complete(next.1))),' 'match out' 'publication after failed flush'
# Equal handshake observations on another connection do not authorize this one.
cp crates/ritsu-tls/src/stream/steps.rs "$tmp/src/stream/"
python3 scripts/mutate.py crates/ritsu-tls/proofs/transport.rs "$tmp/proofs/transport.rs" \
    'steps::flight(shared, observe)' 'steps::flight(_other, observe)'
if "$verus" "$tmp/proofs/transport.rs" --verify-root --verify-function publication >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'steps::owner(done.unwrap()) == shared' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected publication for another session'
python3 scripts/mutate.py crates/ritsu-tls/proofs/transport.rs "$tmp/proofs/transport.rs" \
    'if ready {' 'if true {'
if "$verus" "$tmp/proofs/transport.rs" --verify-root --verify-function resume_records >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" || ! grep -Fq 'collected(cut).is_prefix_of(sent(*io))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected pending drain reported complete'
cp crates/ritsu-tls/proofs/transport.rs "$tmp/proofs/"
reject write 'let _ = first_batch(io, guard);' 'let _ = guard;' 'match out' 'accepted bytes without record collection' output
reject begin_close 'if !*closed {' 'if true {' 'requests(*final(conn))' 'repeated close notification'
reject begin_close 'conn.notify();' '' 'requests(*final(conn))' 'lost close notification'
reject drain 'while conn.wants_write()' 'while false' 'queued(*final(conn)).len() == 0' 'skipping queued records' output
reject write 'let _ = first_batch(io, guard);' 'if !first_batch(io, guard) { return None; }' 'match out' 'pending after acceptance' output
reject first_batch $'io.start();\n    records(io)' 'records(io)' 'records(io)' 'unstarted first batch' output transport 'precondition not satisfied'
reject first_batch 'io.collect(Some(guard))' 'io.collect(None)' 'queued(guard)' 'discarded acceptance guard' output
reject records 'if !io.poll_idle()' 'if io.poll_idle()' 'ready == idle' 'busy sender reported idle' output
reject fill_window 'self.refill(count);' 'self.refill(0);' 'if old(self).start < old(self).end' 'ignored async input count' window
reject poll_fill 'self.refill(n)' 'self.refill(0)' 'unread(*final(self)' 'lost newly received bytes' window
reject consume 'self.start + count' 'self.end' 'final(self).start == old(self).start + count' 'discarded short-read suffix' window
reject check '*fault = Some(Fault::Reported(k));' '*fault = None;' 'final(fault).is_some()' 'cleared reported failure' fault
reject refill 'self.start = 0;' 'self.start = count;' 'final(self).start == 0' 'skipped input on refill' window

slot() { reject "$1" "$2" "$3" "$4" "$5" send_slot sender_history "${6:-postcondition not satisfied}"; }
slot probe 'self.available.take()' 'None' 'r == old(self).available' 'lost sender'
slot restore 'self.available = held.take();' 'self.available = None;' 'final(self).available == *old(held)' 'skipped return'
slot skip_push '!conn.wants_write()' 'true' 'skip == (slot.available.is_some()' 'skipped queued alert'
slot skip_push 'slot.extractable() &&' '' 'skip == (slot.available.is_some()' 'skipped suspended send'
slot finish_acquire 'g.lock().claim_or_wait(waker)' '{ let _ = g.lock(); (None, Some(waker)) }' 'if sender.is_some()' 'skipped retry after cloning'
slot claim_or_wait 'self.waiting = Some(waker);' 'self.waiting = None;' 'taken(*old(self), waker)' 'lost replacement waiter'
slot fail 'self.notify = true;' 'self.notify = false;' 'final(self).notify == old(self).available.is_none()' 'lost failure during loan'
slot restore 'self.notify = false;' 'self.notify = true;' 'clean(*final(self))' 'repeated failure on return'
slot extractable 'sender.idle()' 'true' 'idle(self.available.unwrap())' 'busy extraction'
slot release 'g.wake(w);' 'g.retire(w);' 'delivery(state(*old(g)).waiting' 'retired rather than woken'
slot report 'let notify = g.lock().fail();' 'let notify = g.lock().fail(); let notify = None;' 'delivery(None' 'lost immediate broadcast'
slot release $'g.lock().restore(held);\n    g.unlock();' 'g.lock().restore(held);' 'g.broadcast(n)' 'broadcast under lock' 'precondition not satisfied'
slot release 'g.wake(w);' 'let _ = g.lock(); g.wake(w); g.unlock();' 'g.wake(w)' 'wake under lock' 'precondition not satisfied'
slot finish_acquire $'g.unlock();\n    if let Some(old) = unused {\n        g.retire(old);\n    }' $'if let Some(old) = unused { g.retire(old); }\n    g.unlock();' 'g.retire(old)' 'drop under lock' 'precondition not satisfied'
slot finish_acquire 'let waker = g.duplicate(w);' 'let _ = g.lock(); let waker = g.duplicate(w); g.unlock();' 'g.duplicate(w)' 'clone under lock' 'precondition not satisfied'
slot report 'if !failed {' 'if failed {' 'state(*final(g)).notify ==' 'reversed failure forwarding'
reject feed 'return (0, true);' 'return (0, false);' 'r.1 == final(failure).is_some()' 'hidden input error' session_steps sender_history
reject feed 'if let Some(error) = conn.process()' 'if let Some(error) = None' 'match input::<C,F>' 'ignored packet error' session_steps sender_history
reject take '(None, Some(error))' '(_, Some(error))' 'r == if read.is_some()' 'error before plaintext' session_steps sender_history
reject writable 'return Err(error.convert());' 'return Ok(());' 'r == if failure.is_some()' 'write after packet failure' session_steps sender_history
