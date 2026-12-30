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

# The suite models runs the Loom part. The shards hold only what needs the weak verifier.
if [[ $share == all ]]; then
export CARGO_TARGET_DIR="${RITSU_MEMORY_TARGET_DIR:-$PWD/.tools/memory-target}"
manifest=crates/verus-memory/loom/Cargo.toml
cargo +stable fmt --manifest-path "$manifest" -- --check
cargo +stable clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
cargo +stable nextest run --manifest-path "$manifest" --locked

if [[ -z "${IRC11_VERUS:-}" ]]; then
    echo "Skipping iRC11. Set IRC11_VERUS as described in docs/memory.md."
    exit 0
fi
fi

if [[ $share != odd ]]; then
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

model=crates/verus-memory/irc11/file_progress.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg stale_gate_control --verify-root --verify-function progress "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(a.op.load_timestamp>time)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected replacing the initial file gate observation on retry."

model=crates/verus-memory/irc11/token.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg weak_token_control --verify-root --verify-function winner "$model" >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'q[k].end.contains(q[0].start)' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected a relaxed cancellation swap."

# Check the source ordering itself, including reads that do not see
# the most recent swap in the supplied modification history.
(
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    mkdir -p "$tmp/verus-memory/irc11" "$tmp/ritsu/src/sync" "$tmp/verus-async/src"
    cp "$model" crates/verus-memory/irc11/queue.rs "$tmp/verus-memory/irc11/"
    cp crates/verus-async/src/cancellation.rs "$tmp/verus-async/src/"
    python3 scripts/mutate.py crates/ritsu/src/sync/token_steps.rs "$tmp/ritsu/src/sync/token_steps.rs" \
        'flag.load(Ordering::Acquire)' 'flag.load(Ordering::Relaxed)'
    if "$IRC11_VERUS" --verify-root --verify-function read_any_cancellation \
       "$tmp/verus-memory/irc11/token.rs" >"$log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$log" ||
       ! grep -Fq 'assert(end.contains(msg))' "$log"; then
        cat "$log" >&2
        exit 1
    fi
)
echo "iRC11 rejected a relaxed subscriber load in the cancellation source."
fi
if [[ $share == even ]]; then exit 0; fi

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
if "$IRC11_VERUS" --cfg mutate_write_control --verify-root --verify-function frozen_request crates/verus-memory/irc11/file_quarantine.rs >"$log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$log" ||
   ! grep -Fq 'assert(holds(right,value))' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "iRC11 rejected changing a submitted write image before retirement."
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

model=crates/verus-memory/irc11/worker_error.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" "$model" --verify-root --verify-function at_zero --cfg skip_latch_control >"$log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$log" ||
   ! grep -Fq 'ThreadView::contains_trans(before,exits.last(),a.end)' "$log"; then
    cat "$log"
    exit 1
fi
echo 'iRC11 rejected reading the failure flag without importing the last exit.'

model=crates/verus-memory/irc11/park.rs
if "$IRC11_VERUS" --cfg timeout_ignores_signal_control --verify-root --verify-function timed_handoff "$model" >"$log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$log" ||
   ! grep -Fq 'out.0==early,out.1==!out.0' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo 'Rejected a timeout reporting failure after consuming a racing signal.'

model=crates/verus-memory/irc11/channel_hint.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg fresh_hint_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'fresh_hint_control' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected assuming a Relaxed occupancy hint is always fresh."

model=crates/verus-memory/irc11/poll_meter.rs
"$IRC11_VERUS" "$model"
if "$IRC11_VERUS" --cfg missing_poll_control "$model" >"$log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$log" ||
    ! grep -Fq 'frontier(*final(pt),base,last+1' "$log"; then
    cat "$log" >&2
    exit 1
fi
echo "Rejected a missing cooperative poll counter increment."
