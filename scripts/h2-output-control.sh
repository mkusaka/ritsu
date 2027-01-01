#!/usr/bin/env bash
# Each substitution changes one production rule, never the contract.
set -euo pipefail
cd "$(dirname "$0")/.."
root=${1:-crates/ritsu-http/proofs/h2_output.rs}
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/h2-output.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
ln -s "$PWD/crates/ritsu-http-proto" "$tmp/ritsu-http-proto"
work=$tmp/driver
mkdir -p "$work/proofs/support" "$work/src/h2"
cp "$root" "$work/proofs/"
cp "$(dirname "$root")"/support/{h2_routes,h2_consumer,h2_outcomes}.rs "$work/proofs/support/"
src=crates/ritsu-http/src/h2
cp "$src"/{output,locked,slot,ledger,credit,settlement,routes,request_pages}.rs "$work/src/h2/"
reject() {
    local copy=$work/src/h2/$1.rs
    local routine=()
    if [[ -n ${6:-} ]]; then routine=(--verify-function "$6"); fi
    python3 scripts/mutate.py "$src/$1.rs" "$copy" "$2" "$3"
    if "$verus" "$work/proofs/h2_output.rs" --verify-only-module "$1" ${routine[@]+"${routine[@]}"} --triggers-mode silent >"$tmp/log" 2>&1 ||
       ! grep -Fq "${5:-postcondition not satisfied}" "$tmp/log" ||
       ! grep -Fq "$4" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$src/$1.rs" "$copy"
    if [[ -n ${6:-} ]]; then grep -F -e 'postcondition not satisfied' -e "$4" "$tmp/log"; fi
    echo "Rejected HTTP/2 output rule: $3"
}
reject request_pages 'tail.extend_from_slice(&rest[..n]);' 'tail.extend_from_slice(&rest[..0]);' 'p.0@ =~= before.last().0@' 'assertion failed' push
reject request_pages '                pages.clear();' '                let _ = pages.len();' 'r.is_err() ==> final(pages)@.len() == 0' '' push
reject request_pages 'page[*offset..*offset + n]' 'page[..n]' 'dst@.take(n as int)' 'assertion failed' read
reject request_pages '*through += n as u32;' '*through += 0;' '0 <= n <= old(dst)@.len()' '' read
reject request_pages 'if eof { Some(0) } else { None }' 'None' 'r.is_none() ==' '' read
reject request_pages 'if lost || matches!(slot, Slot::Closed)' 'if lost' 'r.is_err() ==' '' readable
reject request_pages 'let lost = !eof || pages.len() != 0;' 'let lost = !eof;' 'lost == (!eof' '' discard
reject request_pages '|| now >= expires ||' '|| now > expires ||' 'r == (now >= expires' '' retire
for rule in count_cleanup replace_reply; do
    expected='assert(result@.len() == 2);'
    if [[ $rule == replace_reply ]]; then expected='assert(result@[0] is ConnectionLost);'; fi
    if "$verus" "$work/proofs/h2_output.rs" --cfg "h2_$rule" --verify-only-module outcomes \
        --verify-function "$rule" --triggers-mode silent >"$tmp/log" 2>&1 ||
        ! grep -Fq 'assertion failed' "$tmp/log" || ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 outcome assertion: $expected"
