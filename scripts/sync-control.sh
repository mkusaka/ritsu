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
operation_control credit credit_steps 'if transfer {' 'if false {' 'if old(ticket).is_none() {'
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

python3 scripts/http-fields.py

# HTTP controls check shared protocol functions, without client or server I/O.
mkdir -p "$tmp/http/proofs" "$tmp/http/src"
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    rustc +stable -Vv
    lscpu | grep -E '^Model name:|^Architecture:' || true
    rustc +stable --edition 2021 -O perf/src/bin/chunk_prefix.rs -o "$tmp/chunk-prefix"
    "$tmp/chunk-prefix"
fi
mkdir -p "$tmp/http/proofs/support"
cp crates/ritsu-http-proto/proofs/support/http_roundtrip.rs "$tmp/http/proofs/support/"
cp crates/ritsu-http-proto/proofs/framing.rs "$tmp/http/proofs/"
mkdir -p "$tmp/ritsu-http/src"
cp crates/ritsu-http/src/{server_steps,server_input,transport_steps}.rs "$tmp/ritsu-http/src/"
cp crates/ritsu-http-proto/src/{plain,packed,collect,declared,headers,incoming,field_line,message,parse,scan,body,extensions,outgoing}.rs "$tmp/http/src/"
http_control() {
    local name=$1 change=$2 expected=$3
    sed "$change" crates/ritsu-http-proto/src/framing.rs >"$tmp/http/src/framing.rs"
    if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module checked --verify-function "$name" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken HTTP $name transition."
}
http_control coding_step 's/Coding::Other if chunked => Coding::Unsupported/Coding::Other if chunked => Coding::Chunked/' \
    '(out==Coding::Chunked)'
http_control line_byte 's/return LineStep::Complete;/return LineStep::More;/' \
    'advance(Line{bytes:old($v)'
http_control body_window 's/\*left -= used as u64;/\*left -= 0;/' \
    '*final($left)+used==*old($left)'
http_control boundary 's/Boundary::Ambiguous/Boundary::CheckCoding/' \
    '(out==Boundary::Ambiguous)'
http_control extension_total 's/total <= limit/total < limit/' \
    'out.is_some()==($old+$inc<=$max)'
http_control scan_line 's/(i, step)/(0, step)/' \
    '(0, step)'
http_control accumulate 's/total.checked_mul(radix)/total.checked_add(radix)/' \
    'out.is_some()==($total*$base+$digit<=u64::MAX)'
http_control head_part 's/if empty { HeadPart::End }/if empty { HeadPart::Field }/' \
    '(out==HeadPart::End)==($started && $empty)'
http_control chunk_delimiter 's/Some(Chunk::DataEnd(true))/Some(Chunk::Size)/' \
    'else if !$first && $delim==13'
http_control write_length 's/write_number(out, n, 10)/write_number(out, n, 16)/' \
    'length_line($length_arg)'
http_control write_chunk 's/out.extend_from_slice(data);/();/' \
    'render($payload_arg.len() as u64,16)'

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
for name, expected in (
    ("fn lock_owned(", "let lock=GuardOwner(Some(self));async move{let value=lock.lock().await.into_value();OwnedMutexGuard{lock,value}}"),
    ("fn try_lock_owned(", "let lock=GuardOwner(Some(self));let value=lock.try_lock()?.into_value();Some(OwnedMutexGuard{lock,value})"),
    ("fn into_value(", "let value=lock_steps::withdraw(&mut self.value);std::mem::forget(self);value"),
    ("fn into_shared(", "let value=lock_steps::withdraw(&mut self.0.value);std::mem::forget(self);value"),
    ("fn into_unique(", "let value=lock_steps::withdraw(&mut self.0.value);std::mem::forget(self);value"),
    ("fn read_owned(", "let lock=GuardOwner(Some(self));async move{let value=lock.read().await.into_shared();OwnedRwLockReadGuard{lock,value}}"),
    ("fn try_read_owned(", "let lock=GuardOwner(Some(self));let value=lock.try_read()?.into_shared();Some(OwnedRwLockReadGuard{lock,value})"),
    ("fn write_owned(", "let lock=GuardOwner(Some(self));async move{let value=lock.write().await.into_unique();OwnedRwLockWriteGuard{lock,value}}"),
    ("fn try_write_owned(", "let lock=GuardOwner(Some(self));let value=lock.try_write()?.into_unique();Some(OwnedRwLockWriteGuard{lock,value})"),
):
    if body(locks, name) != compact(expected):
        raise SystemExit(f"review ownership transfer in {name}")
