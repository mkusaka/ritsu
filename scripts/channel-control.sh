#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/channel.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

cp -R crates/ritsu/{proofs,src} "$tmp/"

# Exercise the production panic ledger.
mkdir -p "$tmp/join"
sed -e 's|include!("shared/cleanup.rs")|include!("join_steps.rs")|' \
    -e 's|include!("../|include!("'"$PWD"'/crates/ritsu/proofs/../|g' \
    crates/ritsu/proofs/panic_payload.rs >"$tmp/join/panic_payload.rs"
sed -e 's|../../src/runtime/cleanup_steps.rs|cleanup_steps.rs|' \
    -e 's|include!("../../|include!("'"$PWD"'/crates/ritsu/|g' \
    crates/ritsu/proofs/shared/cleanup.rs >"$tmp/join/join_steps.rs"
panic_control() {
    local change=$1 expected=$2
    sed "$change" crates/ritsu/src/runtime/cleanup_steps.rs >"$tmp/join/cleanup_steps.rs"
    if "$verus" "$tmp/join/panic_payload.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken panic payload transfer."
}
panic_control 's/self.later = Some(payload);/self.reported = Some(payload);/' 'final($s).reported==if prior'
panic_control 's/self.reported.take()/self.later.take()/' 'out==old($u).reported'
panic_control 's/std::mem::swap(items, \&mut ready);/let _ = items;/' 'out@==old($a)@,final($a)@.len()==0'

# Rebuild the return handshake around a mutated production macro.
mkdir -p "$tmp/wake/proofs" "$tmp/wake/src/runtime"
sed 's|include!("returns.rs")|include!("'"$PWD"'/crates/ritsu/proofs/returns.rs")|' \
    crates/ritsu/proofs/return_handshake.rs >"$tmp/wake/proofs/return_handshake.rs"
sed '/parked_full.swap(true/{n;s/$drain;//;}' crates/ritsu/src/runtime/return_handshake.rs \
    >"$tmp/wake/src/runtime/return_handshake.rs"
if "$verus" "$tmp/wake/proofs/return_handshake.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq '!scan ==> final(inbox)@.stage==Stage::Full' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a full worker that parks without a drain after registration.'

# Both direct operations must honor existing reservations even when
# the underlying deque has a free slot or an available payload.
for operation in direct_send direct_receive; do
    case $operation in
        direct_send) change='s/let free=unreserved(limit-used,reserved);/let free=limit-used;/' ;;
        direct_receive) change='s/let free=unreserved(used,reserved);/let free=used;/' ;;
    esac
    sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
        -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' -e "$change" \
        crates/ritsu/proofs/fair_payload.rs >"$tmp/fair_payload.rs"
    if "$verus" "$tmp/fair_payload.rs" --verify-only-module transaction \
        --verify-function "*$operation*" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq 'overdue.len()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $operation stealing a reserved unit."
done

# A resumed listener must never pay again for the same registration.
sed 's/\*first = false;/\*first = true;/' crates/ritsu/src/channel/retry_charge.rs >"$tmp/retry_charge.rs"
printf '%s\n' 'mod retry_charge;' 'fn main() {}' >"$tmp/listener_debit.rs"
if "$verus" "$tmp/listener_debit.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq '!*final(first)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected charging a resumed listener as an immediate retry.'

# Neither destructor may unwind through the other operand's drop glue.
sed 's/(listener.take(), None)/(listener.take(), input.take())/' \
    crates/ritsu/src/channel/wait_input.rs >"$tmp/wait_input.rs"
printf '%s\n' 'mod wait_input;' 'fn main() {}' >"$tmp/wait_retirement.rs"
if "$verus" "$tmp/wait_retirement.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'wait_input.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected releasing a private input in its listener retirement step.'

# The last unit reserved for an older waiter must not go to a younger one.
sed 's/^    available > older$/    available >= older/' \
    crates/ritsu/src/channel/fair/reservation.rs >"$tmp/reservation.rs"
printf '%s\n' 'mod reservation;' 'fn main() {}' >"$tmp/fair_capacity.rs"
if "$verus" "$tmp/fair_capacity.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'reservation.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a retry taking an earlier reservation.'

# Two callbacks from the same commit belong to different ticket maps.
sed 's/^    (sent, received)$/    (received, sent)/' \
    crates/ritsu/src/channel/wake_pair.rs >"$tmp/wake_pair.rs"
printf '%s\n' 'mod wake_pair;' 'fn main() {}' >"$tmp/wake_order.rs"
if "$verus" "$tmp/wake_order.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'wake_pair.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected sending writer and reader results to the opposite owner.'

