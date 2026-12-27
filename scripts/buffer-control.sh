#!/usr/bin/env bash
# Reject a driver that treats an out-of-range count as a successful read.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/buffer.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/crates/ritsu/proofs"
ln -s "$PWD/crates/verus-memory" "$tmp/crates/verus-memory"
ln -s "$PWD/crates/ritsu/src" "$tmp/crates/ritsu/src"
model=crates/ritsu/proofs/files.rs
"$verus" "$model"
sed 's/n <= initialized(&buffer)/n >= initialized(\&buffer)/' crates/ritsu/src/buffer_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/buffer_steps.rs|broken.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Invalid completion length was accepted" >&2
    exit 1
fi
if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'fn checked_buffer' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Negative control passed: a completion cannot exceed initialized length."

model=crates/ritsu/proofs/readiness.rs
sed 's/Some(e) => Err(e), None => Ok(())/Some(_) => Ok(()), None => Ok(())/' \
    crates/ritsu/src/io/readiness_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/io/readiness_steps.rs|broken.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out==match $failure' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected retrying EINTR after driver failure'

# Require every initialized byte, including private alignment padding,
# to be cleared before the cache entry is reused.
model=crates/ritsu/proofs/recycle.rs
mkdir -p "$tmp/crates/ritsu/proofs/support"
cp -R crates/ritsu/proofs/specs "$tmp/crates/ritsu/proofs/"
cp crates/ritsu/proofs/support/{cache_return,freeze_payload}.rs "$tmp/crates/ritsu/proofs/support/"
cp crates/ritsu/proofs/{credit,grant,wait_queue,recycle}.rs "$tmp/crates/ritsu/proofs/"
sed 's|../src/io/buffer_pool_steps.rs|broken.rs|' crates/ritsu/proofs/readiness.rs >"$tmp/crates/ritsu/proofs/readiness.rs"
sed 's/bytes\[i\] = 0;/bytes[i] = 1;/' crates/ritsu/src/io/buffer_pool_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
    ! grep -Fq '$b@[j]==0' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected returning a buffer containing stale bytes'

# Simulate granting the pool credit before a terminal recovery witness.
cp crates/ritsu/proofs/{uring,readiness,submission,padded,alignment}.rs "$tmp/crates/ritsu/proofs/"
cp crates/ritsu/proofs/support/{completions,flight}.rs "$tmp/crates/ritsu/proofs/support/"
model=crates/ritsu/proofs/pooled_recovery.rs
sed 's/Err(retained)=>return Err(retained)/Err(retained)=>retained/' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'id%256>=consumed_prefix_spec' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected pooling an in-flight lease without a terminal witness'

model=crates/ritsu/proofs/buffered.rs
sed 's/(chunk\[i+7\]==delimiter)/(chunk[i+6]==delimiter)/' crates/ritsu/src/io/delimiter_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/io/delimiter_steps.rs|broken.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
    ! grep -Fq '$b@[j]!=$d' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected skipping the last byte of a scan block'

cp crates/ritsu/proofs/buffered.rs "$tmp/crates/ritsu/proofs/"
sed 's/\*total+=n as u64;/\*total+=0;/' crates/ritsu/src/io/copy_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/io/copy_steps.rs|broken.rs|' crates/ritsu/proofs/copy.rs >"$tmp/crates/ritsu/proofs/copy.rs"
if "$verus" "$tmp/crates/ritsu/proofs/copy.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'copy_steps!(checked_copy)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected consuming a copy suffix without advancing the written count'

sed 's/start+room(end-start,total,target)/end/' crates/ritsu/src/io/copy_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
if "$verus" "$tmp/crates/ritsu/proofs/copy.rs" --verify-root --verify-function write_boundary >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'copy_steps!(checked_copy)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected sending the buffered suffix beyond the requested position'

# A disconnected descriptor and its loan must remain together on loss.
model=crates/ritsu/proofs/flight_descriptor.rs
sed -e 's|include!("pooled_recovery.rs");|include!("'"$PWD"'/crates/ritsu/proofs/pooled_recovery.rs");|' \
    -e 's/Err(live)=>return Err(live)/Err(live)=>live/' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" --verify-root --verify-function retire >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'id%256>=consumed_prefix_spec' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected retiring a descriptor and its pool loan without a witness.'

