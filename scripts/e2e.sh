#!/usr/bin/env bash
# Require the intended failed transfer precondition, never a compilation error.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
model=crates/ritsu/proofs/e2e.rs
"$verus" "$model"
mkdir -p .tools
tmp=$(mktemp -d .tools/e2e.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/crates/ritsu/proofs"
for proof in permits.rs ticket_handoff.rs ticket_route.rs; do
    ln -s "$PWD/crates/ritsu/proofs/$proof" "$tmp/crates/ritsu/proofs/$proof"
done
for dir in crates/ritsu/src crates/verus-async crates/verus-memory; do
    ln -s "$PWD/$dir" "$tmp/$dir"
done
sed '/Timing::InPoll | Timing::Parked => {/{n;/let _ = register/d;}' "$model" > "$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Lost registration was accepted" >&2
    exit 1
fi
if ! grep -q 'precondition not satisfied' "$tmp/log" || ! grep -q 'deliver(&mut waiter' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: missing registration prevents wake delivery.'

# Mutate the actual runtime step in a private copy. The shared production
# source is never modified, even when checks run concurrently.
steps=crates/ritsu/src/dispatch_steps.rs
sed 's/\*slot = Some(job);/*slot = None;/' "$steps" >"$tmp/crates/ritsu/proofs/broken_steps.rs"
sed 's|../src/dispatch_steps.rs|broken_steps.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Lost pending job was accepted" >&2
    exit 1
fi
if ! grep -q 'postcondition not satisfied' "$tmp/log" || ! grep -Fq "*final(slot) == Some(job)" "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: omitting slot restoration loses a pending job.'

# Releasing a quarantined slot permits reuse before a delayed wake arrives.
sed 's/if !waiting {/if true {/' crates/ritsu/src/ticket_owner.rs >"$tmp/crates/ritsu/proofs/broken_owner.rs"
sed 's|../src/ticket_owner.rs|broken_owner.rs|' crates/ritsu/proofs/ticket_handoff.rs >"$tmp/crates/ritsu/proofs/broken_handoff.rs"
if "$verus" "$tmp/crates/ritsu/proofs/broken_handoff.rs" >"$tmp/log" 2>&1; then
    echo "Early slot reuse was accepted" >&2
    exit 1
fi
if ! grep -q 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'fn finish_slot(' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: an outstanding ticket prevents immediate slot reuse.'

# A broken quota must fail the executable step, not a parser check.
sed 's/if remaining == 0/if remaining == 1/' crates/verus-async/src/budget.rs >"$tmp/quota.rs"
sed 's|../src/budget.rs|quota.rs|' crates/verus-async/proofs/budget.rs >"$tmp/budget.rs"
if "$verus" "$tmp/budget.rs" >"$tmp/log" 2>&1; then
    echo "Exhaustion was ignored" >&2
    exit 1
fi
grep -Eq 'postcondition not satisfied|underflow' "$tmp/log" || { cat "$tmp/log"; exit 1; }
echo 'Negative control passed: exhausted budget requires another turn.'

# Suppress a batch return without touching shared source or the Verus client.
sed 's/\*live -= count;/\*live -= 0;/' crates/ritsu/src/runtime/return_steps.rs > "$tmp/crates/ritsu/proofs/broken_returns.rs"
sed 's|../src/runtime/return_steps.rs|broken_returns.rs|' crates/ritsu/proofs/returns.rs > "$tmp/crates/ritsu/proofs/returns.rs"
if "$verus" "$tmp/crates/ritsu/proofs/returns.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final($l) + $k == *old($l)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: draining a batch must return its entire capacity.'

if "$verus" crates/ritsu/proofs/ticket_route.rs --verify-root --verify-function embedded_between --cfg pick_spare_control >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(chosen.is_none())' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected treating a spare signal as an embedded route.'

if "$verus" crates/ritsu/proofs/ticket_route.rs --verify-root --verify-function reach_pending --cfg skip_busy_control >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(occupied>0 || x as int/56!=cursor as int/8)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping a region with a pending ticket.'

if "$verus" crates/ritsu/proofs/ticket_reuse.rs --verify-root --verify-function after_retirement --cfg alias_reset_control >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(owners==1)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected resetting a ticket signal with a live alias.'

if "$verus" crates/ritsu/proofs/owner_exit.rs --verify-root --verify-function enrolled_exit --cfg forget_exit_control >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures out.0==r' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected replacing the owner result after event detachment.'

if "$verus" crates/ritsu/proofs/file_workers.rs --verify-root --verify-function owner_exit --cfg duplicate_exit_control >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final(left)==active.remove(id).len()' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected accounting for the same worker exit twice.'

# A buffer-return callback on the drainer cannot await its own retirement.
sed -e 's|include!("retirement_wait.rs");|include!("'"$PWD"'/crates/ritsu/proofs/retirement_wait.rs");|' \
    -e 's|include!("../src/exit_steps.rs");|include!("exit_steps.rs");|' \
    crates/ritsu/proofs/owner_exit.rs >"$tmp/owner_exit.rs"
sed 's/outstanding!=0/outstanding==0/' crates/ritsu/src/exit_steps.rs >"$tmp/exit_steps.rs"
if "$verus" "$tmp/owner_exit.rs" --verify-root --verify-function self_wait >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'owner || (reaper && outstanding==0)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected allowing a live reaper to wait for itself.'

if "$verus" crates/ritsu/proofs/inline_exit.rs --cfg hold_guard_control --verify-root --verify-function project_exit >"$tmp/log" 2>&1 ||
    ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'requires !old(self).locked,old(self).returned.is_none(),' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected publishing a terminal result before releasing its guard.'

if "$verus" --cfg forget_thief_control --verify-only-module execution \
   --verify-function preserve crates/verus-async/proofs/fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'ties(g,w,k)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected transfer without the new worker ownership relation.'

fleet=crates/verus-async/proofs/fleet.rs
"$verus" --verify-only-module execution "$fleet"
if "$verus" --cfg omit_destination_return_control --verify-only-module execution \
   --verify-function abandoned_transfer "$fleet" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final(dst)==*old(dst)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected cancellation that leaks the transferred destination credit.'

if "$verus" --cfg release_while_held_control --verify-only-module execution \
   --verify-function callback_interval "$fleet" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(k!=j)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected concurrent release of an inaccessible transferred entry.'

if "$verus" --cfg lose_group_payload_control --verify-only-module group_drop \
   --verify-function withdraw_member crates/verus-async/proofs/group.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'accounts(entry,out)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the late worker result after group withdrawal.'
if "$verus" --cfg skip_consumed_member_control --verify-only-module group_drop \
   --verify-function take_completed crates/verus-async/proofs/group.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'final(handles)@==old(handles)@.drop_first()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected keeping a consumed handle in the abandoned group suffix.'
if "$verus" --cfg leave_borrowed_observer_control --verify-only-module group_drop \
   --verify-function abandon_pending crates/verus-async/proofs/group.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(!early ==> removed==Some(observer))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected leaving a borrowed group observer installed through withdrawal.'

if "$verus" --cfg skip_unstarted_abort_control --verify-root \
   --verify-function unstarted_abort crates/verus-async/proofs/completion_queue.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(begin==Some(false))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected attempting the first poll after an unstarted abort.'

if "$verus" --cfg duplicate_lease_control --verify-root \
   --verify-function installation crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'unique(q,a,b)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected retaining the source job after swapping its lease.'

if "$verus" --cfg ignore_destination_close_control --verify-root \
   --verify-function install_steal crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'let q=moved(p,g.key(),destination' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected delivering a stolen job after observing destination shutdown.'

if "$verus" --cfg lose_callback_close_control --verify-root \
   --verify-function after_transfer crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out==if stopped {Err(Some(job))}' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing a lane closure during a transferred lease callback.'
if "$verus" --cfg fail_clean_cancel_control --verify-only-module finish \
   --verify-function reject_callback crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(exit.rejected.is_none()==clean)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected treating clean cancellation as failed cleanup after transfer.'
if "$verus" --cfg restage_retired_control --verify-root \
   --verify-function preserve_retired crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(id!=name)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reissuing the identity of a retired task on a reusable seat.'
if "$verus" --cfg miss_abort_wake_control --verify-only-module finish \
   --verify-function suspend_aborted crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.2==exit.worker.unwrap()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the disarmed observer while the worker poll returns Pending.'
if "$verus" --cfg rearm_cancelled_control --verify-only-module finish \
   --verify-function cancel_turn crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(plan==Some(false))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reopening the poll route of an aborted worker.'
if "$verus" --cfg early_receipt_control --verify-only-module finish \
   --verify-function publish_in_gap crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(state.sent.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected settling the receipt before a synchronous release callback.'
if "$verus" --cfg duplicate_running_credit_control --verify-root \
   --verify-function claim_siblings crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(won@[prior.len() as int]!=seat.index)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected giving a cancellation seat to an interfering submitter.'
if "$verus" --cfg lost_ready_after_abort_control --verify-only-module finish \
   --verify-function ready_after_abort crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(seen.is_some())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing an observed result when abort races an in-flight Ready.'
if "$verus" --cfg drop_recovered_replacement_control --verify-root \
    --verify-function stage_replacement crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(!closed(p.rows[s.row].word) || outcome.is_some())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing a replacement body on a sealed lane.'
if "$verus" --cfg wrong_flat_slot_control --verify-root \
    --verify-function reserve_replacement crates/ritsu/proofs/atomic_fleet.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(target==position)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected staging all replacements in cell zero.'
if "$verus" --cfg stale_rearm_control --verify-root \
    --verify-function request_after_reuse crates/ritsu/proofs/control.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(callback.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reviving a drained worker from an escaped wake.'
if "$verus" --cfg resurrect_relay_control --verify-root \
    --verify-function finish_relay crates/ritsu/proofs/control.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(late==Err::<usize,usize>(0))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reviving a compact abort relay after its observer is gone.'

VERUS="$verus" python3 scripts/drive-proof.py

# Mutate the production guard rather than the proof's attempt counter.
(
    fixture="$tmp/reclaim"
    mkdir -p "$fixture/crates"
    mkdir -p "$fixture/crates/ritsu"
    cp -r crates/ritsu/{src,proofs} "$fixture/crates/ritsu"
    ln -s "$PWD/crates/verus-async" "$fixture/crates/verus-async"
    ln -s "$PWD/crates/verus-memory" "$fixture/crates/verus-memory"
    sed -i 's/if unstarted { body.take()/if true { body.take()/' "$fixture/crates/ritsu/src/runtime/reply/inline_steps.rs"
    if "$verus" "$fixture/crates/ritsu/proofs/inline.rs" --verify-root --verify-function reclaim_body >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq 'final($body)' "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo 'Rejected moving a body after its first registration.'
)
