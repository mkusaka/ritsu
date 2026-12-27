#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
share=${1-all}
case "$share" in
    all) ;;
    even|odd) : "${IRC11_VERUS:?A partial visibility check requires the weak verifier}" ;;
    *) echo "Unknown visibility shard: $share" >&2; exit 2 ;;
esac
log=$(mktemp)
trap 'rm -f "$log"' EXIT

if [[ $share != odd ]]; then
export CARGO_TARGET_DIR="${RITSU_MEMORY_TARGET_DIR:-$PWD/.tools/memory-target}"
manifest=crates/verus-memory/loom/Cargo.toml
cargo +stable fmt --manifest-path "$manifest" -- --check
cargo +stable clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
cargo +stable nextest run --manifest-path "$manifest" --locked

if [[ -z "${IRC11_VERUS:-}" ]]; then
    echo "Skipping iRC11. Set IRC11_VERUS as described in docs/memory.md."
    exit 0
fi

model=crates/verus-memory/irc11/message_passing.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg relaxed_control "$model" >"$log" 2>&1; then
    echo "The relaxed control unexpectedly verified" >&2
    exit 1
fi
if ! grep -Fq 'postcondition not satisfied' "$log" || ! grep -Fq 'value == 42' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 relaxed control failed the expected visibility postcondition."

model=crates/verus-memory/irc11/driver_stop.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg unrelated_wake_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'unrelated_wake_control' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected treating an unrelated interrupt as a causal shutdown."

model=crates/verus-memory/irc11/reclaim.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'cuts[j].end.contains(cuts[i].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected final release without acquisition."

model=crates/verus-memory/irc11/queue.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'mask[reserve].end.contains(emptied)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected slot reuse without credit acquisition."

if "$IRC11_VERUS" --cfg lease_relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'destination[next].end.contains(finished)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reusing a stolen destination without acquiring retirement."

model=crates/verus-memory/irc11/park.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg park_relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'error: assertion failed' "$log" ||
   ! grep -Fq 'cuts[last].end.contains(cuts[k].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing a coalesced parker publication."

model=crates/verus-memory/irc11/file_gate.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg gate_relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'end.contains(w.start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a relaxed failed file gate CAS."

model=crates/verus-memory/irc11/future_gate.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg weak_child_claim_control --verify-root --verify-function burst "$model" >"$log" 2>&1 ||
   ! grep -Fq 'error: assertion failed' "$log" ||
   ! grep -Fq 'q[end].end.contains(q[i].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a relaxed child poll claim."

model=crates/verus-memory/irc11/ticket_gate.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg ticket_relaxed_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'g[begin].end.contains(g[publisher].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing a merged ticket wake."

model=crates/verus-memory/irc11/worker_abort.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg abort_ignore_control "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq '!allowed(value)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected ignoring a published abort."

model=crates/verus-memory/irc11/worker_route.rs
"$IRC11_VERUS" crates/verus-memory/irc11/worker_shutdown.rs
if "$IRC11_VERUS" --cfg ticket_duplicate_control --verify-root --verify-function preserve "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Eq 'assert\(a\[[ij]\]!=byte\)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected attributing a ticket to a duplicate publisher."

model=crates/verus-memory/irc11/worker_cut.rs
if "$IRC11_VERUS" --cfg early_reuse_control --verify-root --verify-function interleaved "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(!resident && !s.owed)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reusing a worker with a pending ticket."

model=crates/verus-memory/irc11/worker_capacity.rs
if "$IRC11_VERUS" --cfg stale_full_control --verify-root --verify-function carry_reset "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'g[claim].end.contains(g[reset].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing the dequeue view on rearm."

model=crates/verus-memory/irc11/worker_admit.rs
if "$IRC11_VERUS" --cfg forgot_pop_control --verify-root --verify-function previous_clear "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(i>0 && b[i-1]==id)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected forgetting the previous ticket removal."

model=crates/verus-memory/irc11/file_progress.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg stale_gate_control --verify-root --verify-function progress "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(a.op.load_timestamp>time)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected replacing the initial file gate observation on retry."

model=crates/verus-memory/irc11/worker_retry.rs
if "$IRC11_VERUS" --cfg ignore_refresh_control --verify-root --verify-function refresh_candidate "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==actual' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected retrying from an obsolete worker word."

model=crates/verus-memory/irc11/worker_commit.rs
if "$IRC11_VERUS" --cfg misroute_control --verify-root --verify-function commit_send "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'response(out,id,terminal,signal)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a mismatched publication response."