model=crates/ritsu/proofs/registry.rs
for mutation in retarget_control leave_reserved_control delayed_alias_control move_gap_control; do
    case "$mutation" in
        move_gap_control) routine=transfer; expected='assert(before.is_some())' ;;
        delayed_alias_control) routine=delayed; expected='assert(wrong==(false,false))' ;;
        retarget_control) routine=replace; expected='assert(stale.is_none())' ;;
        leave_reserved_control) routine=install; expected='assert(fds@ =~= old(fds)@)' ;;
    esac
    if "$verus" "$model" --cfg "$mutation" --verify-root --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'assertion failed' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo "Rejected registration mutation $mutation"
done

# Verify the callback's actual precondition on the shared production body.
cp "$model" "$tmp/$model"
sed 's|../src/io/readiness_steps.rs|broken.rs|' crates/ritsu/proofs/readiness.rs >"$tmp/crates/ritsu/proofs/readiness.rs"
for operation in 'detach(live,token);' 'release_fd(fds,fd);'; do
    awk -v move="$operation" '
        $1 == move { next }
        /delete\(live,fds,token,fd\);/ {
            if (move ~ /^release_fd/) print move
            print
            if (move ~ /^detach/) print move
            next
        }
        { print }
    ' crates/ritsu/src/io/readiness_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
    if "$verus" "$tmp/$model" --verify-root --verify-function retire_filter >"$tmp/log" 2>&1 ||
        ! grep -Fq 'Call to non-static function fails to satisfy' "$tmp/log" ||
        ! grep -Fq 'delete(live,fds,token,fd)' "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo "Rejected moving $operation across filter deletion"
done

python3 scripts/subscription.py

# A ring with no queued marker has no permission to enter again.
model=crates/ritsu/proofs/uring.rs
sed 's|../src/ring_steps.rs|broken.rs|' "$model" >"$tmp/$model"
python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/crates/ritsu/proofs/broken.rs" \
    'if !matches!(state, Marker::Queued)' 'if false'
if "$verus" "$tmp/$model" --verify-only-module ring_steps --verify-function advance_marker >"$tmp/log" 2>&1 ||
    ! grep -Fq 'callee.requires(args)' "$tmp/log" ||
    ! grep -Fq 'marker_state(state, enter())' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected entering without the sole queued marker.'

# A task can finish before execute receives its handle.
model=crates/ritsu-compat/proofs/entry.rs
"$verus" "$model"
sed 's|../src/entry_steps.rs|entry_steps.rs|' "$model" >"$tmp/entry.rs"
for change in 's/None => Some(task)/None => None/' 's/{ None } else/{ Some(0) } else/'; do
    sed "$change" crates/ritsu-compat/src/entry_steps.rs >"$tmp/entry_steps.rs"
    if "$verus" "$tmp/entry.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo "Rejected Hyper registry mutation $change"
done

model=crates/ritsu/proofs/flight_descriptor.rs
if "$verus" "$model" --cfg swap_pair_control --verify-root --verify-function reordered_close >"$tmp/log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'release_descriptor(fd,y,second_right)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected consuming a peer descriptor permission after reversed CQ order.'

model=crates/ritsu/proofs/native_subscription.rs
if "$verus" "$model" --cfg discard_stale_offer_control --verify-root --verify-function finish_history >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(offered==Some(Some(stamp)))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected discarding a deferred observer after concurrent selection.'
if "$verus" "$model" --cfg restore_selected_control --verify-root --verify-function delivered >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(saved==u128::MAX)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected restoring a ticket selected during budget deferral.'
if "$verus" "$model" --cfg lost_budget_control --verify-root --verify-function defer_hand >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(members(head,tail@)[key]==Some(stamp))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing a deferred observer on a retained hand ticket.'
if "$verus" "$model" --cfg erase_latest_control --verify-root --verify-function resume >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(members(head,tail@)[key]==saved)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected forgetting the carried observer at the start of concurrent settlement.'
if "$verus" "$model" --cfg stale_pending_control --verify-root --verify-function resume >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(members(head,tail@)[key]==Some(at))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a missing observer after a pending hand poll.'
if "$verus" "$model" --cfg lost_batch_control --verify-root --verify-function finish_history >"$tmp/log" 2>&1 ||
   ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
   ! grep -Fq 'captured==Some(latest)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the current listener when detaching a notification batch.'

if "$verus" "$model" --cfg skip_visit_control --verify-root --verify-function visit_history >"$tmp/log" 2>&1 ||
   ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
   ! grep -Fq 'hit==if start.contains_key(key)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected skipping the selected ticket in an arbitrary detached batch.'

if "$verus" "$model" --cfg lost_retirement_control --verify-root --verify-function finish_history >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(withdrawn==Some(latest))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected dropping the terminal registration without assigning retirement ownership.'

