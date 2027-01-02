# Keep opt-in runtime recording below the paired CPU ceiling

- Board ID: `paced-runtime-recorder`; latest stage: Parked · diagnostic only.
- Rounds: 4; latest result: ARM64 HTTP reached 1.0655× with sampling and locks off.
- Next: Keep sampled diagnostics opt-in and locks off; disable recording for ceiling-sensitive workloads.

## Round 4, 2027-01-03

**Plan:** Avoid a shared lock lookup when there are no observed holds; same paced workload and 1.05× CPU rule.

**Do:** [run 53324240996](https://github.com/mkusaka/ritsu/actions/runs/53324240996); [final verdict](https://github.com/mkusaka/ritsu/blob/7986fd8cde5396d26236df937010e148730429a0c641377cae454ab4db7d9eff/docs/runtime-debug.md#paced-linux-verdict-at-105).

**Check:** On ARM64 HTTP, sampling cleared one of three hosts with or without locks; sampled CPU reached 1.0655× without locks and 1.0880× with locks.

**Act:** Use sampling with locks off for diagnosis only; leave recording off where the ceiling is required.

## Round 3, 2027-01-03

**Plan:** Compare lock modes; add one application mutex acquisition per HTTP reply to every arm.

**Do:** [run 53316250077](https://github.com/mkusaka/ritsu/actions/runs/53316250077).

**Check:** Sampled ARM64 HTTP reached 1.0525× without lock recording; full recording with locks reached 1.1777×.

**Act:** Keep lock recording separate; skip empty tracker lookups and rerun.

## Round 2, 2027-01-03

**Plan:** Use a 2 ms slot per eight-peer burst; require <1% late slots and keep the prior CPU and duplicate bars.

**Do:** [run 53306137001](https://github.com/mkusaka/ritsu/actions/runs/53306137001).

**Check:** Full recording missed all workload/architecture groups; all 12 sampled task-only cells passed.

**Act:** Recheck task-only and lock modes separately.

## Round 1, 2027-01-02

**Plan:** Compare full and one-in-ten recording with feature-off in the original closed echo and HTTP bursts; duplicate spread <5%, client share <85%, CPU ≤1.05×.

**Do:** [run 53299809911](https://github.com/mkusaka/ritsu/actions/runs/53299809911).

**Check:** Every cell was client-saturated at 99.93–100.00%; no pass or miss.

**Act:** Pace the client rather than relax the gate.

Archived branch evidence: `origin/exp/runtime-debug` at [`7986fd8c`](https://github.com/mkusaka/ritsu/commit/7986fd8cde5396d26236df937010e148730429a0c641377cae454ab4db7d9eff).
