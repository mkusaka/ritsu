#!/usr/bin/env bash
# Break one production rule at a time without changing its contract.
set -euo pipefail
cd "$(dirname "$0")/.."
root=${1:-crates/ritsu-core-proto/proofs/timers.rs}
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/timers.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/proofs" "$tmp/src/timers"
cp "$root" "$tmp/proofs/"
source_file=crates/ritsu-core-proto/src/timers/queue.rs
reject() {
    local copy=$tmp/${source_file#*/ritsu-core-proto/}
    python3 scripts/mutate.py "$source_file" "$copy" "$1" "$2"
    if "$verus" "$tmp/proofs/timers.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq "${4:-postcondition not satisfied}" "$tmp/log" ||
       ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source_file" "$copy"
    echo "Rejected timer rule: $2"
}
reject 'entry.key().0 > now' 'entry.key().0 >= now' 'None => final(map)@'
reject 'batch.push(waker);' 'let _ = waker;' 'prefix(old(self).timers@' 'invariant not satisfied'
reject 'first == key' 'first.0 == key.0' 'out.1 == minimum'
reject 'self.last += 1;' 'self.last += 0;' 'final(self).last == old(self).last + 1'
reject 'std::mem::swap(slot, new);' 'let _ = slot;' 'final(self).timers@ == old(self).timers@.insert(key'
reject 'self.timers.remove(&key)' 'self.timers.remove(&(key.0, 0))' 'old(self).timers@.dom().remove(key)' 'assertion failed'
reject 'self.one.take()' 'None' 'final(self).one.is_none()'
reject 'publish(Some(k.0));' 'publish(None);' 'published(final(self).timers@, publish)'