# recv_many: break the production loop and the first-pop writer test.
mkdir "$tmp/many"
printf '%s\n' '#![feature(proc_macro_hygiene)]' 'mod batch;' 'fn main() {}' >"$tmp/many/check.rs"
reject_many() {
    python3 scripts/mutate.py "crates/ritsu/src/$1.rs" "$tmp/many/batch.rs" "$2" "$3"
    if "$verus" "$tmp/many/check.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq "error: $4" "$tmp/log" || ! grep -Fq "$5" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected recv_many: $6."
}
reject_many channel/many/batch 'free.min' '(if free < queue.len() { free + 1 } else { free }).min' \
    'postcondition not satisfied' 'count <= free + 1' 'taking one reserved value'
reject_many channel/many/batch pop_front pop_back \
    'assertion failed' 'assert(out@ =~=' 'taking the newest value'
reject_many channel/many/batch 'out.push(first);' '' \
    'invariant not satisfied before loop' 'out@ == old(out)@.push(first)' 'counting a missing append'
reject_many channel/many/batch '1 + moved' 0 \
    'postcondition not satisfied' '1 <= count <= limit' 'returning zero after a pop'
for rule in true false; do
    reject_many writer_steps 'before == limit' "$rule" \
        'postcondition not satisfied' 'out == (before == limit)' "start_writer always $rule"
done

