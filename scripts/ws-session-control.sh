#!/usr/bin/env bash
# Break the production transition, never its specification.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ws=crates/ritsu-ws
mkdir -p "$tmp/ws/proofs" "$tmp/ws/src" "$tmp/verus-memory/proofs/support"
cp crates/verus-memory/proofs/support/std_specs.rs "$tmp/verus-memory/proofs/support/"
cp "$ws/proofs/port.rs" "$ws/proofs/session.rs" "$tmp/ws/proofs/"
cp -R "$ws/proofs/support" "$tmp/ws/proofs/"
cp "$ws/src/"{chunk,frame,message,outgoing,port_steps,shutdown,utf8,waits}.rs "$tmp/ws/src/"
cp -R "$ws/src/frame" "$tmp/ws/src/"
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
control session outgoing 'n.saturating_sub(1) / size + 1' 'n / size + 1'
control session outgoing 'let fin = tail.is_empty()' 'let fin = true'
control session outgoing 'bytes.append(&mut self.queue)' 'self.queue.clear()'
control session outgoing 'self.pongs.push_back(payload)' 'self.pongs.push_front(payload)'
control session outgoing 'self.pongs.len() == MAX_PONGS' 'self.pongs.len() > MAX_PONGS'
control session outgoing 'Event::Ping(p) => self.answer(p)' 'Event::Ping(p) => ()'
control session outgoing '                Opcode::Pong,' '                Opcode::Ping,'
control session outgoing 'if self.closing {' 'if false {'
control session outgoing 'self.start(reply(&frame), stopped)' 'self.start(None, stopped)'
control session outgoing '                Opcode::Close,' '                Opcode::Pong,'
control session message '[(code >> 8) as u8, code as u8]' '[code as u8, (code >> 8) as u8]'
control session shutdown 'if self.stop.is_some()' 'if false'
control session shutdown 'return Phase::Ending(outcome)' 'return Phase::Over(outcome)'
control session shutdown 'if sent || matches!' 'if sent && matches!'
control session shutdown 'self.ending = Some(result)' 'self.ending = None'
control session shutdown 'Some(l) if l > c' 'Some(l) if l < c'
control session shutdown 'self.outcome = Some(result)' 'self.outcome = None'
control session waits 'if slot.is_none()' 'if true'
control session waits 'if *late {' 'if false {'
control session waits 'now().checked_add(chance)' 'None'
control session waits 'Some(x.min(y))' 'Some(x.max(y))'
control session waits 'limit?.saturating_sub(waited)' 'limit?'
control session waits 'total.saturating_add(elapsed)' 'elapsed'
control session waits 'if !expired {' 'if expired {'
control session waits 'wake: limit,' 'wake: None,'
control session waits 'deadline(self.received, self.idle)' 'deadline(now, self.idle)'
control session waits '*last = Some(now)' '*last = None'
control session waits 'wake: earlier(limit, alarm)' 'wake: limit'
