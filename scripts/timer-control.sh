#!/usr/bin/env bash
# Break one production rule at a time without changing its contract.
set -euo pipefail
cd "$(dirname "$0")/.."
root=${1:-crates/ritsu-core-proto/proofs/timers.rs}
verus=${VERUS:-.tools/verus-x86-linux/verus}
work=$(mktemp -d .tools/timers.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
tmp=$work/ritsu-core-proto
mkdir -p "$tmp/proofs/support" "$tmp/src/sys" "$work/ritsu/src/core/task" "$work/verus-memory/proofs/support"
cp crates/verus-memory/proofs/support/std_specs.rs "$work/verus-memory/proofs/support/"
cp crates/ritsu-core-proto/proofs/support/requests.rs "$tmp/proofs/support/"
cp crates/ritsu/src/core/task/requests.rs "$work/ritsu/src/core/task/"
cp "$root" "$tmp/proofs/"
src=crates/ritsu/src/core
cp -R "$src/timers" "$src/time" "$work/ritsu/src/core/"
cp -R crates/ritsu-core-proto/src/sys/alarm "$tmp/src/sys/"
reject() {
    local copy=$work/${source_file#crates/}
    python3 scripts/mutate.py "$source_file" "$copy" "$1" "$2"
    if "$verus" "$tmp/proofs/timers.rs" "${@:5}" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'verification results::' "$tmp/log" ||
       ! grep -Fq "${4:-postcondition not satisfied}" "$tmp/log" ||
       ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source_file" "$copy"
    echo "Rejected timer rule: $2 (${4:-postcondition not satisfied}: $3)"
}
source_file=$src/task/requests.rs
only=(--verify-only-module delivery::requests --verify-function)
invoke=$'#[cfg(verus_only)]\n        proof_with! { Tracked(log) }\n        request(waker);'
receipt='final(log).calls == old(log).calls.push(waker)'
reject "$invoke" 'let _dropped = waker;' "$receipt" 'postcondition not satisfied' "${only[@]}" '*call'
send=${invoke/request(waker)/call(waker)}
reject "$send" 'let _omitted = waker;' 'log.calls + pending.remaining()' 'invariant not satisfied' "${only[@]}" '*deliver'
reject "${send/call(waker)/call(single)}" 'let _omitted = single;' 'final(log).calls == old(log).calls + old(batch)@' \
    'postcondition not satisfied' "${only[@]}" '*deliver'
reject "${invoke/request(waker)/call(next)}" 'let _lost = next;' 'log.calls + wakers@' 'invariant not satisfied' "${only[@]}" '*deferred'
# Only the duplicate mutant needs Clone. No facts about its result are needed.
echo 'verus! { pub assume_specification[<Waker as Clone>::clone](_w: &Waker) -> Waker; }' >> "$tmp/proofs/support/requests.rs"
reject 'request(waker);' "request(waker.clone()); $invoke" "$receipt" 'postcondition not satisfied' "${only[@]}" '*call'
cp crates/ritsu-core-proto/proofs/support/requests.rs "$tmp/proofs/support/"
# Preserve the count but exchange adjacent targets.
reject "$send" "if let Some(other) = pending.next() { ${send/call(waker)/call(other)} } $send" \
    'log.calls + pending.remaining()' 'invariant not satisfied' "${only[@]}" '*deliver'
source_file=$src/timers/detach.rs
reject 'waiting.fire(now, batch, p)' 'let one = waiting.fire(now, batch, p);
    #[cfg(verus_only)]
    proof_with! { Tracked(log) }
    super::delivery::requests::deliver(batch);
    one' 'final(log).calls == old(log).calls' 'postcondition not satisfied' --verify-only-module detach --verify-function '*detach'
source_file=$src/timers/queue.rs
reject 'entry.key().0 > now' 'entry.key().0 >= now' 'None => final(map)@'
reject 'batch.push(waker);' 'let _ = waker;' 'prefix(old(self).timers@' 'invariant not satisfied'
reject 'first == key' 'first.0 == key.0' 'out.1 == minimum'
reject 'self.last += 1;' 'self.last += 0;' 'final(self).last == old(self).last + 1'
reject 'std::mem::swap(slot, new);' 'let _ = slot;' 'final(self).timers@ == old(self).timers@.insert(key'
reject 'self.timers.remove(&key)' 'self.timers.remove(&(key.0, 0))' 'old(self).timers@.dom().remove(key)' 'assertion failed'
reject 'self.one.take()' 'None' 'final(self).one.is_none()'
reject 'publish(p, Some(k.0));' 'publish(p, None);' 'final(p).published(old(p), final(self).timers@)'
reject 'Some(same(present))' 'Some(true)' 'same.ensures'
source_file=$src/timers/deadline.rs
only=(--verify-only-module deadline --verify-function)
# Restore the old comparison on the two-store witness (A at 2, B at 1).
reject 'if !first {' 'let due = 2u128;
    let sample = super::deadline::first(0, &[Store { sample: 2, unused: () }, Store { sample: 1, unused: () }]);
    let retry = match sample { Some(at) => at >= due, None => true };
    if !first || !retry {' 'first ==> exists|role' 'postcondition not satisfied' "${only[@]}" '*hasten'
# Reuse a previous empty answer instead of scanning after taking the role.
reject 'let mut first = NEVER;' 'if !stores.is_empty() { return None; } let mut first = NEVER;' \
    'out.is_some() && out.unwrap() <= begin' 'postcondition not satisfied' "${only[@]}" '*first'
reject 'if role == current {' 'if role != current {' 'first ==> exists|role' 'postcondition not satisfied' "${only[@]}" '*hasten'
reject 'if first != p.read()' 'if first == p.read()' 'final(p).value() == offset'
reject 'first.min(stores[i].read_first())' 'first.max(stores[i].read_first())' 'first <= #[trigger]' 'invariant not satisfied'
reject 'first <= after_begin' 'first < after_begin' 'out == (first <= offset'
reject 'nanos.min((NEVER - 1)' 'nanos.min(NEVER' 'out == offset(begin, time)'
source_file=crates/ritsu-core-proto/src/sys/alarm/arm.rs
reject 'now < at && at <= due' 'now < at' 'final(current).unwrap() <= due'
reject 'now < at && at <= due' 'now <= at && at <= due' 'final(current).unwrap() == if due'
reject 'now + DAY' 'due' 'final(current).unwrap() == if due'
reject 'Duration::from_nanos(1)' 'Duration::from_nanos(0)' 'set.ensures'
source_file=$src/time/range.rs
reject 'None => far_future(begin)' 'None => begin' 'out == if begin + after'
reject 'last = due;' 'last = begin;' 'last == begin + low' 'invariant not satisfied'
