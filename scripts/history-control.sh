#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/history.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/ritsu"
cp -R crates/ritsu/{proofs,src} "$tmp/ritsu/"
for dep in verus-async verus-memory ritsu-core-proto; do
    ln -s "$PWD/crates/$dep" "$tmp/$dep"
done
reject() {
    local root=$1 file=$2 module=$3 routine=$4 old=$5 new=$6 clause=$7
    local source=crates/ritsu/$file.rs copy=$tmp/ritsu/$file.rs
    python3 scripts/mutate.py "$source" "$copy" "$old" "$new"
    local scope=(--verify-root)
    if [[ $module != root ]]; then scope=(--verify-only-module "$module"); fi
    if "$verus" "$tmp/ritsu/proofs/$root.rs" "${scope[@]}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'error: ((postcondition|invariant) not satisfied|assertion failed)' "$tmp/log" || ! grep -Fq "$clause" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$copy"
    echo "Rejected $root::$routine: $new ($clause)"
}
reject fifo_requests src/channel_steps payload_transfer::channel_steps commit 'queue.len() >= limit' 'queue.len() > limit' 'final(queue)@.len() <= limit'
reject fifo_requests src/channel_steps payload_transfer::channel_steps commit 'queue.push_back(value);' 'queue.push_front(value);' 'old(queue)@.push(value)'
reject fifo_requests src/channel/fair/reservation reservation unreserved 'available.saturating_sub(reserved)' 'available' 'available <= reserved ==> out == 0'
reject fifo_requests src/primitives/wait_steps wait_steps detach 'std::mem::swap(map, &mut batch);' 'let _ = map;' 'final(map)@ == Map'
reject fifo_requests proofs/fifo_requests root notify_map 'request_one(w,Tracked(log));' 'let _ = w;' 'requested(initial@,q@,keys,start,log.calls)'
reject reply_history src/channel/oneshot_steps steps complete 'let result = publish(slot, value);' 'let result = Err(value);' 'Slot::Empty => *final(slot)'
reject reply_history src/channel/oneshot_steps steps complete '(result, claim(waiting))' '(result, None)' 'out.1 == *old(waiting)'
reject reply_history src/channel/oneshot_steps steps retire '(old, claim(waiting))' '(Slot::Closed, claim(waiting))' 'out == (*old(slot), *old(waiting))'
reject reply_history src/channel/oneshot_steps steps poll_once 'let result = take(slot);' 'let result = Err(TryTakeError::Empty);' '*final(slot) == Slot::<T>::Closed'
reject handoff_history src/primitives/mutex_steps mutex_steps cancel_lock 'if transfer {' 'if false {' 'if old(ticket).is_none()'
reject handoff_history src/primitives/mutex_steps mutex_steps take_unreserved 'if reserved {' 'if false {' 'if reserved {out.is_none()'
reject handoff_history src/primitives/wait_steps wait_steps first 'iter.next().copied()' 'iter.next(); iter.next().copied()' 'match out'
reject rwlock src/sync/share_steps share_steps admit 'if fits(write, *readers, *writer) {' 'if false {' 'implies !room(old(queue)@[j].0'
reject rwlock src/sync/share_steps share_steps cancel_share 'return_share(write, readers, writer);' 'let _ = write;' 'cancelled(old(queue)@'
reject rwlock proofs/rwlock root settle 'woken.push(observer);' 'woken.insert(0,observer);' 'batch(start.queue@,l.queue@,keys,woken@)'
