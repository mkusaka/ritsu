#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 scripts/ring-prefix-cuts.py
mkdir -p .tools
tmp=$(mktemp -d .tools/ring.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
# Include the complete transitive proof inputs before mutating individual files.
cp -R crates/ritsu/{src,proofs} "$tmp/"
# A start cannot dispense with the vacancy premise. Recovery may not
# dispose of the whole journal when only a suffix stayed in the SQ.
for routine in typed_start typed_failure; do
    if [[ $routine == typed_start ]]; then
        mutation='s/old(slots)@\[i as int\].is_none(),epoch/epoch/'
        reason='precondition not satisfied'
    else
        mutation='s/withdraw_pending(slots,journal,pending,dispose)/withdraw_pending(slots,journal,journal.len(),dispose)/'
        reason='postcondition not satisfied'
    fi
    sed "$mutation" crates/ritsu/proofs/active_descriptor.rs >"$tmp/proofs/active_descriptor.rs"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/active_descriptor.rs" --verify-root --verify-function "$routine" --multiple-errors 4 >"$tmp/log" 2>&1 ||
       ! grep -Fq "$reason" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected invalid refill ownership in $routine."
done
cp crates/ritsu/proofs/active_descriptor.rs "$tmp/proofs/"
sed 's/^    if blocked {/    if true {/' crates/ritsu/src/blocking/drain_poll.rs >"$tmp/src/blocking/drain_poll.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_poll.rs" --verify-module drain_poll >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures if blocked' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected refusing a drain after migration onto an eligible thread.'
cp crates/ritsu/src/blocking/drain_poll.rs "$tmp/src/blocking/"
python3 scripts/mutate.py crates/ritsu/src/flight_pair.rs "$tmp/src/flight_pair.rs" \
    'Ok(rc as usize)' 'Ok(0)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/flight_descriptor.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.unwrap() == rc' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected discarding the completed byte count.'
python3 scripts/mutate.py crates/ritsu/src/flight_pair.rs "$tmp/src/flight_pair.rs" \
    'item?, decode_result(rc)' 'item?, decode_result(0)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/flight_descriptor.rs" --multiple-errors 4 >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.unwrap().1.unwrap() == rc' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected replacing the status of a matched slot with success.'
cp crates/ritsu/src/flight_pair.rs "$tmp/src/"
cp crates/ritsu/proofs/uring.rs "$tmp/proofs/"
cp crates/ritsu/src/uring_transition.rs "$tmp/src/"
python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'expected == received' 'expected != received'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Mismatched completion control rejected"
python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'index >= consumed' 'index <= consumed'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Premature release of a submitted prefix rejected"
for mutant in tail failed; do
    case "$mutant" in
        tail) old='consumed == total && pending == 0' new='consumed == total' ;;
        failed) old='token == u64::MAX && result == 0' new='token == u64::MAX' ;;
    esac
    python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" "$old" "$new"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
       ! grep -q 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo "Rejected drain control $mutant"
done
python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'Some(epoch * 256 + index as u64)' 'Some(index as u64)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.unwrap() == epoch * 256 + index' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Rejected stale completion aliasing across generations"

# Even when the receipt is gone, a missing CQE must preserve the physical
# allocation and its deallocation permission in the retained branch.
cp crates/ritsu/src/ring_steps.rs "$tmp/src/"
sed 's/Err(retained)=>Err(retained)/Err(retained)=>Ok(release_payload(retained,Ghost(after)))/' crates/ritsu/proofs/uring.rs > "$tmp/proofs/uring.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'index>=consumed_prefix_spec' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Rejected releasing the retained allocation on observer loss"

# A failed enter must preserve the original unsubmitted image.
sed 's/return Ok(release_payload(tail,Ghost(v)));/let before=release_payload(tail,Ghost(v)); return Ok(match image {Some(changed)=>changed,None=>before});/' crates/ritsu/proofs/uring.rs > "$tmp/proofs/uring.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -q 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'Ok(value)=>value==post_image' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Rejected kernel mutation of an unentered buffer"

cp crates/ritsu/proofs/uring.rs "$tmp/proofs/"
sed 's/\*phase=actual;/let _=actual;/' crates/ritsu/src/uring_transition.rs >"$tmp/src/uring_transition.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final($p)==match $r' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected ignoring the competing file phase on CAS failure"

