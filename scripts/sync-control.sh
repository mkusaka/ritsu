#!/usr/bin/env bash
# Reject capacity overwrite and broken steps of the primitives.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/sync.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/src/sync" "$tmp/src/primitives" "$tmp/proofs"
mkdir -p "$tmp/proofs/support" "$tmp/proofs/specs"
cp crates/ritsu/proofs/specs/*.rs "$tmp/proofs/specs/"
cp crates/ritsu/proofs/{channel,wait_queue}.rs "$tmp/proofs/"
cp crates/ritsu/src/writer_steps.rs "$tmp/src/"
cp crates/ritsu/src/batch_steps.rs "$tmp/src/"
sed 's/queue.len() >= limit/queue.len() > limit/' crates/ritsu/src/channel_steps.rs > "$tmp/src/channel_steps.rs"
sed 's/^    !removed$/    removed/' crates/ritsu/src/primitives/wait_steps.rs > "$tmp/src/primitives/wait_steps.rs"
for name in channel wait_queue; do
    case "$name" in
      channel) condition='final(queue)@.len() <= limit' ;;
      wait_queue) condition='out == !removed' ;;
    esac
    if "$verus" "$tmp/proofs/$name.rs" >"$tmp/log" 2>&1; then
        echo "Mutation in $name unexpectedly verified" >&2
        exit 1
    fi
    if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq "$condition" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Negative control passed for $name."
done
sed 's/waited && after < limit/waited \&\& after <= limit/' crates/ritsu/src/writer_steps.rs >"$tmp/src/writer_steps.rs"
cp crates/ritsu/src/channel_steps.rs "$tmp/src/"
if "$verus" "$tmp/proofs/channel.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected writer handoff without free capacity'
cp crates/ritsu/proofs/versioned.rs "$tmp/proofs/"
sed 's/next == u64::MAX, true/false, true/' crates/ritsu/src/primitives/version_steps.rs >"$tmp/src/primitives/version_steps.rs"
if "$verus" "$tmp/proofs/versioned.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1 == (closed || out.0 == u64::MAX)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected an exhausted revision that remains open'
# Restore both earlier mutations before testing the shared cancellation path.
cp crates/ritsu/proofs/retry.rs "$tmp/proofs/"
cp crates/ritsu/src/writer_steps.rs "$tmp/src/"
cp crates/ritsu/src/batch_steps.rs "$tmp/src/"
cp crates/ritsu/src/primitives/wait_steps.rs "$tmp/src/primitives/"
sed 's/!removed && ready/removed \&\& ready/' crates/ritsu/src/retry_steps.rs >"$tmp/src/retry_steps.rs"
if "$verus" "$tmp/proofs/retry.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'send == (ready && !removed)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected forwarding a pending retry instead of a selected retry'

cp crates/ritsu/proofs/grant.rs "$tmp/proofs/"
sed 's/ticket.take()/*ticket/' crates/ritsu/src/primitives/grant_steps.rs > "$tmp/src/primitives/grant_steps.rs"
if "$verus" "$tmp/proofs/grant.rs" >"$tmp/log" 2>&1 ||
    ! grep -q 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(ticket).is_none()' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected retaining a consumed cancellation ticket'

# Break each queue operation itself. Its own contract must reject it.
cp crates/ritsu/src/primitives/grant_steps.rs "$tmp/src/primitives/"
cp -R crates/ritsu/{proofs,src} "$tmp/"
operation_control() {
    local client=$1 file=$2 old=$3 new=$4 expected=$5 dir=${6:-primitives}
    python3 scripts/mutate.py "crates/ritsu/src/$dir/$file.rs" "$tmp/src/$dir/$file.rs" "$old" "$new"
    if "$verus" "$tmp/proofs/$client.rs" --verify-only-module "$file" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    cp "crates/ritsu/src/$dir/$file.rs" "$tmp/src/$dir/"
    echo "Rejected a broken operation in $file: $new"
}
# Keep the shared request and std contracts at their normal relative paths.
history=$tmp/history/ritsu
mkdir -p "$history/src/primitives" "$history/src/sync" "$history/proofs/specs"
cp crates/ritsu/proofs/{semaphore_history,credit,grant,wait_queue}.rs "$history/proofs/"
cp crates/ritsu/proofs/specs/{tickets,credits}.rs "$history/proofs/specs/"
cp crates/ritsu/src/primitives/{credit,grant,wait,reset}_steps.rs "$history/src/primitives/"
cp crates/ritsu/src/permit_steps.rs "$history/src/"
cp crates/ritsu/src/sync/grant_request.rs "$history/src/sync/"
ln -s "$PWD/crates/ritsu-core-proto" "$tmp/history/ritsu-core-proto"
ln -s "$PWD/crates/verus-memory" "$tmp/history/verus-memory"
reject_grant() {
    local file=$1 routine=$2 old=$3 new=$4 expected=$5
    python3 scripts/mutate.py "crates/ritsu/src/$file.rs" "$history/src/$file.rs" "$old" "$new"
    if "$verus" "$history/proofs/semaphore_history.rs" --verify-only-module "${file##*/}" \
        --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "crates/ritsu/src/$file.rs" "$history/src/$file.rs"
    echo "Rejected $routine: $new ($expected)"
}
reject_grant permit_steps release_credit '(free + 1, false)' '(free, false)' 'out.0 == if has_waiter'
reject_grant primitives/reset_steps take_signal 'return false;' 'return true;' 'out==(*old(free)>0)'
reject_grant primitives/wait_steps first 'iter.next().copied()' 'iter.next(); iter.next().copied()' 'match out'
reject_grant primitives/credit_steps give 'if handoff {' 'if false {' 'given(old(q)@'
reject_grant primitives/credit_steps poll_credit '(true, Some(unused))' '(false, Some(unused))' 'out.0 == final(ticket).is_none()'
reject_grant primitives/credit_steps needs_budget 'ticket.is_none() && free > 0' 'free > 0' 'due == (ticket.is_none()'
reject_grant primitives/credit_steps cancel_credit 'if transfer {' 'if false {' 'if old(ticket).is_none() {'
reject_grant primitives/wait_steps refresh 'std::mem::swap(old, &mut prior);' 'let _ = old;' 'if old(map)@.contains_key(id)'
reject_grant sync/grant_request '*request_grant' 'if let Some((_, w)) = selection {' 'if let Some((_, w)) = None::<(u128, Waker)> {' 'final(log).calls == match selection'
operation_control mutex mutex_steps '*reserved = choice.is_some();' '*reserved = true;' '*final(reserved)==out.is_some()'
operation_control subscription subscription_steps 'if ready {' 'if false {' 'if old(ticket).is_some() && old(q)@.contains_key(old(ticket).unwrap())'

