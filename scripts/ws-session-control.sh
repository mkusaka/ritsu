#!/usr/bin/env bash
# Break the production transition, never its specification.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ws=crates/ritsu-ws
mkdir -p "$tmp/ws/proofs" "$tmp/ws/src" "$tmp/verus-memory/proofs/support" "$tmp/verus-async/proofs/shared"
cp crates/verus-async/proofs/shared/poll.rs "$tmp/verus-async/proofs/shared/"
cp crates/verus-memory/proofs/support/std_specs.rs "$tmp/verus-memory/proofs/support/"
cp "$ws/proofs/port.rs" "$ws/proofs/ws_session.rs" "$tmp/ws/proofs/"
cp -R "$ws/proofs/support" "$tmp/ws/proofs/"
cp "$ws/src/"{chunk,frame,message,outgoing,port_steps,public_error,shutdown,utf8,waits}.rs "$tmp/ws/src/"
cp -R "$ws/src/frame" "$tmp/ws/src/"
control() {
    local source=$ws/src/$2.rs dest=$tmp/ws/src/$2.rs
    python3 scripts/mutate.py "$source" "$dest" "$3" "$4"
    if "$verus" "$tmp/ws/proofs/$1.rs" --verify-only-module "$2" ${5:+--verify-function "$5"} >"$tmp/log" 2>&1 ||
        ! grep -Eq 'postcondition not satisfied|assertion failed|invariant not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$dest"
    echo "Rejected $2: $3 -> $4"
}
control ws_session message 'reason: String::new()' 'reason: String::from("x")' status_only
control ws_session outgoing 'state.failure = Some(error)' 'state.failure = None' reject
control ws_session outgoing 'self.start(Some(frame), state.stop.is_some())' 'self.start(None, state.stop.is_some())' reject
control ws_session outgoing 'self.start(Some(frame), state.stop.is_some())' 'self.start(Some(frame), true)' reject
control ws_session waits 'Some(l) if l <= waited' 'Some(l) if l < waited' ahead_expired
control ws_session waits '!closing && unfinished && matches!' 'unfinished && matches!' ahead_expired
control port chunk 'self.sent += count' 'self.sent += 0'
control port chunk 'self.sent == self.bytes.len() && !self.unflushed' 'self.sent == self.bytes.len() || !self.unflushed'
control port chunk 'self.sent..]' '0..]'
control port chunk '*closed |= self.closes' '*closed = self.closes'
control ws_session chunk 'self.deadline = None;' '' first_flush
control ws_session chunk 'if !done {' 'if false {' first_flush
control port port_steps 'deadline_changed || before != after' 'deadline_changed' stale
control port port_steps '        s.changed();' '        let _ = s;' signal_change
control port port_steps 'slot.take()' 'None' take_port
control port port_steps '*slot = held.take()' '*slot = None' restore_port
control port port_steps 'pending || !finished' 'pending && !finished'
control port port_steps 's.released();' 's.residue();'
control port port_steps 'if s.pending()' 'if !s.pending()'
control ws_session frame '*start += used;' '*start += 0;' buffered
control ws_session outgoing 'if !chunk.is_done()' 'if chunk.is_done()' next
control ws_session outgoing 'else if self.pending()' 'else if !self.pending()' next
control ws_session outgoing 'n.saturating_sub(1) / size + 1' 'n / size + 1'
control ws_session outgoing 'let fin = tail.is_empty()' 'let fin = true'
control ws_session outgoing 'bytes.append(&mut self.queue)' 'self.queue.clear()'
control ws_session outgoing 'self.pongs.push_back(payload)' 'self.pongs.push_front(payload)'
control ws_session outgoing 'self.pongs.len() == MAX_PONGS' 'self.pongs.len() > MAX_PONGS'
control ws_session outgoing 'Event::Ping(p) => self.answer(p)' 'Event::Ping(p) => ()'
control ws_session outgoing '                Opcode::Pong,' '                Opcode::Ping,'
control ws_session outgoing 'if self.closing {' 'if false {'
control ws_session outgoing 'self.start(reply(&frame), stopped)' 'self.start(None, stopped)'
control ws_session outgoing '                Opcode::Close,' '                Opcode::Pong,'
control ws_session message '[(code >> 8) as u8, code as u8]' '[code as u8, (code >> 8) as u8]'
control ws_session shutdown 'if self.stop.is_some()' 'if false'
control ws_session shutdown 'return Phase::Ending(outcome, self.end_deadline)' 'return Phase::Over(outcome)' phase
control ws_session shutdown 'return Phase::Ending(outcome, self.end_deadline)' 'return Phase::Ending(outcome, None)' phase
control ws_session shutdown 'Self::IdleTimeout => Error::IdleTimeout' 'Self::IdleTimeout => Error::MessageTimeout' report
control ws_session shutdown 'Self::Io(kind) => Error::Io(io(kind))' 'Self::Io(_) => Error::Eof' report
control ws_session shutdown 'Some(Stop::Stalled) => Error::SendTimeout' 'Some(Stop::Stalled) => Error::Closed' usable
control ws_session waits 'at <= now() && end == wake' 'at <= now()' receive_expired
control ws_session shutdown 'if sent || matches!' 'if sent && matches!'
control ws_session shutdown 'self.ending = Some(result)' 'self.ending = None'
control ws_session shutdown 'Some(l) if l > c' 'Some(l) if l < c'
control ws_session shutdown 'self.outcome = Some(result)' 'self.outcome = None'
control ws_session waits 'arm(&mut self.close, span, now)' 'arm(&mut self.eof, span, now)' start
control ws_session waits 'arm(&mut self.eof, span, now)' 'arm(&mut self.close, span, now)' server
control ws_session waits 'if slot.is_none()' 'if true' arm
control ws_session waits 'Poll::Pending if woken => Look::Unknown' 'Poll::Pending if woken => Look::Quiet' look
control ws_session waits 'Look::Unknown if *left > 0' 'Look::Unknown if false' settle
control ws_session waits 'if *late {' 'if false {'
control ws_session waits 'now().checked_add(chance)' 'None'
control ws_session waits 'Some(x.min(y))' 'Some(x.max(y))'
control ws_session waits 'limit?.saturating_sub(waited)' 'limit?'
control ws_session waits 'total.saturating_add(elapsed)' 'elapsed'
control ws_session waits 'if !expired {' 'if expired {'
control ws_session waits 'wake: limit,' 'wake: None,'
control ws_session waits 'deadline(self.received, self.idle)' 'deadline(now, self.idle)'
control ws_session waits '*last = Some(now)' '*last = None'
control ws_session waits 'wake: earlier(limit, alarm)' 'wake: limit'