cp crates/ritsu/src/uring_transition.rs "$tmp/src/"
python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'Marker::Queued if pending == 0' 'Marker::Queued if pending <= 1'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '(out == Marker::Armed) ==' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected arming an unconsumed drain marker"

cp crates/ritsu/src/ring_steps.rs "$tmp/src/"
cp crates/ritsu/proofs/drain_batch.rs "$tmp/proofs/"
cp crates/ritsu/proofs/specs/slots.rs "$tmp/proofs/specs/"
cp crates/ritsu/src/drain_steps.rs "$tmp/src/"
cp crates/ritsu/proofs/stall.rs "$tmp/proofs/"
sed 's/&& after < before$/\&\& after <= before/' crates/ritsu/src/stall_steps.rs >"$tmp/src/stall_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/stall.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '0<after<before' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected renewing the wait deadline without a completion'

cp crates/ritsu/proofs/submission.rs "$tmp/proofs/"
sed 's/len: len as u32/len: 0/' crates/ritsu/src/submission_steps.rs >"$tmp/src/submission_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/submission.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'e.len == len' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected changing the initialized length at SQ preparation'

cp crates/ritsu/src/submission_steps.rs "$tmp/src/"
cp crates/ritsu/proofs/gate_loop.rs "$tmp/proofs/"
sed 's/compare_exchange(before,next/compare_exchange(before,before/' crates/ritsu/src/uring_transition.rs >"$tmp/src/uring_transition.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/gate_loop.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'g.seen.insert(now,g.history)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a winning file CAS that writes the old phase'

cp crates/ritsu/src/{uring_transition,channel_steps,batch_steps,writer_steps}.rs "$tmp/src/"
cp crates/ritsu/proofs/{channel,reaper}.rs "$tmp/proofs/"
sed 's/Closed(work))=>Some(work)/Closed(_))=>None/' crates/ritsu/src/reaper_steps.rs >"$tmp/src/reaper_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/reaper.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out==match $s' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected losing a disconnected reaper closure'