done
reject routes '*last = Some(s.stop());' 's.stop(); *last = Some(0);' '*final(last) == Some(streams::dispatched' '' stop
reject routes 'if !*closed {' 'if true {' '*final(last) == *old(last)' '' stop
reject routes 'Age::Noticed(due) if ack || now >= due' 'Age::Noticed(due) if ack' 'match *old(age)' '' retire
reject routes 'Age::Young(due) if !*closed && now >= due' 'Age::Young(due) if !*closed && now > due' 'match *old(age)' '' retire
reject routes 'now.saturating_add(ROUND_TRIP)' 'now.saturating_add(ROUND_TRIP + 1)' 'match *old(age)' '' retire
reject routes '*age = Age::Cut;' '*age = Age::Noticed(due);' 'match *old(age)' '' retire
reject routes 'Age::Young(due) if !closed => due,' 'Age::Young(due) => due,' 'r == match age' '' age_due
reject routes 'Some(t) if now >= t' 'Some(t) if now > t' 'r == (abort ||' '' expired
reject routes 'return First::GoAway(id);' 'return First::GoAway(0);' 'r == First::GoAway' '' first
reject routes 'q.pop_front()' 'q.pop_back()' 'r == Some(old(q)@[0])' '' dequeue
reject routes '*alt = false;' '*alt = true;' 'r == First::<T>::Data' '' first
reject routes 'return Some(i);' 'return Some(0);' 'key_id(live@[i.unwrap() as int].key) == id' '' find
reject routes 'live[i].command = cmd;' 'live[0].command = cmd;' 'final(live)@ == old(live)@.update' '' written
reject routes 'live[i].key == key' 'live[i].key.id() == key.id()' 'live@[r.unwrap() as int].key == key' '' keyed
reject routes 'live.push_back(row);' 'live.push_front(row);' 'old(live)@.push(row)' '' admit
reject routes 'live.remove(i)' 'live.remove(0)' 'old(live)@[i as int]' '' retire_row
reject routes 'pending && live[i].receipt.is_none()' 'pending' 'r == Some(old(live)@[j])' '' reset_row
reject routes 'live.pop_front()' 'live.pop_back()' 'Some(old(live)@[0])' '' exit
reject routes 'exit(live)' 'if live.len() == 1 { None } else { exit(live) }' 'ensures live@.len() == 0' 'loop invariant not satisfied' teardown
reject routes '        finished: false,' '        finished: true,' 'finished: false, offset: 0' '' open
reject routes 'row.child = None;' 'row.child = None; row.receipt = None;' '*final(row) == (Row { child: None' '' joined
reject routes '    row.child.is_none() && returned' '    row.child.is_none()' 'r == (row.child.is_none() && returned)' '' done
reject routes 'row.expires, returned, row.finished);' 'row.expires, returned, true);' 'r.close == ' '' collect
reject routes 'fallback: !close && returned' 'fallback: !close' 'r.fallback == ' '' collect
reject routes '&& row.receipt.is_none()' '&& true' 'r.load == ' '' collect
reject routes '&& !row.finished,' '&& true,' 'r.load == ' '' collect
reject routes 'row.finished = true;' 'row.finished = false;' 'receipt: None, finished: true' '' claim
reject routes 'if refused { Error::Refused } else { error }' 'if refused { Error::Refused } else { Error::Cancel }' 'final(q)@ == old(q)@.push(Action::Reset' '' cancel
reject routes 'locked::take_covered(&mut row.receipt, flushed)' 'locked::take_covered(&mut row.receipt, u64::MAX)' 'old(row).receipt.unwrap() <= flushed' '' claim
reject slot 'Self::Closed => Err(())' 'Self::Closed => Ok(true)' 'r == Ok(true)' '' receipt
reject locked 'if n <= flushed' 'if n.saturating_sub(1) <= flushed' 'r == (old(end).is_some()' '' take_covered
reject locked 'std::mem::swap(&mut q[0], &mut next);' 'if next.is_none() { std::mem::swap(&mut q[0], &mut next); }' 'waiting(*old(q), *old(s)) == one(r)' '' dequeue
reject locked 'Ok(false) => Ok(Some(mail))' 'Ok(false) => Ok(None)' 'r == Ok(None)' '' finish
reject output 'n += b.cmd.data().len();' 'n += b.end - b.pos;' 'ensures n <= 32768' '' held
reject locked 'active + length(&q[0])' 'length(&q[0])' 'ensures r == (active +' '' room
reject locked '*active = held + length(&next);' '*active = length(&next);' '*final(active) == held +' '' activate
reject output '9 + data.len() as u64' '8 + data.len() as u64' '*final(selected) == *old(selected) + 9 + data.len()'
reject output 'pending(c, p) == 0' 'pending(c, p) <= 1' 'ok == (remaining(*c,*p).len() == 0)'
reject output 'p.first.is_none() && p.second.is_none() && pending(c, p) <= limit' 'pending(c, p) <= limit' 'ok == (empty(*p)' '' gather
reject output 'if c.pending().is_empty()' 'if !c.pending().is_empty()' 'reserved output' 'precondition not satisfied'
reject output 'if end { 1 } else { 0 }' 'if end { 0 } else { 1 }' 'a.head@ == header' '' data
reject output 'p.first = Some(part);' 'p.first = None;' 'assert(tail(p.first)' 'assertion failed' data
reject output 'a.pos += n - h;' 'if a.pos + n - h == a.end { a.pos += n - h; }' 'assert(tail(*part)' 'assertion failed' advance
reject output 'c.advance(header)' 'c.advance(0)' 'assert(remaining(*c,*p)' 'assertion failed' attempt
reject output '[prefix, h1, a, h2, b]' '[prefix, h1, b, h2, a]' 'assert(accepted(*io)' 'assertion failed' attempt
reject output 'a.sent += h;' 'a.sent = 9;' 'assert(tail(*part)' 'assertion failed' advance
reject output 'done.second = advance(&mut p.second, n - header - first);' 'done.second = advance(&mut p.second, n - header - first); if first > 0 && n - header == first { if let Some(b) = p.second.as_mut() { b.sent = 9; } }' 'assert(remaining(*c,*p)' 'assertion failed' attempt
reject output 'if a.pos == a.end' 'if a.pos + 1 >= a.end' 'assert(transfer(*old(part)' 'assertion failed' advance
reject output 'if a.end == n' 'if a.end <= n' 'r.unwrap().1 ==' '' finish
# Use the batch end when the next command is a 256-byte DATA frame.
reject credit 'complete(cmd, pos, receipt, end, *selected);' 'complete(cmd, pos, receipt, end, selected.saturating_add(265));' '*final(receipt) ==' '' select
reject credit '*receipt = Some(selected);' '*receipt = None;' '*final(receipt) ==' '' complete
reject credit '*cmd = None;' 'let _ = cmd;' 'final(cmd).is_none()' '' complete
reject output '*flushed = selected - pending as u64;' '*flushed = selected;' '*final(flushed) == covered'
reject locked 'if n <= flushed' 'if n >= flushed' 'r == (old(end).is_some()'
reject locked '*end = None;' '*end = Some(n);' '*final(end) == if r'
reject locked 'q[index] = Some(cmd);' 'q[0] = Some(cmd);' 'waiting(*final(q), *final(s)) == waiting'
reject locked 'let mut next = q[1].take();' 'let mut next = None;' 'packed(*final(q))'
reject slot 'Self::Flushed => Ok(true)' 'Self::Flushed | Self::Sending => Ok(true)' 'r == Ok(true)'
reject slot 'Self::Flushed => Ok(true)' 'Self::Flushed => Ok(false)' 'r == Ok(true)'
reject slot 'let mut old = Self::Closed;' 'let mut old = Self::Empty;' '*final(self) == Self::Closed'
reject slot 'if matches!(self, Self::Sending)' 'if !matches!(self, Self::Empty)' '*final(self) == if *old(self)'
reject ledger 'if total <= limit' 'if total < limit' 'r.is_some() == (used + n <= limit)'
reject ledger 'server.release(n);' 'server.release(0);' 'transaction(*old(server)'
reject ledger '16 * MIB' '17 * MIB' 'transaction(*old(used)'
reject ledger 'shrink(server, used, queued, &mut amount, 0);' 'amount.n = 0;' 'transaction(*old(server)'
reject ledger 'return Err(Full::Output);' 'return Err(Full::Memory);' 'Err(Full::Memory) => charges'
reject ledger 'queued.release(delta);' 'queued.release(0);' 'refunds(*final(queued))'
reject ledger 'amount.n = n;' 'amount.n = 0;' 'final(amount).n == n'
reject ledger 'pages.pop_front()?;' 'pages.pop_front()?; let _ = pages.pop_front();' 'let (page,charge,start,wait) = r.unwrap()'
reject ledger '!eof && pages.len() == 1' 'pages.len() == 1' 'let (page,charge,start,wait) = r.unwrap()'
reject ledger 'input[remaining..*end]' 'input[..n]' 'final(header)@.take(n as int)' '' split_header
reject ledger 'pages.push_back((replacement, charge));' 'pages.push_front((replacement, charge));' 'final(pages)@.drop_last()'
reject credit 'if !headers || end {' 'if !headers {' 'r.is_some() ==> ({'
reject credit 's.commit(key, if headers { 0 } else { n as u32 }, end)' 's.commit(key, 0, end)' 'streams::debit(' 'precondition not satisfied'
reject credit 'let id = key.id();' 'let _ = s.commit(key, 0, true); let id = key.id();' 'r.is_some() ==> ({'
reject credit '*pos += n;' '*pos += 0;' 'r.is_some() ==> ({'
reject credit 'if n == 0 {' 'if n <= 1 {' 'if sent {'
reject credit 'send(c, selected, 8, 0, stream, &increment);' 'send(c, selected, 8, 0, 0, &increment);' 'if sent {'
reject credit 's.writable(key) as usize' '0usize' 'streams::selection(' 'precondition not satisfied'
reject credit 'if (gather && !done)' 'if false' 'r.is_some() ==> ({'