# The critical sections of RwLock are checked in scripts/observer-cuts.py.
for guard, write in (("OwnedRwLockReadGuard<T>", "false"), ("OwnedRwLockWriteGuard<T>", "true")):
    if body(body(locks, "impl<T> Drop for " + guard), "fn drop(") != f"self.lock.leave({write},&mutself.value);":
        raise SystemExit(f"review guard return in {guard}")
future = body(locks, "impl<'a,T> Future for Lock<'a,T>")
fast = """
    if this.ticket.is_none()&&!crate::coop::exhausted(){
        if let Some(guard)=this.lock.try_lock(){
            this.done=true;crate::coop::spend();return Poll::Ready(guard);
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
    drop(state);
"""
contended = body(locks, "fn contended(")
if compact(decision) not in contended or contended.count("crate::coop::spend();") != 2:
    raise SystemExit("review contended admission against metered_observe")
for guard in ("MutexGuard<'_, T>", "OwnedMutexGuard<T>"):
    destructor = body(locks, "impl<T> Drop for " + guard)
    if body(destructor, "fn drop(") != "self.lock.release(&mutself.value);":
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

# Mutate the production transitions, not the history or its contracts.
mkdir -p "$tmp/streams/proofs" "$tmp/streams/src/h2/streams"
cp crates/ritsu-http-proto/proofs/h2_streams.rs "$tmp/streams/proofs/"
for rule in burst refill routing progress deadline padding replay retirement epoch ends cut release grant debit adjust \
    exhausted threshold scope force defer remote capacity terminal \
    lookup unread queued commit writable suffix preserve slots stop dispatch late settings payment probe index peer wire underflow; do
    file=limits
    diagnostic='postcondition not satisfied'
    case "$rule" in
        burst) old='Bucket::new(16)'; new='Bucket::new(17)'; expected='s.0[2].rate == 16' ;;
        refill) old='self.tokens -= 1000'; new='self.tokens -= 999'; expected='final(self).tokens +' ;;
        routing) old='self.0[cost as usize]'; new='self.0[0]'; expected='0 <= i < 6 ==> (if i == cost as int' ;;
        progress) old='if n != 0 {'; new='if n == 0 {'; expected='final(self).last ==' ;;
        deadline) old='now - self.last >= 30_000'; new='now - self.last > 30_000'; expected='now - self.last >= 30000' ;;
        padding) file=rules; old='c.pending += wire - body'; new='c.pending += 0'; expected='final(c).pending + body' ;;
        replay) file=rules; old='through - released'; new='through - through'; expected='received - held + r == through' ;;
        retirement) file=rules; old='if id <= *high'; new='if id < *high'; expected='open == (id > *old(high)' ;;
        epoch) file=rules; old='    owner == connection && live'; new='    live'; expected='ok == (owner == connection' ;;
        ends) file=rules; old='remote: was.remote || remote'; new='remote: remote'; expected='r.remote == (was.remote || remote)' ;;
        cut) file=rules; old='if last < old_cut'; new='if last > old_cut'; expected='r <= old_cut' ;;
        release) file=rules; old='c.pending += n'; new='c.pending += 0'; expected='final(c).pending == old(c).pending + n' ;;
        grant) file=rules; old='c.pending = 0'; new='c.pending = n'; expected='final(c).pending == 0' ;;
        exhausted) file=rules; old='c.free == 0 || 2 * c.pending as u64'; new='2 * c.pending as u64'; expected='due == (c.free == 0' ;;
        threshold) file=rules; old='>= window as u64'; new='> window as u64'; expected='due == (c.free == 0' ;;
        scope) file=machine; old='(&self.live[i].receive, INITIAL)'; new='(&self.live[i].receive, MIB)'; expected='due(*self, key, r)' ;;
        force) file=machine; old='if force || self.grant_due(key)'; new='if self.grant_due(key)'; expected='coalesced(*old(self)' ;;
        defer) file=machine; old='if force || self.grant_due(key)'; new='if force'; expected='coalesced(*old(self)' ;;
        remote) file=machine; old='if self.live[i].ends.remote {'; new='if true {'; expected='granted(*old(self)' ;;
        capacity) file=machine; old='n > 65_536 - s.queued'; new='n >= 65_536 - s.queued'; expected='queued(*old(self)' ;;
        terminal) file=machine; old='(end && n != s.queued)'; new='(end && n <= s.queued)'; expected='accepted(*old(self)' ;;
        debit) file=rules; old='*stream -= amount'; new='*stream -= 0'; expected='*final(stream) + n' ;;
        adjust) file=rules; old='0x7fff_ffff..=0x7fff_ffff'; new='0x7fff_ffff..=0x7fff_fffe'; expected='ok == (-2147483647' ;;
        lookup) file=machine; old='self.live[i].id, key.connection'; new='key.id, key.connection'; expected='r.is_some() ==' ;;
        unread) file=machine; old='self.receive, s.receive.held'; new='self.receive, 0'; expected='deletion(*old(self)' ;;
        queued) file=machine; old='self.queued += n'; new='self.queued += 0'; expected='queued(*old(self)' ;;
        commit) file=machine; old='self.live[i].send, n'; new='self.live[i].send, 0'; expected='committed(*old(self)' ;;
        writable) file=machine; old='self.send.min(s.send).max(0)'; new='self.send.max(0)'; expected='writable_count(*self,key' ;;
        suffix) file=machine; old='s.queued -= n;'; new='s.queued -= 0;'; expected='progress(*old(self)' ;;
        preserve) file=machine; old='rules::release(&mut s.receive, n);'; new='s.ends.local = true; rules::release(&mut s.receive, n);'; expected='consumed(*old(self)' ;;
        slots) file=machine; old='self.controls == 128'; new='self.controls == 129'; expected='quiet(*old(self)' ;;
        stop) file=machine; old='self.cut = Some(last)'; new='self.cut = Some(LAST)'; expected='cut(*final(self)) == r' ;;
        dispatch) file=input; old='return Ok(Action::Trailers(key))'; new='return Ok(Action::Open(key, end))'; expected='header(*old(self)' ;;
        late) file=input; old=$'let Some(i) = index else {\n            return Ok(Action::None)'; new='let Some(i) = index else { return Ok(Action::Data(self.key(id), body, end))'; expected='payload(*old(self)' ;;
        settings) file=input; old='self.initial = value'; new='self.initial = 0'; expected='adjusted(*old(self)' ;;
        payment) file=input; old=$'Payload::SettingsAck => {\n                self.pay(Cost::Settings)'; new=${old/Cost::Settings/Cost::Tiny}; diagnostic='assertion failed'; expected='paid(*old(self), *self, 3)' ;;
        probe) file=input; old='if !ack && self.probe'; new='if !ack || self.probe'; expected='bucket(cost) ==' ;;
        index) file=machine; old='self.live[i].id, key.connection'; new='self.live[i + 1].id, key.connection'; diagnostic='precondition not satisfied'; expected='self.live[i + 1]' ;;
        peer) file=input; old='self.peer_cut = rules::lower(self.peer_cut, last)'; new='self.peer_cut = LAST'; diagnostic='precondition not satisfied'; expected='b.peer_cut <= a.peer_cut' ;;
        wire) file=input; old='self.receive, wire, keep'; new='self.receive, keep, keep'; expected='payload(*old(self)' ;;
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
       ! grep -Fq 'assertion failed' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 stream control: $rule"