# A second dequeue while the queue is already writable must not
# start a competing writer chain, even if existing coverage is enough.
sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
    -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' \
    -e 's/if !writer || start_writer(used,limit) {/if !writer || used>0 {/' \
    crates/ritsu/proofs/fair_channel.rs >"$tmp/duplicate_writer.rs"
if "$verus" "$tmp/duplicate_writer.rs" --verify-root --verify-function supply >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'claim_if(old(waiting)@,final(waiting)@,out,!writer || used==limit)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected starting another writer chain while already writable.'

# The enqueue still happens. Drop just the proof's slot transfer to
# check that ticket and balance evidence alone cannot justify the send.
sed 's/rights.tracked_push(item);//' \
    crates/ritsu/proofs/shared/fair_slots.rs >"$tmp/missing_right.rs"
sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
    -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' \
    -e 's|^include!(.*shared/fair_slots.rs");$|include!("missing_right.rs");|' \
    crates/ritsu/proofs/fair_payload.rs >"$tmp/unowned_fifo.rs"
if "$verus" "$tmp/unowned_fifo.rs" --verify-only-module transaction \
    --verify-function "*owned_push*" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'missing_right.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected accepting a FIFO payload without transferring its permission.'

# Both callbacks are still invoked. The observer books cannot be exchanged.
sed 's/wake_pair::deliver(one,two,action)/wake_pair::deliver(two,one,action)/' \
    crates/ritsu/proofs/shared/fair_observers.rs >"$tmp/swapped_callbacks.rs"
sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
    -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' \
    -e 's|^include!(.*shared/fair_observers.rs");$|include!("swapped_callbacks.rs");|' \
    crates/ritsu/proofs/fair_payload.rs >"$tmp/wrong_book.rs"
if "$verus" "$tmp/wrong_book.rs" --verify-only-module transaction \
    --verify-function "*transmit*" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'swapped_callbacks.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected dispatching each callback with the opposite observer book.'

# The actual watch decision cannot accept a stale expected revision.
sed 's/seen != revision/seen == revision/' crates/ritsu/src/channel/fanout/update.rs >"$tmp/watch_update.rs"
printf 'include!("%s/crates/ritsu/proofs/versioned.rs");\nmod watch_update;\n' "$PWD" >"$tmp/watch_publish.rs"
if "$verus" "$tmp/watch_publish.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'watch_update.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a stale watch revision in the shared publication decision.'

# Exhaustion defers a ready pipe operation, but must not replace a
# genuine wait with a self-wake loop while there is no readable data.
mkdir -p "$tmp/src/channel"
cp crates/ritsu/proofs/pipe.rs "$tmp/proofs/"
for change in 's/if exhausted {/if false {/' 's/room == 0 {/room == 0 \&\& !exhausted {/'; do
    sed "$change" crates/ritsu/src/channel/pipe_steps.rs >"$tmp/src/channel/pipe_steps.rs"
    if "$verus" "$tmp/proofs/pipe.rs" --verify-root --verify-function prefix >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq 'match step' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected pipe quota mutation $change"
done

# The owned guard must take the box before forgetting the borrowed
# shell. Check both constructors and both returns to the same queue.
python3 - <<'PY'
import runpy
helpers = runpy.run_path("scripts/future-cuts.py")
body, compact = helpers["body"], helpers["compact"]
locks = helpers["source"]("crates/ritsu/src/sync/locks.rs")
debug = '#[cfg(feature = "runtime-debug")]'
for name, access, owned in (
    ("lock_owned", f"lock_at({debug} site,).await", "OwnedMutexGuard"),
    ("try_lock_owned", "try_lock()?", "OwnedMutexGuard"),
    ("read_owned", f"access(false,{debug} site,).await", "OwnedRwLockReadGuard"),
    ("try_read_owned", "try_access(false)?", "OwnedRwLockReadGuard"),
    ("write_owned", f"access(true,{debug} site,).await", "OwnedRwLockWriteGuard"),
    ("try_write_owned", "try_access(true)?", "OwnedRwLockWriteGuard"),
):
    acquire = f"let (value,_debug)=lock.{access}.into_value();"
    shell = f"{owned}{{lock,value,{debug} debug:_debug,}}"
    transfer = (acquire + f"Some({shell})" if name.startswith("try_") else
                f"{debug} let site=std::panic::Location::caller(); async move{{{acquire}{shell}}}")
    if body(locks, "fn " + name + "(") != compact("let lock=GuardOwner(Some(self));" + transfer):
        raise SystemExit(f"review ownership transfer in {name}")
for shell in ("impl<'a, T> MutexGuard<'a, T>", "impl<T> Share<'_, T>"):
    if body(body(locks, shell), "fn into_value(") != compact(f"""
        let value=lock_steps::withdraw(&mut self.value);
        {debug} let debug=std::mem::take(&mut self.debug);
        std::mem::forget(self);
        {debug} return (value,debug);
        #[cfg(not(feature = "runtime-debug"))] (value,())
    """):
        raise SystemExit(f"review ownership transfer in {shell}")
# The critical sections of RwLock are checked in scripts/observer-cuts.py.
for guard, write in (("OwnedRwLockReadGuard<T>", "false"), ("OwnedRwLockWriteGuard<T>", "true")):
    expect = f"{debug} self.debug.release(); self.lock.leave({write},&mut self.value);"
    if body(body(locks, "impl<T> Drop for " + guard), "fn drop(") != compact(expect):
        raise SystemExit(f"review guard return in {guard}")
future = body(locks, "impl<'a,T> Future for Lock<'a,T>")
fast = """
    if this.ticket.is_none()&&!crate::coop::exhausted(){
        if let Some(guard)=this.lock.try_lock_raw(){
            this.done=true;crate::coop::spend();
            #[cfg(feature="runtime-debug")]
            let guard=guard.observed(this.attempt.acquired(&this.lock.2));
            return Poll::Ready(guard);
        }
    }
    let result=this.contended(cx);
"""
if compact(fast) not in body(future, "fn poll("):
    raise SystemExit("review the mutex budget fast path")
decision = """
    let available=data.is_some()&&!*reserved;
    if this.ticket.is_none()&&available&&crate::coop::exhausted(){
        drop(state);
        crate::primitives::retire_committed(Some(next));
        return crate::coop::defer(cx);
    }
    let (value,old)=queue.poll_lock(data,reserved,&mut this.ticket,next);
    #[cfg(feature="runtime-debug")]
    if value.is_some(){this.lock.debug_owner(crate::runtime_debug::current_task());}
    drop(state);
"""
contended = body(locks, "fn contended(")
if compact(decision) not in contended or contended.count("crate::coop::spend();") != 2:
    raise SystemExit("review contended admission against metered_observe")
for guard in ("MutexGuard<'_, T>", "OwnedMutexGuard<T>"):
    destructor = body(locks, "impl<T> Drop for " + guard)
    if body(destructor, "fn drop(") != compact(f"{debug} self.debug.release(); self.lock.release(&mut self.value);"):
        raise SystemExit(f"review guard return in {guard}")
PY
sed -e "s|include!(\"mutex.rs\");|include!(\"$PWD/crates/ritsu/proofs/mutex.rs\");|" \
    -e 's/let mut owned=borrowed.take();/let mut owned=None::<Box<T>>;/' \
    crates/ritsu/proofs/lock_handles.rs >"$tmp/lock_handles.rs"
if "$verus" "$tmp/lock_handles.rs" --verify-root --verify-function boxed_owner_handoff >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'borrowed.is_none() && owned.is_some()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the box while converting a borrowed guard.'

# Once the publisher takes the old observer, the replacement is retired
# by the consumer. Reverse this order and replacement retires the old one.
mkdir -p "$tmp/handshake/src" "$tmp/handshake/proofs"
cp crates/verus-async/src/waiter.rs "$tmp/handshake/src/"
sed 's/(prior,callback.unwrap(),local)/(local,callback.unwrap(),prior)/' \
    crates/verus-async/proofs/registration.rs >"$tmp/handshake/proofs/registration.rs"
if "$verus" "$tmp/handshake/proofs/registration.rs" --verify-root --verify-function replacement_race >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures if claim_first' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected swapping the replaced observer with terminal cleanup.'

mkdir -p "$tmp/src/blocking"
cp crates/ritsu/proofs/elastic.rs "$tmp/proofs/"
for change in timeout_exit route backlog; do
    case "$change" in
        backlog) old='limit.saturating_sub(threads)'; new='limit'; expected='threads + out <= limit' ;;
        timeout_exit) old='    expired && empty'; new='    expired'; expected='out == (expired && empty)' ;;
        route) old='Class::File => file,'; new='Class::File => general,'; expected='class == Class::File ==> out == file' ;;
    esac
    python3 scripts/mutate.py crates/ritsu/src/blocking/elastic_steps.rs "$tmp/src/blocking/elastic_steps.rs" "$old" "$new"
    if "$verus" "$tmp/proofs/elastic.rs" --verify-only-module steps --verify-function "$change" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected changed elastic pool policy: $change"
done

# Swapping the final endpoint roles discards accepted producer payloads.
sed 's/^    if sending {/    if !sending {/' crates/ritsu/src/channel/group_drop.rs >"$tmp/group_drop.rs"
printf 'mod group_drop;\nfn main() {}\n' >"$tmp/close_role.rs"
if "$verus" "$tmp/close_role.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'kind == if sending' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected discarding the FIFO on final producer release.'

# Choosing the second empty slot still succeeds but violates first fit.
sed 's/if slots\[0\].is_none() {/if slots[0].is_none() \&\& slots[1].is_some() {/' \
    crates/ritsu/src/mailbox_steps.rs >"$tmp/skipped_slot.rs"
sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
    -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' \
    -e 's|path = ".*src/mailbox_steps.rs"|path = "skipped_slot.rs"|' \
    crates/ritsu/proofs/mailbox.rs >"$tmp/free_cell.rs"
if "$verus" "$tmp/free_cell.rs" --verify-only-module mailbox_steps --verify-function vacancy >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq '0 <= k < out.unwrap()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected skipping an earlier free mailbox slot.'

# The last priority serial is usable exactly once. Reaching the empty
# queue resets the counter but does not change the admission decision.
cp crates/ritsu/proofs/priority.rs "$tmp/proofs/"
priority_control() {
    local helper=$1 mutation=$2 contract=$3
    sed "$mutation" crates/ritsu/src/channel/priority_steps.rs >"$tmp/src/channel/priority_steps.rs"
    if "$verus" "$tmp/proofs/priority.rs" --verify-only-module priority_steps \
        --verify-function "$helper" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$contract" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
priority_control enqueue 's/\*closed = true;/\*closed = false;/' '*final(closed)==seal'
priority_control reset_after_extract 's/^    if empty {/    if !empty {/' '*final(next)==if empty'
echo 'Rejected leaving the final priority serial open and resetting a nonempty queue.'

# Preserve both retirements but erase the nested primary failure.
sed 's/(saved,Ghost(nested_fault),log,outer_log,peer)/(None,Ghost(nested_fault),log,outer_log,peer)/' \
    crates/ritsu/proofs/shared/fair_observers.rs >"$tmp/lost_nested.rs"
sed -e 's|include!("|include!("'"$PWD"'/crates/ritsu/proofs/|g' \
    -e 's|path = "../src/|path = "'"$PWD"'/crates/ritsu/src/|g' \
    -e 's|^include!(.*shared/fair_observers.rs");$|include!("lost_nested.rs");|' \
    crates/ritsu/proofs/fair_payload.rs >"$tmp/nested_callback.rs"
if "$verus" "$tmp/nested_callback.rs" --verify-only-module transaction \
    --verify-function "nested_sender_drop" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'lost_nested.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the nested failure after both sender payloads retired.'

# A live successor must be woken even when its predecessor is dropping.
sed 's/^        Some(w) => Some(Action::Wake(w)),/        Some(w) => Some(Action::Retire(w)),/' \
    crates/ritsu/src/channel/withdrawal.rs >"$tmp/withdrawal.rs"
printf 'mod withdrawal;\nfn main() {}\n' >"$tmp/lost_handoff.rs"
if "$verus" "$tmp/lost_handoff.rs" --verify-only-module withdrawal \
    --verify-function plan >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.1 == match forward' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected retiring the successor instead of waking it.'

# A rejected actor message cannot authorize a reply receiver.
sed 's/^        Err((message, _)) => Err(message),/        Err((_, _)) => Ok(receipt),/' \
    crates/ritsu/src/channel/actor_steps.rs >"$tmp/actor_steps.rs"
printf 'mod actor_steps;\nfn main() {}\n' >"$tmp/actor_receipt.rs"
if "$verus" "$tmp/actor_receipt.rs" --verify-only-module actor_steps \
    --verify-function admitted >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'actor_steps.rs' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected releasing the reply receiver after failed admission.'