model=crates/verus-memory/irc11/worker_receive.rs
if "$IRC11_VERUS" --cfg empty_after_wake_control --verify-root --verify-function observed_timestamp "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'point.get_timestamp(start).is_some()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing the timestamp after wake."

model=crates/verus-memory/irc11/worker_dequeue.rs
if "$IRC11_VERUS" --cfg wrong_head_control --verify-root --verify-function commit_receive "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'Ok(id)=>cas.is_some()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected an incorrect worker head."

model=crates/verus-memory/irc11/worker_recycle.rs
if "$IRC11_VERUS" --cfg lost_drain_control --verify-root --verify-function discard_stale "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==*old($d)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a lost stale ticket."

model=crates/verus-memory/irc11/worker_region.rs
if "$IRC11_VERUS" --cfg lost_region_control --verify-root --verify-function on_dequeue "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures *final(count)+if released' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing a region count."

model=crates/verus-memory/irc11/worker_poll.rs
if "$IRC11_VERUS" --cfg ignore_swap_control --verify-root --verify-function retirement "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out==(s.owed || resident)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected ignoring an outstanding worker receipt."

model=crates/verus-memory/irc11/worker_install.rs
if "$IRC11_VERUS" --cfg ignored_claim_control --verify-root --verify-function claim_region "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures *final($r)==*old($r)+1,' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected omitting a block claim."

model=crates/verus-memory/irc11/worker_round.rs
if "$IRC11_VERUS" --cfg round_slot_control --verify-root --verify-function round_trip "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.0==old(free)@.last()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a round with the wrong owner slot."

model=crates/verus-memory/irc11/worker_round.rs
if "$IRC11_VERUS" --cfg orphan_job_control --verify-root --verify-function take_job "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq '!$p ==> out==*old($j)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected orphaning a terminal job."

model=crates/verus-memory/irc11/worker_remote.rs
if "$IRC11_VERUS" --cfg discard_observed_control --verify-only-module reply --verify-function consume "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.3==!abandon' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected discarding an observed result."

model=crates/verus-memory/irc11/worker_lease.rs
if "$IRC11_VERUS" --cfg weak_lease_control --verify-root --verify-function lease_visible "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures q[k].end.contains(clean)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a lease missing the prior cleanup."

model=crates/verus-memory/irc11/token.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg weak_token_control --verify-root --verify-function winner "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'q[k].end.contains(q[0].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a relaxed cancellation swap."

model=crates/verus-memory/irc11/worker_cell.rs
if "$IRC11_VERUS" --cfg cell_loss_control --verify-only-module projected --verify-function replace_owned "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq '*final(token).value()==$next' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing a slot during worker transfer."

model=crates/verus-memory/irc11/worker_result.rs
if "$IRC11_VERUS" --cfg keep_source_control --verify-root --verify-function transfer_credit "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==*old($c)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected keeping the source credit after a steal."

model=crates/verus-memory/irc11/worker_reject.rs
if "$IRC11_VERUS" --cfg reopen_worker_control --verify-root --verify-function accept_claim "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==if $closed' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reopening a closed transfer destination."

model=crates/verus-memory/irc11/worker_pick.rs
if "$IRC11_VERUS" --cfg miss_grants_control --verify-root --verify-function peer_attempt "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'Ok(Some(id))=>cas.is_ok() && peer_winner' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a steal grant on CAS failure."

model=crates/verus-memory/irc11/worker_offer.rs
if "$IRC11_VERUS" --cfg silent_offer_control --verify-root --verify-function offer_attempt "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'Ok(true)=>cas.is_ok() && !ticket' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected an unbooked successful transfer."

if "$IRC11_VERUS" --cfg unpin_offer_control --verify-root --verify-function offer_attempt "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'local ==> !rows(out.0).contains(id)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected offering a pinned worker entry."

model=crates/verus-memory/irc11/worker_priority.rs
if "$IRC11_VERUS" --cfg count_newest_control --verify-root --verify-function survivor_step "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'priority(m) ==> k<n' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected counting a newer removal as priority progress."

if "$IRC11_VERUS" --cfg miss_worker_control --verify-only-module reply --verify-function withdraw_before "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.3==match *old(worker)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a lost withdrawal wake."

model=crates/verus-memory/irc11/worker_withdraw.rs
if "$IRC11_VERUS" --cfg withdrawn_gate_control --verify-root --verify-function due_worker "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==Some(l.id)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected dropping a due worker ticket during withdrawal."