cp crates/ritsu/src/reaper_steps.rs "$tmp/src/"
sed 's/drain_history(work,n,pending,token,armed,after)/drain_history(work,n,pending,token,true,after)/' \
    crates/ritsu/proofs/reaper.rs >"$tmp/proofs/reaper.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/reaper.rs" --verify-root --verify-function failed_transfer >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1.is_ok() <==> (!out.0' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a reaper that trusts an unconsumed drain'

python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    '*scans -= 1;' '*scans = 0;'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" --verify-only-module ring_steps --verify-function replacement_due >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == (armed && *old(scans) == 1)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping the drain retry countdown'

cp crates/ritsu/src/ring_steps.rs "$tmp/src/"
mkdir -p "$tmp/src/io"
cp crates/ritsu/proofs/{alignment,padded}.rs "$tmp/proofs/"
cp crates/ritsu/src/buffer_steps.rs "$tmp/src/"
cp crates/ritsu/src/io/alignment_steps.rs "$tmp/src/io/"
sed 's/initialized-size/0/' crates/ritsu/src/io/window_steps.rs >"$tmp/src/io/window_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/padded.rs" --verify-only-module window --verify-function window_start >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures out+$n==$l' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected passing alignment padding to the kernel'

sed 's/let (_,body)=bytes.split_at_mut/let (body,_)=bytes.split_at_mut/' \
    crates/ritsu/src/io/window_steps.rs >"$tmp/src/io/window_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/padded.rs" --verify-only-module window --verify-function exposed_mut >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out@==old($y)@.subrange' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected exposing the prefix instead of the owned window'

cp crates/ritsu/src/io/window_steps.rs "$tmp/src/io/"
sed 's/n <= initialized(\&buffer)/n <= buffer.data.len()/' crates/ritsu/src/buffer_steps.rs >"$tmp/src/buffer_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/padded.rs" --verify-only-module window --verify-function checked_buffer >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1==match $r' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected counting alignment padding in an I/O result'

cp crates/ritsu/proofs/drain_batch.rs "$tmp/proofs/"
mkdir -p "$tmp/proofs/support"
cp crates/ritsu/proofs/specs/slots.rs "$tmp/proofs/specs/"
cp crates/ritsu/src/ring_steps.rs "$tmp/src/"
python3 scripts/mutate.py crates/ritsu/src/drain_steps.rs "$tmp/src/drain_steps.rs" \
    'retired += 1;' 'retired += 0;'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_batch.rs" --verify-only-module drain_steps --verify-function retire_prefix >"$tmp/log" 2>&1 ||
   ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
   ! grep -Fq 'retired == remaining(old(slots)@, i as nat)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected dropping an unresolved slot without recording its retirement'

python3 scripts/mutate.py crates/ritsu/src/drain_steps.rs "$tmp/src/drain_steps.rs" \
    'claim_completion(&mut batch[i], expected, token)' 'claim_completion(&mut batch[i], expected, expected)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_batch.rs" --verify-only-module drain_steps --verify-function claim_batch >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'if i < old(batch).len() && old(batch)@[i].is_some()' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected trusting a slot index without checking its generation'

cp crates/ritsu/src/drain_steps.rs "$tmp/src/"
python3 scripts/mutate.py crates/ritsu/src/active_count.rs "$tmp/src/active_count.rs" \
    'debit(item, left)' 'item'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_batch.rs" --verify-only-module active_count --verify-function claim_active --multiple-errors 4 >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final(left) == remaining(final(batch)@' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected returning a matched flight without updating outstanding credit.'

python3 scripts/mutate.py crates/ritsu/src/active_count.rs "$tmp/src/active_count.rs" \
    '*left -= 1;' '*left -= 0;'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_batch.rs" --verify-module active_count >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'final(left)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
cp crates/ritsu/src/active_count.rs "$tmp/src/"
echo 'Rejected completing a live slot without spending its outstanding credit'

python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'data_tag(epoch, batch.len())' 'data_tag(epoch, 0)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" --verify-only-module ring_steps --verify-function stage_one >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ok <==>' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected reusing slot zero during batch preparation.'

cp crates/ritsu/src/ring_steps.rs "$tmp/src/"
sed 's/let replay=active_cqe(slots,token,left)/let replay=active_cqe(slots,0,left)/' crates/ritsu/proofs/support/drain_batch.rs >"$tmp/proofs/support/drain_batch.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/drain_batch.rs" --verify-root --verify-function reclaim_active >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(replay.is_none())' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected charging a different owner during duplicate delivery.'

cp crates/ritsu/proofs/ring_budget.rs "$tmp/proofs/"
sed 's/^    if exited && pending == 0/    if exited || pending == 0/' crates/ritsu/src/ring_budget_steps.rs >"$tmp/src/ring_budget_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/ring_budget.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures if exited && pending == 0' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected refunding a ring reservation before both terminal conditions.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_settlement.rs --cfg ignore_live_control --verify-root --verify-function batch >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final(charge)==*old(charge)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected ignoring a live flight during ring budget settlement.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/flight_settlement.rs --cfg early_refund_control --verify-root --verify-function framed_flight >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.2==Some(slots)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected ignoring neighboring live descriptors and buffers at settlement.'

sed 's/slots <= 256$/slots <= 257/' crates/ritsu/src/ring_budget_steps.rs >"$tmp/src/ring_budget_steps.rs"
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/ring_budget.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '1 <= slots <= 256' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected an oversized native ring.'

for mutation in 's/reported.unwrap_or(0)/0/' 's/release_charge(charge, exited, pending).map(refund)/None/'; do
    sed "$mutation" crates/ritsu/src/ring_budget_steps.rs >"$tmp/src/ring_budget_steps.rs"
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/ring_budget.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'refund.ensures' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected settlement mutation $mutation"
done

python3 scripts/mutate.py crates/ritsu/src/ring_steps.rs "$tmp/src/ring_steps.rs" \
    'issue(Marker::Queued)' 'issue(Marker::Absent)'
if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/uring.rs" --verify-only-module ring_steps --verify-function backup_step >"$tmp/log" 2>&1 ||
   ! grep -Fq 'callee.requires(args)' "$tmp/log" ||
   ! grep -Fq 'issue(Marker::Absent)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected enqueueing a new NOP while a replacement is still queued.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_prefix.rs --cfg forget_report_control --verify-root --verify-function prefix >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(refunded==(exited && remaining(report)==0))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected dropping the last live report on normal ring exit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_settlement.rs --cfg old_scan_control --verify-root --verify-function rescan >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(charge.is_none()==(exited && after==0))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected replaying an older scan after the final live slot was retired.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg drain_exit_control --verify-root --verify-function frozen_charge >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(refunded==charge.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected refund on owner exit with a surviving frozen flight.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg negative_marker_control --verify-root --verify-function scan_marker >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(events@[i as int]==(u64::MAX,0i32))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected treating a failed marker as proof of a drained prefix.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg forget_tag_control --verify-root --verify-function project_tags >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(out@[i as int]==events@[i as int].0)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected replacing a late data tag by the reserved marker.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg partial_reap_control --verify-root --verify-function reaper_windows >"$tmp/reap" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/reap" ||
   ! grep -Fq 'assert(!retire || pending==0)' "$tmp/reap"; then
    cat "$tmp/reap" >&2
    exit 1
fi
echo 'Rejected accepting a marker over a partial frozen submission.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg premature_refund_control --verify-root --verify-function freeze_to_exit >"$tmp/exit" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/exit" ||
   ! grep -Fq 'assert(!refund || exited)' "$tmp/exit"; then
    cat "$tmp/exit" >&2
    exit 1
fi
echo 'Rejected releasing the replacement ring charge before owner exit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg skip_after_marker_control --verify-root --verify-function dispatch_window >"$tmp/dispatch" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/dispatch" ||
   ! grep -Fq 'assert(!skip || tag==u64::MAX)' "$tmp/dispatch"; then
    cat "$tmp/dispatch" >&2
    exit 1
fi
echo 'Rejected skipping data after a successful drain marker.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg charge_receipt_twice --verify-root --verify-function reaper_windows >"$tmp/double" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/double" ||
   ! grep -Fq 'assert(reported+delivered+remaining' "$tmp/double"; then
    cat "$tmp/double" >&2
    exit 1
fi
echo 'Rejected counting data receipts again as drained slots.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg armed_is_terminal_control --verify-root --verify-function owned_window >"$tmp/armed" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/armed" ||
   ! grep -Fq 'assert(!confirmed || success)' "$tmp/armed"; then
    cat "$tmp/armed" >&2
    exit 1
fi
echo 'Rejected freeing disconnected write storage just because the marker was armed.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg scan_equals_exit_control --verify-root --verify-function disconnected_history >"$tmp/scan" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/scan" ||
   ! grep -Fq 'assert(result.1.is_some() || exited)' "$tmp/scan"; then
    cat "$tmp/scan" >&2
    exit 1
fi
echo 'Rejected refunding an empty write history before owner exit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg early_backup_control --verify-root --verify-function disconnected_history >"$tmp/backup" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/backup" ||
   ! grep -Fq 'assert(scans+charged==5)' "$tmp/backup"; then
    cat "$tmp/backup" >&2
    exit 1
fi
echo 'Rejected charging two backup ticks on the first armed scan.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_settlement.rs --cfg timeout_refund_control --verify-root --verify-function suspended_deadlines >"$tmp/deadline" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/deadline" ||
   ! grep -Fq 'assert(charge==Some(depth))' "$tmp/deadline"; then
    cat "$tmp/deadline" >&2
    exit 1
fi
echo 'Rejected refunding live ring capacity after a caller deadline.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_settlement.rs --cfg cancel_peer_control --verify-only-module observed >"$tmp/peer" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/peer" ||
   ! grep -Fq 'assert(members(head,q@).contains_key(first))' "$tmp/peer"; then
    cat "$tmp/peer" >&2
    exit 1
fi
echo 'Rejected cancelling the surviving monitor on another caller deadline.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg stop_on_fault_control --verify-root --verify-function deliver_pair >"$tmp/delivery" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/delivery" ||
   ! grep -Fq 'invoke.ensures((b,0usize),out.1)' "$tmp/delivery"; then
    cat "$tmp/delivery" >&2
    exit 1
fi
echo 'Rejected abandoning a retirement observer after the first panic.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg discard_tail_control --verify-root --verify-function deliver_batch >"$tmp/batch" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/batch" ||
   ! grep -Fq 'receipts@.dom()==members(h,t@).dom()' "$tmp/batch"; then
    cat "$tmp/batch" >&2
    exit 1
fi
echo 'Rejected losing later retirement tickets after a callback fault.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg premature_delivery_control --verify-root --verify-function scan_delivery >"$tmp/premature" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/premature" ||
   ! grep -Fq 'let live=members(*final(head),final(q)@)' "$tmp/premature"; then
    cat "$tmp/premature" >&2
    exit 1
fi
echo 'Rejected detaching the monitor while loans are outstanding.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg notify_implies_exit_control --verify-root --verify-function scan_delivery >"$tmp/exit" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/exit" ||
   ! grep -Fq 'assert(exited || *charge==*old(charge))' "$tmp/exit"; then
    cat "$tmp/exit" >&2
    exit 1
fi
echo 'Rejected treating retirement notification as evidence of owner exit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/ring_budget.rs --cfg replay_refund_control --verify-root --verify-function compete >"$tmp/replay_credit" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/replay_credit" ||
   ! grep -Fq 'assert(free==before)' "$tmp/replay_credit"; then
    cat "$tmp/replay_credit" >&2
    exit 1
fi
echo 'Rejected replaying an already consumed driver reservation.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg omit_setup_refund_control --verify-root --verify-function replace_from_batch >"$tmp/setup" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/setup" ||
   ! grep -Fq 'assert(*free==prior)' "$tmp/setup"; then
    cat "$tmp/setup" >&2
    exit 1
fi
echo 'Rejected losing setup credit inside a retirement callback.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/retirement_delivery.rs --cfg early_reopen_control --verify-root --verify-function replace_from_batch >"$tmp/setup" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/setup" ||
   ! grep -Fq 'assert(*free+retained==*old(free))' "$tmp/setup"; then
    cat "$tmp/setup" >&2
    exit 1
fi
echo 'Rejected spending the old ring charge before exit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/active_prefix.rs --cfg lost_active_prefix_control --verify-root --verify-function active_prefix --multiple-errors 4 >"$tmp/lost_prefix" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/lost_prefix" ||
   ! grep -Fq '*final(left)+values.len()==*old(left)' "$tmp/lost_prefix"; then
    cat "$tmp/lost_prefix" >&2
    exit 1
fi
echo 'Rejected losing a prior completion at an invalid receipt.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/drain_batch.rs --cfg split_live_charge_control --verify-only-module recovery_budget --verify-function finish_scan >"$tmp/partial" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/partial" ||
   ! grep -Fq 'out.1.is_some() ==> out.1==Some(depth)' "$tmp/partial"; then
    cat "$tmp/partial" >&2
    exit 1
fi
echo 'Rejected a partial refund that conserves the sum but spends a live ring credit.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/active_descriptor.rs --cfg false_success_control --verify-root --verify-function active_descriptor --multiple-errors 4 >"$tmp/status" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/status" ||
   ! grep -Fq 'out.is_some() && rc' "$tmp/status"; then
    cat "$tmp/status" >&2
    exit 1
fi
echo 'Rejected a success substituted after claiming a live descriptor.'

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/active_descriptor.rs --cfg early_typed_refund_control --verify-root --verify-function disconnect_after_claim --multiple-errors 4 >"$tmp/typed" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/typed" ||
   ! grep -Fq 'assert(refund.is_some() || exited)' "$tmp/typed"; then
    cat "$tmp/typed" >&2
    exit 1
fi
echo 'Rejected refunding the typed ring before owner exit.'

for control in late_status_control skip_live_window_control; do
    case "$control" in
        late_status_control) routine=typed_prefix; expected='assert(receipt(old(slots)@,image,tags@,codes@,k as int,value))' ;;
        skip_live_window_control) routine=disconnect_after_claim; expected='assert(slots@[i]!=old(slots)@[i])' ;;
    esac
    if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/active_descriptor.rs --cfg "$control" --verify-root --verify-function "$routine" --multiple-errors 4 >"$tmp/typed" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/typed" ||
       ! grep -Fq "$expected" "$tmp/typed"; then
        cat "$tmp/typed" >&2
        exit 1
    fi
    echo "Rejected typed completion mutation $control."
done

if "${VERUS:-.tools/verus-x86-linux/verus}" crates/ritsu/proofs/active_descriptor.rs --cfg unchecked_count_control --verify-root --verify-function bounded_receipt --multiple-errors 4 >"$tmp/typed" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/typed" ||
   ! grep -Fq 'assert(sent.is_ok() ==> sent.unwrap()<=loan.0@.len())' "$tmp/typed"; then
    cat "$tmp/typed" >&2
    exit 1
fi
echo 'Rejected forwarding the unchecked count after descriptor release.'