cp crates/ritsu/proofs/parker.rs "$tmp/proofs/"
sed 's/WAITING: u8 = u8::MAX/WAITING: u8 = 2/' crates/ritsu/src/primitives/park_steps.rs > "$tmp/src/primitives/park_steps.rs"
if "$verus" "$tmp/proofs/parker.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'invariant not satisfied at end of loop body' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected parking without publishing the wrapped waiting state'

cp crates/ritsu/src/writer_steps.rs "$tmp/src/"
sed 's/std::mem::swap(queue, out);/let _ = queue;/' crates/ritsu/src/batch_steps.rs >"$tmp/src/batch_steps.rs"
if "$verus" "$tmp/proofs/channel.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'final(out)@ == old(queue)@' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected reporting a successful batch without transferring ownership'

cp -r crates/ritsu/{proofs,src} "$tmp/"
# Keep the contracts fixed while breaking each ownership or admission step.
operation_control initialization init_steps 'ticket >= broadcast_end' 'ticket > broadcast_end' 'out == (selected && broadcast_end <= ticket)' sync
operation_control initialization init_steps 'single.insert(*ticket, ());' 'let _ = *ticket;' 'final(single)@ == match *selected' sync
operation_control initialization init_steps 'if single.remove(&id).is_some() {' 'if single.contains_key(&id) {' 'final(single)@ == old(single)@.remove(id)' sync
operation_control initialization init_steps 'else if owns_turn' 'else if !owns_turn' 'out == Init::Run' sync
operation_control phaser phaser_steps '*parties += 1;' '*parties += 0;' '*final(parties) == *old(parties) +' sync
operation_control phaser phaser_steps '*phase += 1;' '*phase += 0;' '*final(phase) == *old(phase) +' sync
operation_control groups group_steps '!registered && queued' 'queued' 'out == (!registered && queued + 1 == target)' sync
operation_control groups group_steps '*remaining -= 1;' '*remaining -= 0;' 'out == (*old(remaining) == 1)' sync
operation_control mutex guard_steps 'restore(slot, guard.take().unwrap());' 'let _ = guard.take().unwrap();' '*final(slot) == *old(guard)' sync

operation_control mutex guard_steps 'if unwinding {' 'if false {' 'if unwinding { final(owner).is_none()' sync

