#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/streams.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

# Mutate the production transitions, not the history or its contracts.
mkdir -p "$tmp/streams/proofs" "$tmp/streams/src/h2/streams"
cp crates/ritsu-http-proto/proofs/h2_streams.rs "$tmp/streams/proofs/"
ln -s "$PWD/crates/verus-async" "$tmp/verus-async"
for rule in burst refill routing progress deadline padding replay retirement epoch ends cut release grant debit adjust \
    exhausted threshold scope force defer remote capacity terminal cleanup second_end \
    lookup unread queued commit writable suffix preserve slots stop forgotten reopen dispatch late body_end cancel_key settings payment probe index peer wire underflow victim youngest stalled lone waiter credit; do
    file=limits
    diagnostic='postcondition not satisfied'
    case "$rule" in
        burst) old='Bucket::new(16)'; new='Bucket::new(17)'; expected='s.0[2].rate == 16' ;;
        refill) old='self.tokens -= 1000'; new='self.tokens -= 999'; expected='final(self).tokens +' ;;
        routing) old='self.0[cost as usize]'; new='self.0[0]'; expected='0 <= i < 6 ==> (if i == cost as int' ;;
        progress) old='if n != 0 {'; new='if n == 0 {'; expected='final(self).last ==' ;;
        deadline) old='now - self.last >= pace.stall'; new='now - self.last > pace.stall'; expected='now - self.last >= pace.stall' ;;
        padding) file=rules; old='c.pending += wire - body'; new='c.pending += 0'; expected='final(c).pending + body' ;;
        replay) file=rules; old='through - released'; new='through - through'; expected='received - held + r == through' ;;
        retirement) file=rules; old='if id <= *high'; new='if id < *high'; expected='open == (id > *old(high)' ;;
        epoch) file=rules; old='    owner == connection && live'; new='    live'; expected='ok == (owner == connection' ;;
        ends) file=rules; old='remote: was.remote || remote'; new='remote: remote'; expected='r.remote == (was.remote || remote)' ;;
        cut) file=rules; old='if last < old_cut'; new='if last > old_cut'; expected='r <= old_cut' ;;
        release) file=rules; old='c.pending += n'; new='c.pending += 0'; expected='final(c).pending == old(c).pending + n' ;;
        grant) file=rules; old='c.pending = 0'; new='c.pending = n'; expected='final(c).pending == 0' ;;
        exhausted) file=rules; old='c.free == 0 || (c.pending > 0 && c.pending >= c.free / 2)'; new='c.pending > 0 && c.pending >= c.free / 2'; expected='due == (c.free == 0' ;;
        threshold) file=rules; old='c.pending >= c.free / 2'; new='c.pending > c.free / 2'; expected='due == (c.free == 0' ;;
        scope) file=machine; old='&self.live[i].receive'; new='&self.receive'; expected='due(*self, key, r)' ;;
        force) file=machine; old='if force || self.grant_due(key)'; new='if self.grant_due(key)'; expected='coalesced(*old(self)' ;;
        defer) file=machine; old='if force || self.grant_due(key)'; new='if force'; expected='coalesced(*old(self)' ;;
        remote) file=machine; old='if self.live[i].ends.remote {'; new='if true {'; expected='granted(*old(self)' ;;
        capacity) file=machine; old='n > 65_536 - s.queued'; new='n >= 65_536 - s.queued'; expected='queued(*old(self)' ;;
        cleanup) file=machine; old='if self.live[i].ends.local {'; new='if false {'; expected='r == Ok(Action::Reset(key_id(key)' ;;
        second_end) file=machine; old=$'if s.ends.local\n            || n > 16_384'; new='if n > 16_384'; expected='accepted(*old(self)' ;;
        terminal) file=machine; old='(end && n != s.queued)'; new='(end && n <= s.queued)'; expected='accepted(*old(self)' ;;
        debit) file=rules; old='*stream -= amount'; new='*stream -= 0'; expected='*final(stream) + n' ;;
        adjust) file=rules; old='0x7fff_ffff..=0x7fff_ffff'; new='0x7fff_ffff..=0x7fff_fffe'; expected='ok == (-2147483647' ;;
        lookup) file=machine; old='} else if current > id {'; new='} else if false {'; expected='self.live@[self.order@[r.unwrap() as int] as int].id == id' ;;
        unread) file=machine; old='self.receive, s.receive.held'; new='self.receive, 0'; expected='deletion(*old(self)' ;;
        queued) file=machine; old='self.queued += n'; new='self.queued += 0'; diagnostic='assertion failed'; expected='assert(valid(*self))' ;;
        commit) file=machine; old='self.live[i].send, n'; new='self.live[i].send, 0'; expected='committed(*old(self)' ;;
        writable) file=machine; old='self.send.min(s.send).max(0)'; new='self.send.max(0)'; expected='writable_count(*self,key' ;;
        suffix) file=machine; old='s.queued -= n;'; new='s.queued -= 0;'; expected='progress(*old(self)' ;;
        preserve) file=machine; old='rules::release(&mut s.receive, n);'; new='s.ends.local = true; rules::release(&mut s.receive, n);'; expected='consumed(*old(self)' ;;
        slots) file=machine; old='self.controls == 128'; new='self.controls == 129'; expected='quiet(*old(self)' ;;
        stop) file=machine; old='self.cut = Some(last)'; new='self.cut = Some(LAST)'; expected='cut(*final(self)) == r' ;;
        forgotten) file=input; old='self.dispatched = id;'; new='self.dispatched = 0;'; expected='header(*old(self)' ;;
        reopen) file=input; old='if self.cut.is_some() {'; new='if false {'; expected='header(*old(self)' ;;
        dispatch) file=input; old='return Ok(Action::Trailers(key))'; new='return Ok(Action::Open(key, end))'; expected='header(*old(self)' ;;
        late) file=input; old=$'return Ok(Action::None);\n        };\n        if let Some(e) = error'; new=$'return Ok(Action::Data(self.key(id), body, end));\n        };\n        if let Some(e) = error'; expected='payload(*old(self)' ;;
        body_end) file=input; old='return self.data(id, f.len, body, end);'; new='return self.data(id, f.len, body, false);'; expected='step(*old(self)' ;;
        cancel_key) file=machine; old=$'self.reject(\n            key.id,'; new='self.reject(0,'; expected='cancelled(*old(self)' ;;
        settings) file=input; old='self.initial = value'; new='self.initial = 0'; expected='adjusted(*old(self)' ;;
        payment) file=input; old=$'Payload::SettingsAck => {\n                self.pay(Cost::Settings)'; new=${old/Cost::Settings/Cost::Tiny}; diagnostic='assertion failed'; expected='paid(*old(self), *self, 3)' ;;
        probe) file=input; old='if !ack && self.probe'; new='if !ack || self.probe'; expected='bucket(cost) ==' ;;
        index) file=machine; old='self.live[i].id, key.connection'; new='self.live[i + 1].id, key.connection'; diagnostic='precondition not satisfied'; expected='self.live[i + 1]' ;;
        peer) file=input; old='self.peer_cut = rules::lower(self.peer_cut, last)'; new='self.peer_cut = LAST'; diagnostic='precondition not satisfied'; expected='b.peer_cut <= a.peer_cut' ;;
        wire) file=input; old='self.receive, wire, keep'; new='self.receive, keep, keep'; expected='payload(*old(self)' ;;
        victim) file=machine; old='return Some(i);'; new='return None;'; expected='!#[trigger] unread(*self, i, now, stall)' ;;
        youngest) file=machine; old='let i = self.order[at] as usize;'; new='let i = self.order[self.order.len() - 1 - at] as usize;'; diagnostic='invariant not satisfied'; expected='!unread(*self, #[trigger] self.order@[k]' ;;
        stalled) file=machine; old='&& now - self.live[i].read >= stall'; new='&& now - self.live[i].read <= stall'; diagnostic='precondition not satisfied'; expected='first_in_order(*self' ;;
        lone) file=machine; old='if j != i && !self.live[j].ends.remote'; new='if !self.live[j].ends.remote'; expected='r == holds_back(*self' ;;
        waiter) file=machine; old='if !self.live[i].ends.remote && self.live[i].receive.free != 0 {'; new='if !self.live[i].ends.remote {'; diagnostic='invariant not satisfied'; expected='restarted(*old(self)' ;;
        credit) file=machine; old='self.receive.held != MIB || self.live[i]'; new='self.live[i]'; diagnostic='invariant not satisfied before loop'; expected='self.receive.held == MIB' ;;
        underflow) file=machine; old='self.controls -= 1'; new='self.controls -= 2'; diagnostic='possible arithmetic underflow/overflow'; expected='self.controls -= 2' ;;
    esac
    cp crates/ritsu-http-proto/src/h2/streams/{limits,rules,machine,input}.rs "$tmp/streams/src/h2/streams/"
    python3 scripts/mutate.py "crates/ritsu-http-proto/src/h2/streams/$file.rs" \
        "$tmp/streams/src/h2/streams/$file.rs" "$old" "$new"
    # Check the module containing the mutation, not all unrelated histories.
    scope=(--verify-only-module "$file")
    if [[ $file == machine ]]; then scope=(--verify-root); fi
    if "$verus" "$tmp/streams/proofs/h2_streams.rs" "${scope[@]}" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$diagnostic" "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 production rule: $rule"
done

for rule in no_padding double_release stale withhold lost_credit; do
    if "$verus" crates/ritsu-http-proto/proofs/h2_streams.rs --cfg "h2_$rule" \
        --verify-root --verify-function "$rule" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       { [[ $rule == lost_credit ]] && ! grep -Fq 'assert(next == 0);' "$tmp/log"; }; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 stream control: $rule"
done