model=crates/verus-memory/irc11/worker_escape.rs
if "$IRC11_VERUS" --cfg alias_gate_control --verify-root --verify-function signal_both "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==(None,Some(byte))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected letting a retired signal republish a recycled slot."

model=crates/verus-memory/irc11/worker_horizon.rs
if "$IRC11_VERUS" --cfg one_short_control --verify-root --verify-function pending_cost "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'services<cost(initial)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected underestimating outstanding worker services."

model=crates/verus-memory/irc11/worker_rollback.rs
if "$IRC11_VERUS" --cfg skip_rollback_control --verify-root --verify-function reclaim "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'final(token).value().is_none(),out==Some(value)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected losing an unpublished worker cell during rollback."

fi
if [[ $share == even ]]; then exit 0; fi

model=crates/verus-memory/irc11/worker_owner.rs
if "$IRC11_VERUS" --cfg drop_pinned_control --verify-root --verify-function closed_pop "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'Ok(Some(id))=>out.0==pick::shifted' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected skipping a pinned head during owner shutdown."

model=crates/verus-memory/irc11/worker_sweep.rs
if "$IRC11_VERUS" --cfg restart_sweep_control --verify-root --verify-function sweep_probe "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures visited(s,view_after' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected restarting a closed-lane sweep."

model=crates/verus-memory/irc11/worker_snapshot.rs
if "$IRC11_VERUS" --cfg stale_compare_control --verify-root --verify-function no_drain_retry "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures !retry::missed(a)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a stale owner snapshot during exclusive drain."

model=crates/verus-memory/irc11/worker_seal.rs
if "$IRC11_VERUS" --cfg missed_seal_control --verify-root --verify-function refresh_seal "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures out==actual,out!=old' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected missing a seal after a failed CAS."
if "$IRC11_VERUS" --cfg missed_callback_control --verify-root --verify-function callback_reject "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Eq 'out\.[46]==if abandon' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected dropping the callback handoff observer."