# The rule of admission for readers and writers, and what a dropped call returns.
cp crates/ritsu/proofs/{locks,rwlock}.rs "$tmp/proofs/"
cp crates/ritsu/src/sync/{lock,guard,share}_steps.rs "$tmp/src/sync/"
cp crates/ritsu/src/primitives/wait_steps.rs "$tmp/src/primitives/"
operation_control rwlock share_steps '!writer && readers == 0' '!writer' 'out == room(write, readers, writer)' sync
operation_control rwlock share_steps '!writer && readers < usize::MAX' 'readers < usize::MAX' 'out == room(write, readers, writer)' sync
operation_control rwlock share_steps 'first(queue).is_some() || !fits' '!fits' 'out == (queue@ == Map' sync
operation_control rwlock share_steps $'            return_share(write, readers, writer);\n            None' '            None' 'cancelled(old(queue)@' sync
# The loop at the end of each section. Letting in only the first reader was the fault of the
# lock before this one: a read that was only kept held up all others.
rwlock_control() {
    python3 scripts/mutate.py crates/ritsu/proofs/rwlock.rs "$tmp/proofs/rwlock.rs" "$2" "$3"
    if "$verus" "$tmp/proofs/rwlock.rs" >"$tmp/log" 2>&1 || ! grep -Fq "$4" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $1"
}
rwlock_control 'letting in only the first of several readers' \
    '                woken.push(observer);' $'                woken.push(observer);\n                break;' \
    'loop invariant not satisfied'
rwlock_control 'a cancelled writer that leaves the readers behind it asleep' \
    $'    let ghost middle=*l;\n    let woken=settle(l);\n    proof {\n        assert forall|t:u128| #[trigger] l.queue@.contains_key(t) && before.queue@.contains_key(t)\n            implies rank(*l,t)<=rank(before,t) by {' \
    $'    let ghost middle=*l;\n    let woken=Vec::new();\n    proof {\n        assert forall|t:u128| #[trigger] l.queue@.contains_key(t) && before.queue@.contains_key(t)\n            implies rank(*l,t)<=rank(before,t) by {' \
    'postcondition not satisfied'
operation_control locks lock_steps 'slot.take()' 'None' '*final(slot) == None::<T>' sync

# Test the post-dispatch ownership obligation with the same queue and
# publication implementations used by the positive proof.
sed -e "s|include!(\"channel.rs|include!(\"$PWD/crates/ritsu/proofs/channel.rs|" \
    -e "s|include!(\"../../verus-memory|include!(\"$PWD/crates/verus-memory|" \
    -e 's/let _=close(\&mut slot);/let _=\&mut slot;/' crates/ritsu/proofs/blocking.rs >"$tmp/proofs/broken.rs"
if "$verus" "$tmp/proofs/broken.rs" >"$tmp/log" 2>&1 ||
    ! grep -q 'unable to prove post-condition of closure' "$tmp/log" ||
    ! grep -Fq 'out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(payload)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected leaving an empty reply pending after job failure'

# The copy of src and proofs above includes all nested completion witnesses.
sed "s|../../verus-memory/|$PWD/crates/verus-memory/|" crates/ritsu/proofs/blocking.rs >"$tmp/proofs/blocking.rs"
sed 's/Ok(n) => Ok(check_count(requested, n))/Ok(n) => Ok(Some(n))/' crates/ritsu/src/fs_steps.rs >"$tmp/src/fs_steps.rs"
if "$verus" "$tmp/proofs/owned_cursor.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.1 == match result' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a cursor result larger than its owned buffer'

operation_control retirement_delivery scan_steps 'n.saturating_add(1)' 'n.saturating_add(0)' 'out.0 == if scan.is_some()' .
operation_control retirement_delivery scan_steps 'seen || queued' 'queued' 'out.1 == (seen || scan == Some(true))' .
sed 's/unresolved==0/unresolved==1/' crates/ritsu/src/report_steps.rs >"$tmp/src/report_steps.rs"
if "$verus" "$tmp/proofs/retirement_wait.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out==if $n==0' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping an unresolved retirement wait'

sed 's/if batch\[i\].is_some()/if false/' crates/ritsu/src/report_steps.rs >"$tmp/src/report_steps.rs"
if "$verus" "$tmp/proofs/retirement_wait.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
    ! grep -Fq 'count_steps!(checked_count)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a retirement report ignoring outstanding flights'

mkdir -p "$tmp/src/io"
cp crates/ritsu/proofs/edge.rs "$tmp/proofs/"
sed 's/if \*key==id=>slot.take()/if *key>=id=>slot.take()/' crates/ritsu/src/io/edge_steps.rs >"$tmp/src/io/edge_steps.rs"
if "$verus" "$tmp/proofs/edge.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final($r)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected stale reactor cancellation removing a successor'

sed 's/drop(file);/drop(TMP);/;s/drop(permit);/drop(file);/;s/drop(TMP);/drop(permit);/' crates/ritsu/src/fs_steps.rs >"$tmp/src/fs_steps.rs"
if "$verus" "$tmp/proofs/owned_cursor.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'into_inner(Tracked(file_right))' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected releasing the serial permit before the descriptor reference'

sed 's/operation(\&self.file)/operation(\&self.permit)/' crates/ritsu/src/fs_steps.rs >"$tmp/src/fs_steps.rs"
if "$verus" "$tmp/proofs/owned_cursor.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'callee.requires(args)' "$tmp/log" ||
    ! grep -Fq 'let $out=$op2(&$s.$borrow)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected borrowing the permit in place of the cursor descriptor.'

