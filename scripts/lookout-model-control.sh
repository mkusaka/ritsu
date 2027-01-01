#!/usr/bin/env bash
# The simulated runtime with the lookout has to find each way of helping that is taken out.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$PWD/.tools/lookout-model
rm -rf "$work/source"
mkdir -p "$work/source"
git ls-files -z -- Cargo.toml Cargo.lock crates examples perf | xargs -0 tar -c | tar -x -C "$work/source"
run() {
    (cd "$work/source" && cargo "+${BASELINE_RUST:-stable}" test --release --locked --target-dir "$work/target" -p ritsu-core-proto \
        --features replacement-candidate,ritsu-core-loom/lazy-role,ritsu-core-shuttle/replacement-candidate \
        --test runtime_shuttle -- --nocapture --exact "$@" >"$work/log" 2>&1)
}
reject() {
    local path=crates/ritsu-core-proto/src/$2
    python3 scripts/mutate.py "$path" "$work/source/$path" "$3" "$4"
    if run "$1" || ! grep -Fq "$5" "$work/log"; then
        tail -40 "$work/log" >&2
        exit 1
    fi
    cp "$path" "$work/source/$path"
    echo "Rejected by $1: $6"
}
asleep=a_task_queued_during_a_long_turn_is_rescued
busy=a_worker_that_is_always_busy_helps_a_blocked_one
naps=a_worker_that_naps_between_two_samples_helps_a_blocked_one
run "$asleep" "$busy" "$naps" || { tail -40 "$work/log" >&2; exit 1; }
grep -Fq '3 passed' "$work/log"
reject "$asleep" runtime/lookout.rs 'Work::Help => help |= bit,' 'Work::Help => {}' 'stuck: asleep ' 'the lookout calls nobody'
reject "$busy" runtime.rs 'if !owned && now >= own.patrol {' 'if false && now >= own.patrol {' 'busy turns and no help' 'a busy worker never looks'
reject "$naps" runtime.rs 'self.patrol(own, looked, idle);' \
    'if idle { self.patrol(own, looked, true); } else { own.patrol = later(looked, WATCH); }' \
    'ten naps and no help' 'a nap moves the deadline'