bash scripts/edge-control.sh
python3 scripts/dispatch-cuts.py
python3 scripts/driver-token.py

model=crates/ritsu/proofs/connection.rs
"$verus" "$model"
sed 's/Err(e) | Ok(Some(e)) => Err(e)/Err(e) | Ok(Some(e)) => Ok(stream)/' \
    crates/ritsu/src/io/connection_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed -e 's|../src/io/connection_steps.rs|broken.rs|' \
    -e "s|connect.rs|$PWD/crates/ritsu/proofs/connect.rs|" "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'connection.rs:' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected transferring a writable stream after a socket error.'

if "$verus" "$model" --cfg discard_connection_control --verify-root --verify-function terminal_candidate >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(ready==Some(Ok' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected hiding a completed socket attempt from the timeout race.'

if "$verus" crates/ritsu/proofs/flight_descriptor.rs --cfg lost_pool_callback_control --verify-root --verify-function retire >"$tmp/callback" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/callback" ||
   ! grep -Fq 'assert(notified.is_none()==old(q)@.is_empty())' "$tmp/callback"; then
    cat "$tmp/callback" >&2
    exit 1
fi
echo 'Rejected losing the oldest observer during descriptor retirement.'

if "$verus" crates/ritsu/proofs/recycle.rs --cfg erase_relay_control --verify-root --verify-function return_then_cancel >"$tmp/relay" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/relay" ||
   ! grep -Fq 'assert(relay.is_some()==next.is_some())' "$tmp/relay"; then
    cat "$tmp/relay" >&2
    exit 1
fi
echo 'Rejected erasing the relay after cancelling a selected buffer waiter.'

if "$verus" crates/ritsu/proofs/owned_cursor.rs --cfg vector_limit_control --verify-root --verify-function vector_reply >"$tmp/vector" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/vector" ||
   ! grep -Fq 'Ok(Some(n))=>n<=requested' "$tmp/vector"; then
    cat "$tmp/vector" >&2
    exit 1
fi
echo 'Rejected a vectored cursor result above the combined byte count.'

if "$verus" crates/ritsu/proofs/native_subscription.rs --cfg cross_batch_control --verify-root --verify-function nested_notification >"$tmp/nested" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/nested" ||
   ! grep -Fq 'assert(outer==Some(Some(updated)))' "$tmp/nested"; then
    cat "$tmp/nested" >&2
    exit 1
fi
echo 'Rejected using a nested registration to finish the detached batch.'

if "$verus" crates/ritsu/proofs/native_subscription.rs --cfg cancel_newcomer_control --verify-root --verify-function delayed_peer >"$tmp/stale" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/stale" ||
   ! grep -Fq 'assert(stale.is_none())' "$tmp/stale"; then
    cat "$tmp/stale" >&2
    exit 1
fi
echo 'Rejected withdrawing a replacement listener during a suspended broadcast.'

if "$verus" crates/ritsu/proofs/native_subscription.rs --cfg skip_failure_detach_control --verify-root --verify-function terminal_observer >"$tmp/failure-detach" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/failure-detach" ||
   ! grep -Fq 'assert(parked==(cut==4))' "$tmp/failure-detach"; then
    cat "$tmp/failure-detach" >&2
    exit 1
fi
echo 'Rejected parking after the final failure notification.'

if "$verus" crates/ritsu/proofs/native_subscription.rs --cfg steal_detached_control --verify-root --verify-function terminal_peer >"$tmp/peer-detach" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/peer-detach" ||
   ! grep -Fq 'assert(stale==None::<Option<PPtr<T>>>)' "$tmp/peer-detach"; then
    cat "$tmp/peer-detach" >&2
    exit 1
fi
echo 'Rejected cancelling a detached terminal peer through the old batch.'

if "$verus" crates/ritsu/proofs/registry_delivery.rs --verify-only-module observers --verify-function '*reuse*' --cfg alias_queue_control >"$tmp/alias" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/alias" ||
   ! grep -Fq 'assert(members(h,t@).contains_key(first))' "$tmp/alias"; then
    cat "$tmp/alias" >&2
    exit 1
fi
echo 'Rejected detaching a replacement queue with an earlier descriptor token.'
if "$verus" crates/ritsu/proofs/registry_delivery.rs --verify-only-module observers --verify-function '*drain_through*' --cfg drop_dispatch_control >"$tmp/dispatch" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/dispatch" ||
   ! grep -Fq 'assert(prev.len()<log@.len())' "$tmp/dispatch"; then
    cat "$tmp/dispatch" >&2
    exit 1
fi
echo 'Rejected skipping an earlier callback in a detached readiness batch.'