sed 's/consumed-drained,drained/consumed,drained/' crates/ritsu/src/report_steps.rs >"$tmp/src/report_steps.rs"
if "$verus" "$tmp/proofs/retirement_wait.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'partition_steps!(checked_partition)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected double counting drained flights as data completions'

cp crates/ritsu/proofs/freeze.rs "$tmp/proofs/"
sed 's/drop(inbox)/drop(flights)/;s/^                flights$/                inbox/' \
    crates/ritsu/src/freeze_steps.rs >"$tmp/src/freeze_steps.rs"
if "$verus" "$tmp/proofs/freeze.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
    ! grep -Fq '$released.into_inner(Tracked(q_right))' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected dropping kernel-owned flights on queue closure'

cp crates/ritsu/src/fs_steps.rs "$tmp/src/"
cp crates/ritsu/proofs/position.rs "$tmp/proofs/"
sed 's/drop(file)/drop(loan)/;s/^                loan$/                file/' \
    crates/ritsu/src/position_steps.rs >"$tmp/src/position_steps.rs"
if "$verus" "$tmp/proofs/position.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
    ! grep -Fq '$close.into_inner(Tracked(right))' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected dropping a positional loan instead of its descriptor'

cp crates/ritsu/src/primitives/empty_event.rs "$tmp/src/primitives/"
cp crates/ritsu/proofs/inline_event.rs "$tmp/proofs/"
sed 's/ \&\& tail.is_empty()//' crates/ritsu/src/primitives/inline_event_steps.rs >"$tmp/src/primitives/inline_event_steps.rs"
if "$verus" "$tmp/proofs/inline_event.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'fifo(' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected an inline observer jumping ahead of the overflow queue'

sed 's/^    if SEND {$/    if !SEND {/' \
    crates/ritsu/src/channel/retry_role.rs >"$tmp/src/channel/retry_role.rs"
if "$verus" "$tmp/proofs/roles.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'if SEND {' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a retry ticket routed to the opposite endpoint'

cp crates/ritsu/src/channel/retry_role.rs "$tmp/src/channel/"
sed 's/^            \$select$/            None/' crates/ritsu/src/channel/drop_retry.rs >"$tmp/src/channel/drop_retry.rs"
if "$verus" "$tmp/proofs/delivery.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'covers(final(q)@,live.remove(old(ticket).unwrap())' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected cancellation that strands a selected channel retry'

mkdir -p "$tmp/src/io"
cp crates/ritsu/src/primitives/inline_event_steps.rs "$tmp/src/primitives/"
sed 's/ \&\& tail.is_empty()//' crates/ritsu/src/primitives/empty_event.rs >"$tmp/src/primitives/empty_event.rs"
if "$verus" "$tmp/proofs/inline_event.rs" --verify-only-module empty_event --verify-function empty_event >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'skip <==> members' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping the overflow listeners when the inline head is empty'

sed 's/Err(unused)=>(false,Some(unused))/Err(unused)=>(true,Some(unused))/' crates/ritsu/src/io/edge_steps.rs >"$tmp/src/io/edge_steps.rs"
if "$verus" "$tmp/proofs/edge.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.0==(old($q).is_some()' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected parking an already detached edge registration.'

# Exhausting the unread allowance still needs a nonempty EOF probe.
sed 's|include!("../src/io/close_steps.rs");|include!("close_steps.rs");|' crates/ritsu/proofs/stream_close.rs >"$tmp/stream_close.rs"
sed 's/if left==0 {1}/if left==0 {0}/' crates/ritsu/src/io/close_steps.rs >"$tmp/close_steps.rs"
if "$verus" "$tmp/stream_close.rs" --verify-root --verify-function close_window >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures 1<=k<=1024' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a zero-length read as evidence of peer EOF.'

# A stalled broadcast receiver still owns its next read. Permitting a
# single outstanding reader to lose its history is a premature release.
mkdir -p "$tmp/src/channel"
cp crates/ritsu/proofs/{fanout,versioned}.rs "$tmp/proofs/"
mkdir -p "$tmp/proofs/support"
cp crates/ritsu/proofs/support/fanout.rs "$tmp/proofs/support/"
cp crates/ritsu/src/primitives/version_steps.rs "$tmp/src/primitives/"
sed 's/if \*waiting != 0/if *waiting > 1/' crates/ritsu/src/channel/fanout_steps.rs >"$tmp/src/channel/fanout_steps.rs"
if "$verus" "$tmp/proofs/fanout.rs" --verify-root --verify-function release_front >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures if *old(waiting) == 0' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected early broadcast release with a reader still waiting.'