done

mkdir -p "$tmp/codec/proofs/support" "$tmp/codec/src/h2"
cp crates/ritsu-http-proto/proofs/h2_frame.rs "$tmp/codec/proofs/"
cp crates/ritsu-http-proto/proofs/support/h2_frame.rs "$tmp/codec/proofs/support/"
cp crates/ritsu-http-proto/src/h2/{frame,frame_bytes,settings}.rs "$tmp/codec/src/h2/"
codec_control() {
    local file=${3:-frame_bytes}.rs expected=${4:-postcondition not satisfied}
    python3 scripts/mutate.py "crates/ritsu-http-proto/src/h2/$file" \
        "$tmp/codec/src/h2/$file" "$1" "$2"
    if "$verus" "$tmp/codec/proofs/h2_frame.rs" --verify-only-module "${file%.rs}" >"$tmp/log" 2>&1 ||
       ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "crates/ritsu-http-proto/src/h2/$file" "$tmp/codec/src/h2/"
    echo "Rejected HTTP/2 production change: $1 -> $2"
}
codec_control 'block != (ty == 9)' 'block == (ty == 9)'
codec_control 'len / 6 > settings::ENTRIES' 'len / 6 >= settings::ENTRIES'
codec_control 'self.flags & END_HEADERS == 0' 'self.flags & END_HEADERS != 0'
codec_control 'self.ty == 2 && self.len != 5' 'self.ty == 2 && self.len == 5'
codec_control 'data[0] as usize } else' '0usize } else'
codec_control 'self.skipped += n;' 'self.skipped = n;'
codec_control 'self.block = header.next_block();' 'self.block = None;'

