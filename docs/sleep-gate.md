# What holds up a precise timer?

## Alarm coverage

**The previous trial did not fix the audit finding.** At `0fe551e5` an
outside minimum called a worker, but a worker registering a foreign timer
could still mistake a remembered, cancelled minimum for a timed wait. In
[the flipped regression](../crates/ritsu-core-proto/tests/lookout.rs) from
`4eebd5f3`, the lookout is in a callback, both workers have parked, then
one registers a 20 ms alarm and blocks. With the stale deadline it got no
wake for one second (exit 101). With the repair a sleeper delivers the wake
both with and without that prior deadline. This is a test of service while
the callback is blocked, not a latency measurement.

`covers` accepts a committed event wait or a timed lookout wait that owns
an early enough deadline. `leave_wait` clears the latter before callbacks.
`follow` still remembers the next minimum, but remembering alone cannot
suppress attendance. [Loom](../crates/ritsu-core-proto/tests/lookout_park.rs)
races registration against returning to a timed wait under the gate. The old
predicate fails the call-or-wait assertion (101); the new one passes.

Limit each gated scan to **32 removals per store**, including rescue, sweep
and departure from the event wait. With two workers and an outside store
that is at most 96 removals per shared driver. A single global allowance
could repeatedly bypass another store. Republish the first remaining key
before unlocking and retain the use credit. After an alarm callback check
the regular patrol time before taking another batch. Normal delivery outside
the gate still drains all due entries. [The 33-tie schedule](../crates/ritsu-core-proto/tests/timers_loom.rs)
races a later insertion against the first cut and checks both minima and
final token release. The old tied-key control also ran outside a Loom model
when included by the integration binaries (101); run it inside Loom instead.

Reproduce each named test with `cargo +stable test --locked -p ritsu-core-proto
--features replacement-candidate --test BINARY NAME -- --exact`:

| Binary | Name | Exit after repair |
| --- | --- | ---: |
| `lookout` | `a_blocked_alarm_callback_still_lets_later_timers_call_a_sleeper` | 0 |
| `lookout_park` | `a_callback_is_not_a_wait_even_with_a_remembered_deadline` | 0 |
| `timers_loom` | `a_full_gate_batch_preserves_the_next_due_key_and_its_credit` | 0 |
| `timers_loom` | `a_tied_or_later_key_is_not_known_to_be_detached` | 0 |

These are bounded schedules and a native test. [The store contract](core-timers-proof.md#from-a-due-position-to-a-request)
does not prove driver progress, publication refinement, a time bound on lock
acquisition or allocation, or termination of user callbacks.

## Screen fixed before dispatch

Timerfd is the working clock. [Decision 0506](sleep-parts.md#ten-host-results)
(0501 at `0fe551e5`) still rejects that build. Compare against **both precision and cost**: Tokio batches
these 1 ms sleeps roughly **1.1 ms late** at small populations; low CPU per
sleep alone does not buy the same service. At 100, present Ritsu is the better
target: .708 / .670 µs CPU with 31 / 16 µs p99 lateness (x86-64 / ARM64).
See [the Linux, Tokio and Go paths](sleep-floor.md) and the [prior controls](sleep-parts.md#echo-attribution).

At most two free `prototype.yml` dispatches, `groups=[]`, `checks=false`,
`replacement_pilot=sleep-gate` then, only after that diagnosis, `sleep-store`.
Five GitHub Ubuntu 24.04 jobs per architecture, stable 1.101.0, two workers
and disjoint physical client CPUs. Use [the harness](../perf/sleep_gate.py)
with the [same slopes, steady windows and help fixtures](sleep-parts.md#rules-fixed-before-the-five-host-pilot).
Take within-host medians, divide within host, then take the five-host median.
Report maxima too. Require every pair; one retry only for invalid echo,
counted echo or depth windows. Log invalid attempts. Never repeat a valid
window. Do not use traced or instrumented samples for timing.

1. Echo first. Base `8e048a96`, previous `0fe551e5`, trial `5b101231`.
   On bursts compare `poll` (remove outside-poll singleton wake offers) and
   `quiet` (remove those in polls too). Both leave spawn and pre-turn offers
   alone. They are **negative controls**, not repairs: a forwarding callback
   may block. Predict fewer traced futex calls from `poll`; a further decrease
   with `quiet` implicates poll wakes. Use existing scheduler counters in a
   separate process. Repeat all four 5,000/s cells twice in reverse order for
   base and trial with present and Tokio timing controls. Check one-worker
   depths 83 and 125 twice with `depth_ok`. For causal evidence only use the
   [duplicate spread rule](sleep-parts.md#rules-fixed-before-the-five-host-pilot);
   an unreplicated crossing does not establish equivalence.
2. Then run three rounds at one and 100. `group` lets only the next blocking
   wait on the same worker group a still-future deadline up to **20 µs** after
   detaching a timer-only batch. No early fire, spin, change to the stored key
   or suppression of remote rearming. `local` uses existing `spawn_local` on
   the worker running each launcher; `both` combines them. This pins the task,
   **not** timer service, and cannot replace movable tasks that need help.
   Predict fewer timerfd arms from grouping and fewer peer wakes from affinity.
   Compare steady syscall categories and thread CPU/switch deltas in a separate
   1.8 s interior of a 2 s untraced window. Per-thread snapshots are not causal
   wake edges. Reject an improvement that costs precision.
3. Only then, at 10,000, collect three native and steady rounds and separate
   1,999 Hz software DWARF samples, 200 turns per task. Attribute insertion,
   removal and ARM outlined helpers by caller, not symbol name alone. Retain
   unresolved stacks and compare to disassembled direct branch sites. A static
   site is not a dynamic count, and samples do not price a replacement tree.

**Adoption is stricter.** No worse than base in each cell (cost and p99 ≤1,
rate ≥1; show worst lateness separately), serial p99 <30 µs, ≤2.7 calls per
1 ms sleep, ≤6.8 per HTTP request on the ported adapter, zero lost and every
adjusted held p99 ≤3 ms in all 15 shapes. Keep [the written gates](task-core-swap-checks.md):
echo CPU <1.03 against present and Tokio; depth CPU and p99 <1.03 and rate
> .98 against each. No relaxation of the other echo, depth, load or help
rules. Two processes and five hosts cannot qualify a replacement.

**Overlaps from the common moving base.** With `exp/tokio-burst-gap` at
`a74f9ceb`: the `Shared::schedule` current borrow and pop/retirement in
`runtime.rs`, `scripts/duty-proof.py`, both pilot workflows and the idle note.
With `exp/stage2-attribution` at `82368961`: `runtime/lookout.rs` (its test
module, our gated collection), `prototype.yml`, the timer proof page and now
`runtime.rs` (its external `Spawner` placement), `perf/baseline.py` (its
client PID trace hook) and `probe.rs` (its swap launcher, our sleep fixture).
Both also touch atomic inventory, decisions, guide, principles and progress.
Preserve both sets of controls. Reuse `count_sample` / `scheduler_counts` and
`socket_calls.counts` as in the burst experiment, its disassembly check, and
stage 2's per-thread snapshot and software stack recording. No new runtime
counters or repeated serial role tracing.
