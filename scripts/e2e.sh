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
ln -s "$PWD/crates/ritsu/proofs/permits.rs" "$tmp/crates/ritsu/proofs/permits.rs"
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
    -e 's|../src/exit_steps.rs|exit_steps.rs|' \
    crates/ritsu/proofs/owner_exit.rs >"$tmp/owner_exit.rs"
python3 scripts/mutate.py crates/ritsu/src/exit_steps.rs "$tmp/exit_steps.rs" \
    'outstanding != 0' 'outstanding == 0'
if "$verus" "$tmp/owner_exit.rs" --verify-only-module exit_steps --verify-function self_wait >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'reaper && outstanding > 0 ==> blocked' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected allowing a live reaper to wait for itself.'

python3 scripts/mutate.py crates/ritsu/src/exit_steps.rs "$tmp/exit_steps.rs" \
    'waiters.take()' 'None'
if "$verus" "$tmp/owner_exit.rs" --verify-only-module exit_steps --verify-function exit_signal >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == *old(waiters)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected leaving observers behind on the first exit.'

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

if "$verus" --cfg stale_rearm_control --verify-root \
    --verify-function request_after_reuse crates/ritsu/proofs/control.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(callback.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reviving a drained worker from a late abort.'
if "$verus" --cfg resurrect_relay_control --verify-root \
    --verify-function finish_relay crates/ritsu/proofs/control.rs >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(late==Err::<usize,usize>(0))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reviving a compact abort relay after its observer is gone.'

VERUS="$verus" python3 scripts/moving-proof.py