model=crates/verus-memory/irc11/file_cas.rs
"$IRC11_VERUS" crates/verus-memory/irc11/file_credit.rs
if "$IRC11_VERUS" --cfg unchanged_gate_control --verify-root --verify-function attempt "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(frontier(*p,base,last+1,next))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a successful file CAS that failed to advance the phase."
if "$IRC11_VERUS" --cfg lose_reply_control --verify-root --verify-function settle crates/verus-memory/irc11/file_reply.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(frontier(*p,base,base+2,3u8))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reporting a lost reply as a completion."
if "$IRC11_VERUS" --cfg revive_control --verify-root --verify-function post_again crates/verus-memory/irc11/worker_reopen.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.0.is_none(),out.1.is_ok()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reviving an old signal during seat reuse."
if "$IRC11_VERUS" --cfg spurious_drain_control --verify-root --verify-function scan_loan crates/verus-memory/irc11/file_quarantine.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.is_ok() <==> terminal(events@,id,pending,armed)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected authorizing retirement from an unarmed drain."
if "$IRC11_VERUS" --cfg early_arm_control --verify-root --verify-function resume_scans crates/verus-memory/irc11/file_quarantine.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(terminal(initial[k].1@,id,pending,state(initial,k,queued)==Marker::Armed))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected accepting a drain before its SQ depth permits it."
if "$IRC11_VERUS" --cfg keep_payload_control --verify-only-module reply --verify-function 'Exit::destroy' crates/verus-memory/irc11/worker_remote.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'final(self).perm@.value().is_none()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected retaining a retired task body."
if "$IRC11_VERUS" --cfg mutate_write_control --verify-root --verify-function frozen_request crates/verus-memory/irc11/file_quarantine.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(holds(right,value))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected changing a submitted write image before retirement."
if "$IRC11_VERUS" --cfg omit_release_fence_control --verify-root --verify-function acquire_last crates/verus-memory/irc11/worker_arc.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out@@.contains(q[k].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reclaiming a worker payload without the final acquire fence."
if "$IRC11_VERUS" --cfg poll_rejected_transfer_control --verify-root --verify-function cancel_after_transfer crates/verus-memory/irc11/worker_arc.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(!run)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected polling the uninstalled task after synchronized closure."
if "$IRC11_VERUS" --cfg missing_implicit_release_control --verify-only-module counter --verify-function release_retained crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(w.len()<history.len())' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected omitting the implicit weak release from the dormant task history."
if "$IRC11_VERUS" --cfg early_upgrade_probe_control --verify-only-module counter --verify-function release_retained crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(observed==0)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected substituting a pre-release count for the synchronized upgrade probe."
if "$IRC11_VERUS" --cfg weak_credit_return_control --verify-only-module counter --verify-function release_credit crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(super::returned_bit(c,id))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a Relaxed lease return after transfer."
if "$IRC11_VERUS" --cfg double_release_control --verify-only-module counter --verify-function release_unit crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'frontier(*final(pt),base,last+1,(value-1) as usize)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected spending two counter units on a single drop."
if "$IRC11_VERUS" --cfg upgrade_zero_control --verify-only-module counter --verify-function acquire_ref crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(seen>0)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected reviving a retired worker using an old reference."
if "$IRC11_VERUS" --cfg forget_abort_wake_control --verify-only-module reply --verify-function pending_abort crates/verus-memory/irc11/worker_pending.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'due==Some(byte)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected dropping the abort wake after a pending poll."
if "$IRC11_VERUS" --cfg unbounded_pending_control --verify-root --verify-function outside_word crates/verus-memory/irc11/worker_pending.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures service_step(r,k)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected treating an unrelated queue word as pending progress."
if "$IRC11_VERUS" --cfg pool_early_control --verify-root --verify-function disconnected_pool crates/verus-memory/irc11/file_pool.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(delivered(scans@,(epoch*256+index) as u64,pending,queued))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected pooling a disconnected flight without observing retirement."
if "$IRC11_VERUS" --cfg steal_credit_control --verify-root --verify-function return_credit crates/verus-memory/irc11/file_credit.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(wake==*old(first))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected converting a selected pool grant to a free credit."

if "$IRC11_VERUS" --cfg leak_observer_control --verify-only-module counter --verify-function observer_lifetime crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(strong.size()==0 && weak_count.size()==0)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'iRC11 rejected leaking an observer after final release.'

if "$IRC11_VERUS" --cfg drain_protected_control --verify-root --verify-function activity crates/verus-memory/irc11/worker_interference.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(used.remove(id).contains(target))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'iRC11 rejected retiring the protected ticket during foreign activity.'

if "$IRC11_VERUS" --cfg omit_drain_control --verify-root --verify-function decode_move crates/verus-memory/irc11/worker_ordered.rs >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures final(foreign)@==moves(l.f,shard,l.put+1,k+1)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'iRC11 rejected skipping an ordered foreign drain.'

if "$IRC11_VERUS" --verify-root --verify-function no_new_debt --cfg fresh_debt_control crates/verus-memory/irc11/worker_debts.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(!(e is Retire))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'iRC11 rejected adding a retirement to a fixed worker roster.'

if "$IRC11_VERUS" --cfg abandon_clone_control --verify-only-module counter --verify-function clone_fanout crates/verus-memory/irc11/worker_count.rs >"$log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$log" ||
    ! grep -Fq 'assert(s.size()==wakes.len());' "$log"; then
    cat "$log"
    exit 1
fi
echo 'Rejected dropping an escaped waker clone from the allocation ledger.'

model=crates/verus-memory/irc11/worker_error.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" "$model" --verify-root --verify-function at_zero --cfg skip_latch_control >"$log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$log" ||
   ! grep -Fq 'ThreadView::contains_trans(before,exits.last(),a.end)' "$log"; then
    cat "$log"
    exit 1
fi
echo 'iRC11 rejected reading the failure flag without importing the last exit.'

# The worker experiment is test-only. Check its real atomic handoff
# independently of the opaque eventfd and thread-identity calls.
(
    model=crates/verus-memory/irc11/interrupt.rs
    "$IRC11_VERUS" "$model"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    mkdir -p "$tmp/crates/ritsu/src/io" "$tmp/crates/verus-memory/irc11"
    cp "$model" crates/verus-memory/irc11/queue.rs "$tmp/crates/verus-memory/irc11/"
    ln -s "$PWD/crates/verus-memory/proofs" "$tmp/crates/verus-memory/proofs"
    sed 's/!\$previous \&\& !\$local/!$previous \&\& $local/' crates/ritsu/src/io/interrupt.rs >"$tmp/crates/ritsu/src/io/interrupt.rs"
    if "$IRC11_VERUS" "$tmp/$model" --verify-root --verify-function exchange >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq 'out.0==if publish' "$tmp/log"; then
        cat "$tmp/log"
        exit 1
    fi
    echo 'Rejected suppressing the first remote interrupt.'
)

model=crates/verus-memory/irc11/worker_visits.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg skip_priority_control --verify-root --verify-function spend "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(a<b)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected charging a target probe without an oldest claim.'

if "$IRC11_VERUS" --cfg count_tail_head_control --verify-root --verify-function shifted_head "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'priority(head_mark(m)) ==> out<n' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected counting a tail removal toward owner FIFO service.'

if "$IRC11_VERUS" --cfg retire_before_first_control --verify-root --verify-function remains_live "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq '!g.states[n].draining' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected retiring the fresh occupant before first receipt.'

if "$IRC11_VERUS" --cfg discard_installed_control --verify-root --verify-function record_dequeue "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.0==slot ==> !out.2' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected discarding the newly installed slot on a live pop.'

if "$IRC11_VERUS" --cfg skip_merged_flag_control --verify-root --verify-function record_abort "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'ensures !out.1,out.0==old(job).unwrap()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected polling despite a merged abort on the installed slot.'

if "$IRC11_VERUS" --cfg deliver_expired_control --verify-root --verify-function record_late "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.1.is_none(),out.2 ==> upgrade' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected delivering the replacement ticket through a retired callback.'

model=crates/verus-memory/irc11/worker_reclaimed.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg release_before_move_control --verify-root --verify-function refused_offer "$model" >"$log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$log" ||
   ! grep -Fq 'task.body.is_none()' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected returning a failed admission lease before moving out its body.'

model=crates/verus-memory/irc11/park.rs
if "$IRC11_VERUS" --cfg timeout_ignores_signal_control --verify-root --verify-function timed_handoff "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.0==early,out.1==!out.0' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected a timeout reporting failure after consuming a racing signal.'

# Bind the Relaxed events below to both current registration backends.
python3 - <<'PY'
import runpy
scope = runpy.run_path("scripts/driver-token.py")
source = scope["IO"]
compact = scope["compact"]
scope["check_occupancy"](compact((source / "parker.rs").read_text()),
                         compact((source / "worker.rs").read_text()))
PY
model=crates/verus-memory/irc11/driver_token.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg drop_interrupt_control --verify-root --verify-function exchange "$model" >"$log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$log" ||
    ! grep -Fq 'assert(requested==(publish && value==PARKED))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected dropping the first interrupt after a successful owner park."
if "$IRC11_VERUS" --cfg ignore_rest_claim_control --verify-root --verify-function clear_rest "$model" >"$log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$log" ||
    ! grep -Fq 'assert(report==(owner==value))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected erasing an earlier owner's watchdog claim."

model=crates/verus-memory/irc11/driver_occupancy.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg forget_owner_cut --verify-root --verify-function owner_read "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'sample>=live' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected skipping the owner visibility cut for a private reactor.'

model=crates/verus-memory/irc11/vacancy_hint.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg only_two_counts_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'only_two_counts_control' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected restricting a Relaxed waiter observation to the two newest stores."
if "$IRC11_VERUS" --cfg always_stale_zero_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'always_stale_zero_control' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected treating every zero as stale after a ticket removal."
if "$IRC11_VERUS" --cfg skip_scan_fence_control --verify-root --verify-function scan_after_registration "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'ordered(waiter,publisher,load' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected omitting the ordering edge from the worker's pending scan."
if "$IRC11_VERUS" --cfg skip_refill_control --verify-root --verify-function publication_sample crates/verus-memory/irc11/worker_returns.rs >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'out.3+total==cap+1' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected failing to charge the replacement while older jobs remain."

model=crates/verus-memory/irc11/channel_hint.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg fresh_hint_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'fresh_hint_control' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected assuming a Relaxed occupancy hint is always fresh."

model=crates/verus-memory/irc11/ticket_gate.rs
for weakened in marks_set_relaxed marks_clear_release; do
    if [[ "$weakened" == marks_set_relaxed ]]; then
        anchor='assert(sends(events[publish]))'
    else
        anchor='assert(receives(events[retire]))'
    fi
    if "$IRC11_VERUS" --cfg "$weakened" --verify-only-module marks --verify-function erased "$model" >"$log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$log" ||
       ! grep -Fq "$anchor" "$log"; then
        cat "$log" >&2
        exit 1
    fi
    echo "Rejected missing publication or retirement visibility ($weakened)."
done

model=crates/verus-memory/irc11/poll_meter.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg missing_poll_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'frontier(*final(pt),base,last+1' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected a missing cooperative poll counter increment."