codec_control 'fixed = true;' 'fixed = false;' settings 'invariant not satisfied at end of loop body'
codec_control 'value > 0x7fff_ffff' 'value >= 0x7fff_ffff' settings
codec_control 'next.header_table_size = value' 'next.header_table_size = 0' settings 'invariant not satisfied at end of loop body'

codec_control 'stream: word(&bytes[5..]) & MASK' 'stream: word(&bytes[5..])' frame
codec_control '0 if h.stream == 0' '0 if h.stream != 0' frame
codec_control 'return (0, Err(e));' 'return (0, Err(Error::Protocol));' frame
codec_control 'if let Err(e) = result {
            self.failed = Some(e);' 'if let Err(_) = result { self.failed = None;' frame
codec_control 'self.owed -= 1;' 'self.owed -= 0;' frame
codec_control 'self.local_limit.max(limit)' 'limit' frame
codec_control '*limit = awaiting.take()' '*limit = (*awaiting)' frame
codec_control 'self.output.extend_from_slice(&[ty, flags]);' 'self.output.extend_from_slice(&[flags, ty]);' frame 'assertion failed'
codec_control 'if data[i] != 0' 'if data[i] == 0' frame
codec_control 'self.out_block = h.next_block();' 'self.out_block = None;' frame
codec_control 'if !advance(&mut self.written, count,' 'if !advance(&mut self.written, 0,' frame 'assertion failed'

codec_control 'h.ty != 0 || h.padded() ||' 'h.ty != 0 ||' frame
codec_control 'self.output[2] = c;' 'self.output[2] = b;' frame 'assertion failed'
codec_control 'self.output.len() > settings::INITIAL - data.len()' 'self.output.len() >= settings::INITIAL - data.len()' frame
codec_control 'if !valid {' 'if valid {' frame
codec_control 'if self.first && (h.ty != 4' 'if self.first && (h.ty == 4' frame
codec_control 'flags: header.flags,' 'flags: 0,' frame
codec_control '0 => 1 | PADDED,' '0 => 1 & PADDED,' frame
codec_control '1 => 1 | END_HEADERS' '1 => 1 & END_HEADERS' frame
codec_control 'END_HEADERS | PADDED' 'END_HEADERS & PADDED' frame
codec_control 'PADDED | PRIORITY,' 'PADDED & PRIORITY,' frame
codec_control '2 => self.len == 5,' '' frame
codec_control '2 => self.len == 5,' '2 => self.len != 5,' frame

for rule in overread oversize padding replay; do
    if "$verus" crates/ritsu-http-proto/proofs/h2_frame.rs --cfg "h2_$rule" \
        --verify-root --verify-function "$rule" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 frame control: $rule"
done

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg ignore_transfer_control \
    --verify-only-module checked --verify-function declared >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(transfer==present)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected ignoring the presence of a transfer coding field.'

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg overread_chunk_control \
    --verify-only-module checked --verify-function chunk_roundtrip >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(limit==end)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected consuming the first byte after an encoded HTTP chunk.'

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg early_chunk_end_control \
    --verify-only-module checked --verify-function terminal_suffix >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(used==5)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reporting end of body before consuming the final blank line.'

sed "s/input\[i\] != b';'/input[i] != b':'/" crates/ritsu-http-proto/src/framing.rs >"$tmp/http/src/framing.rs"
if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module checked --verify-function chunk_prefix >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq '==> $hexbytes@[out.1 as int]==59' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a chunk size scan crossing an extension delimiter.'

# The bulk copy must stop at both ends of a line and at the limit.
cp crates/ritsu-http-proto/src/framing.rs "$tmp/http/src/"
plain_control() {
    local change=$1 expected=$2
    sed "$change" crates/ritsu-http-proto/src/plain.rs >"$tmp/http/src/plain.rs"
    if cmp -s crates/ritsu-http-proto/src/plain.rs "$tmp/http/src/plain.rs" ||
        "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module plain >"$tmp/log" 2>&1 ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
plain_control "s/ | (block\[k\] == b'\\\\n')//" 'invariant not satisfied'
plain_control "s/ && input\[n\] != b'\\\\r'//" 'invariant not satisfied'
plain_control 's/if input.len() < room {/if true {/' 'final(bytes).len() <= limit'
plain_control 's/extend_from_slice(&input\[..n\])/extend_from_slice(\&input[..n \/ 2])/' 'postcondition not satisfied'
plain_control '/found = found/s/==/!=/1' 'invariant not satisfied'
plain_control '/found = found/s/==/!=/2' 'invariant not satisfied'
plain_control 's/while n < len/while n > len/' 'postcondition not satisfied'
plain_control 's/let room = limit - bytes.len();/return 0; let room = limit - bytes.len();/' 'postcondition not satisfied'
echo 'Rejected eight bulk copies that skip a line end, give up early, pass the limit or lose bytes.'

# Packed HTTP/1 headers.
proto=crates/ritsu-http-proto
cp "$proto/proofs/packed.rs" "$tmp/http/proofs/"
packed_control() {
    python3 scripts/mutate.py "$proto/src/packed.rs" "$tmp/http/src/packed.rs" "$1" "$2"
    if "$verus" "$tmp/http/proofs/packed.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/1 packed mutation: $1 -> $2 ($3)"
}
packed_control 'let budget = cap - used;' 'let budget = cap;' 'postcondition not satisfied'
packed_control 'number(input, 8)' 'number(input, 4)' 'postcondition not satisfied'
packed_control 'number(input, 8)' 'number(input, 9)' 'precondition not satisfied'
packed_control 'self.0 = &input[n..]' 'self.0 = input' 'postcondition not satisfied'
packed_control "b'~'" "b':'" 'postcondition not satisfied'
packed_control 'fold(a[i]) != fold(b[i])' 'a[i] != b[i]' 'postcondition not satisfied'
packed_control '(n / 256 % 256)' '(n / 512 % 256)' 'postcondition not satisfied'

cp "$proto/src/"{plain,packed}.rs "$tmp/http/src/"
http_parser_control() {
    local src=$1 diagnostic=$4
    python3 scripts/mutate.py "$proto/src/$src.rs" "$tmp/http/src/$src.rs" "$2" "$3"
    if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module "$src" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$diagnostic" "$tmp/log" || ! grep -Fq "$src.rs:" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$proto/src/$src.rs" "$tmp/http/src/"
    echo "Rejected HTTP/1 $src mutation: $2"
}
http_parser_control declared 'number(item, 10)' 'number(item, 16)' 'postcondition not satisfied'
http_parser_control declared '!consistent(length, value)' 'false' 'assertion failed'
http_parser_control declared 'chunked || is_token(item)' 'true' 'postcondition not satisfied'
http_parser_control declared 'boundary(length, next.is_some(), legacy)' 'boundary(length, false, legacy)' 'postcondition not satisfied'
http_parser_control declared "s[i] != b','" "s[i] != b';'" 'assertion failed'
http_parser_control collect '!is_token(key)' 'false' 'assertion failed'
http_parser_control collect '*count += 1' '*count += 0' 'postcondition not satisfied'

# Missing the blank line breaks the suffix invariant before the final postcondition.
http_parser_control scan 'line.is_empty(),' 'false,' 'invariant not satisfied at end of loop body'
grep -Fq 'answer == walk(Ok(self.cursor(false)),input@.skip(used as int)' "$tmp/log"
http_parser_control scan 'used += n;' 'used += 0;' 'assertion failed'
http_parser_control scan 'self.failure = Some(error)' 'self.failure = None' 'postcondition not satisfied'
http_parser_control body 'if is_forbidden_trailer(name)' 'if false' 'postcondition not satisfied'
http_parser_control body 'self.trailer_bytes += 1' 'self.trailer_bytes += 0' 'postcondition not satisfied'
http_parser_control body 'self.failure = Some(error)' 'self.failure = None' 'postcondition not satisfied'
http_parser_control body 'take(input, left, max)' 'take(input, left, 0)' 'postcondition not satisfied'
http_parser_control body 'used + data.len()' 'used' 'postcondition not satisfied'
http_parser_control extensions 'rest[i + 1..]' 'rest[1..]' 'invariant not satisfied'
http_parser_control extensions 'quoted(&rest[2..])' 'quoted(&rest[1..])' 'postcondition not satisfied'
http_parser_control outgoing 'extend_from_slice(start[4])' 'extend_from_slice(start[3])' 'assertion failed'
http_parser_control outgoing '!valid_value(v)' 'false' 'postcondition not satisfied'
http_parser_control outgoing 'matches_name(name, "content-length".as_bytes())' 'false' 'postcondition not satisfied'
http_parser_control outgoing 'write_length(out, length);' 'write_length(out, BodyLength::None);' 'postcondition not satisfied'

# HTTP/1 field structure and serialization.
cp crates/ritsu-http-proto/proofs/field_line.rs "$tmp/http/proofs/"
field_control() {
    python3 scripts/mutate.py crates/ritsu-http-proto/src/field_line.rs \
        "$tmp/http/src/field_line.rs" "$1" "$2"
    if "$verus" "$tmp/http/proofs/field_line.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
field_control '!line.is_empty()' 'line.len() > 1'
field_control 'i > 0 && matches!' 'i > 2 && matches!'
field_control 'fields >= limit' 'fields > limit'
field_control '[13u8, 10]' '[10u8, 10]'
field_control 'extend_from_slice(value)' 'extend_from_slice(name)'
echo 'Rejected five HTTP/1 field mutations.'

# WebSocket: change production rules only, retaining the full parser contract.
mkdir -p "$tmp/ws/src/frame" "$tmp/ws/proofs/support"
cp crates/ritsu-ws/proofs/support/ws_header.rs "$tmp/ws/proofs/support/"
cp crates/ritsu-ws/proofs/websocket.rs "$tmp/ws/proofs/"
cp crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/"
ws_control() {
    python3 scripts/mutate.py crates/ritsu-ws/src/frame/rules.rs "$tmp/ws/src/frame/rules.rs" "$1" "$2"
    if "$verus" "$tmp/ws/proofs/websocket.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
ws_control 'Self::Ping => 0x9' 'Self::Ping => 0xa'
ws_control 'Self::Close | Self::Ping | Self::Pong' 'Self::Close | Self::Ping'
ws_control 'first & 0x70' 'first & 0x60'
ws_control '0x2 => Opcode::Binary' '0x3 => Opcode::Binary'
ws_control 'Opcode::Continuation, false' 'Opcode::Continuation, true'
ws_control 'opcode.is_control() && !fin' 'opcode.is_control() && fin'
ws_control 'Role::Server, false' 'Role::Server, true'
ws_control 'short as usize > MAX_CONTROL_PAYLOAD' 'short as usize > 126'
ws_control 'length <= 0xffff' 'length < 0xffff'
ws_control 'length >= 0x8000_0000_0000_0000' 'length > 0x8000_0000_0000_0000'
ws_control 'length > max_frame' 'length >= max_frame'
ws_control 'max_message.saturating_sub(used)' 'max_message'
ws_control 'h[key_at + 3]' 'h[key_at + 2]'
ws_control '*size += length' '*size = length'
ws_control '*received += count' '*received += count / 2'
ws_control 'while n < input.len()' 'while n < input.len() && n < 1'
ws_control 'header(h, *filled, role, open,' 'header(h, *filled, role, !open,'
ws_control 'Err(ProtocolError::UnknownOpcode(bits))' 'Err(ProtocolError::ReservedBits)'
ws_control 'return Err(ProtocolError::Masked)' 'return Err(ProtocolError::ControlTooLong)'
ws_control 'return Err(ProtocolError::MessageTooBig)' 'return Err(ProtocolError::FrameTooBig)'
ws_control $'Ok(None) => {}\n            Err(error) => return Err(error)' $'Ok(None) => {}\n            Err(_) => return Err(ProtocolError::ReservedBits)'
ws_control '1000..=1003' '1000..=1005'
ws_control 'payload[0] as u16 * 256' 'payload[0] as u16 * 255'
ws_control 'payload.split_at(2)' 'payload.split_at(1)'
ws_control 'closed: false' 'closed: true'
ws_control 'if self.closed {' 'if false {'
ws_control 'masked != matches!' 'masked == matches!'
ws_control 'length > MAX_CONTROL_PAYLOAD' 'length > 126'
ws_control 'self.closed = matches!(opcode, Opcode::Close)' 'self.closed = false'
ws_control 'self.open = !fin' 'self.open = fin'
ws_control '0x80 } else { 0 } | opcode.bits()' '0x40 } else { 0 } | opcode.bits()'
cp crates/ritsu-ws/src/frame/rules.rs "$tmp/ws/src/frame/"
ws_mask_control() {
    python3 scripts/mutate.py crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/mask.rs" "$1" "$2"
    if "$verus" "$tmp/ws/proofs/websocket.rs" --verify-only-module mask >"$tmp/log" 2>&1 ||
        ! grep -Eq 'invariant not satisfied|assertion failed|postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
ws_mask_control 'offset % 4' 'offset % 3'
ws_mask_control 'bytes[i] ^= key[i % 4]' 'bytes[i] ^= key[i % 3]'
ws_mask_control 'xor(tail, key)' 'xor(tail, [0; 4])'
# The codec root also needs the ordinary message types and checked UTF-8 contracts.
mkdir -p "$tmp/ws/proofs/support" "$tmp/verus-memory/proofs/support"
cp crates/verus-memory/proofs/support/std_specs.rs "$tmp/verus-memory/proofs/support/"
cp crates/ritsu-ws/proofs/codec.rs "$tmp/ws/proofs/"
cp crates/ritsu-ws/proofs/support/{text,trace,ws_stream,ws_fragments}.rs "$tmp/ws/proofs/support/"
cp crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/"
cp crates/ritsu-ws/src/{frame,message,utf8}.rs "$tmp/ws/src/"
ws_codec_control() {
    local source=crates/ritsu-ws/src/$1.rs dest=$tmp/ws/src/$1.rs
    python3 scripts/mutate.py "$source" "$dest" "$2" "$3"
    if "$verus" "$tmp/ws/proofs/codec.rs" --verify-only-module "$1" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'invariant not satisfied|assertion failed|postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$dest"
}
ws_codec_control utf8 'self.len == 0' 'self.len == 1'
ws_codec_control utf8 'self.len = tail.len()' 'self.len = 0'
ws_codec_control frame 'return Ok((used, event));' 'return Ok((input.len(), event));'
ws_codec_control frame 'self.failure = Some(error)' 'self.failure = None'
ws_codec_control frame 'self.closed = true' 'self.closed = false'
ws_codec_control frame 'Some(Event::Message(Message::Binary(data)))' 'Some(Event::Message(Message::Binary(Vec::new())))'
ws_codec_control frame 'turned(frame.key.unwrap_or([0; 4]), frame.received)' 'turned(frame.key.unwrap_or([0; 4]), 0)'
ws_codec_control frame 'extend_masked(&mut self.control, key, bytes)' 'extend_masked(&mut self.control, [0; 4], bytes)'
ws_codec_control frame 'Some(Event::Pong(data))' 'Some(Event::Ping(data))'
ws_codec_control frame 'Some(Event::Close(status))' 'Some(Event::Close(None))'
ws_codec_control frame 'let result = self.payload(input, &mut used);' 'if used == input.len() { return Ok((used, None)); } let result = self.payload(input, &mut used);'
ws_codec_control frame 'Opcode::Continuation => {}' 'Opcode::Continuation => self.partial = Some(Partial::Binary(Vec::new())),'
ws_codec_control frame 'self.begin(fin, opcode, payload.len(), key.is_some())?' 'self.begin(true, opcode, payload.len(), key.is_some())?'
ws_codec_control frame 'out.push(mask | 126)' 'out.push(mask | 127)'
ws_codec_control frame '                (n >> 56) as u8' '                (n >> 48) as u8'
echo 'Rejected incorrect WebSocket headers, budgets, consumption, masks, text, terminal states and output.'

VERUS="$verus" bash scripts/ws-session-control.sh
VERUS="$verus" bash scripts/h3-control.sh
VERUS="$verus" bash scripts/qpack-control.sh
VERUS="$verus" bash scripts/h3-fields-control.sh

# HPACK: apply each wrong rule to the production body, not the contract.
hpack=crates/ritsu-http-proto
mkdir -p "$tmp/http/src/h2/hpack"
mkdir -p "$tmp/http/proofs/specs"
cp "$hpack/proofs/specs/"{hpack_bits,hpack_round_trip}.rs "$tmp/http/proofs/specs/"
cp "$hpack/src/packed.rs" "$tmp/http/src/"
cp "$hpack/proofs/hpack.rs" "$tmp/http/proofs/"
cp "$hpack/src/h2/hpack/"{bounds,bits,decode,encode}.rs "$tmp/http/src/h2/hpack/"
hpack_control() {
    local file=${3:-bounds}.rs
    local source=$hpack/src/h2/hpack/$file copy=$tmp/http/src/h2/hpack/$file
    sed "$1" "$source" >"$copy"
    if cmp -s "$source" "$copy" ||
        "$verus" "$tmp/http/proofs/hpack.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$2" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$copy"
}
hpack_control 's/index - 62 < count/index - 62 <= count/' 'postcondition not satisfied'
hpack_control 's/while \*used > room/while *used > room \&\& room != 0/' 'postcondition not satisfied'
hpack_control 's/evict(entries, used, limit - bytes)/evict(entries, used, limit)/' 'postcondition not satisfied'
hpack_control 's/let bytes = name + value + 32;/let bytes = name + value;/' 'postcondition not satisfied'
hpack_control 's/n.checked_add(part as usize)/Some(n.wrapping_add(part as usize))/' 'postcondition not satisfied'
hpack_control 's/field.value.extend_from_slice(value);/field.value.extend_from_slice(value); field.sensitive = false;/' 'postcondition not satisfied'
hpack_control 's/evict(entries, used, limit - bytes)/evict(entries, used, 0)/' 'postcondition not satisfied'
hpack_control 's/if byte < 128 {/if byte <= 128 {/' 'postcondition not satisfied'
hpack_control 's/count == 1 \&\& n < \*limit/count == 1 \&\& n <= *limit/' 'postcondition not satisfied'
hpack_control 's/Some(fixed\[i\])/Some(fixed[0])/' 'postcondition not satisfied'
hpack_control 's/let side = (byte >> bit) \& 1;/let side = (byte >> bit) \& 0;/' 'postcondition not satisfied' bits
hpack_control 's/pending > 7/pending > 8/' 'postcondition not satisfied' bits
hpack_control 's/node >= 512/node > 512/' 'invariant not satisfied' bits
hpack_control 's/self.failure = Some(e)/self.failure = None/' 'postcondition not satisfied' decode
hpack_control 's/input.len() > 65536/input.len() > 65537/' 'invariant not satisfied' decode
hpack_control 's/\*input = \&input\[len\.\.\];/*input = \&input[0..];/' 'postcondition not satisfied' decode
hpack_control 's/if add {$/if !add {/' 'assertion failed' decode
hpack_control 's/let never = tag \& 0xf0 == 0x10;/let never = false;/' 'assertion failed' decode
hpack_control 's/field.sensitive || protect/protect/' 'precondition not satisfied' encode
hpack_control 's/if !never \&\& value/if value/' 'assertion failed' encode
hpack_control 's/rest >>= 7/rest >>= 6/' 'invariant not satisfied' encode
# A successful history alone would still allow these spurious failures.
hpack_control 's/let result = self.fields(block, input, fixed, tree);/let result = if self.used != 0 { Err(Error::Limit) } else { self.fields(block, input, fixed, tree) };/' 'postcondition not satisfied' decode
hpack_control 's/if fields.len() >= 100 || left < 32/if fields.len() >= 99 || left < 32/' 'postcondition not satisfied' decode
hpack_control 's/let len = number(input, 127)?;/let len = number(input, 127)?; if len == 127 { return Err(Error::Limit); }/' 'postcondition not satisfied' decode
hpack_control 's/let mut out = Vec::new();/if used == 8192 { return Err(Error::Limit); } let mut out = Vec::new();/' 'postcondition not satisfied' encode
hpack_control 's/matches_name(name, b"cookie")/false/' 'postcondition not satisfied' encode
hpack_control 's/field.sensitive || protect(\&field.name)/field.sensitive/' 'precondition not satisfied' encode
hpack_control 's/out.push(tag | mask);/out.push(mask);/' 'invariant not satisfied' encode
echo 'Rejected HPACK index, lookup, accounting, sensitivity, eviction, integer, resize, padding, EOS, failure, block limit, progress, instruction, encoding and round-trip errors.'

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

bash scripts/timer-control.sh crates/ritsu-core-proto/proofs/timers.rs
bash scripts/h2-output-control.sh crates/ritsu-http/proofs/h2_output.rs
bash scripts/blocking-control.sh crates/ritsu/proofs/files.rs crates/ritsu/proofs/recovery_window.rs \
    crates/ritsu/proofs/pool.rs crates/ritsu/proofs/pool_places.rs
