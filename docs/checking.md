# Checking concurrent operations

## What the author writes

Start with a [test](../crates/ritsu-check/tests/locks.rs) and a small
[sequential model](../crates/ritsu-check/src/spec.rs). `Spec::step` gives
the result and next state, or `None` if the call must wait. Specify the
queue rule, effects of cancellation and what an unpolled waiter can hold
where they differ from the defaults. `Generate` supplies initial states
and operations. [Subject](../crates/ritsu-check/src/subject.rs) starts the
real calls. Test the model too: a permissive answer can hide a fault.

List the public types and their tests in [concurrent-types.txt](concurrent-types.txt).
The [inventory check](../scripts/concurrent-types.py) scans selected files in
both `ritsu` and `ritsu-core-proto` (`core/`). Use `check TEST::NAME` or
`none YYYY-MM-DD reason`. Passing this check does not establish coverage
of every operation.

## The checker

The [search](../crates/ritsu-check/src/checker.rs) tries orders consistent
with the recorded intervals. An asynchronous call can have separate events
for entering a line, taking effect and leaving. The search caches the
explained events together with the model state. It needs one explanation,
not a unique order. Exceeding 2,000,000 search steps panics rather than
accepting an inconclusive run. [Why this checker](record/checking.md#the-checker).

### Futures that are only kept

A caller can keep a pending future without polling or cancelling it. Model
what remains available to others rather than assuming that a wake releases
a reservation. See the [kept-future tests](../crates/ritsu-check/tests/kept.rs)
and [examples](record/checking.md#futures-that-are-only-kept).

## How production code takes part

The [model packages](../crates/ritsu-check/models) compile runtime sources
with a model selected at build time. The [derived checks](../crates/ritsu-check/src/derive.rs)
include sequential programs, native threads, bounded Loom exploration and
sampled Shuttle schedules. They do not exhaust all workloads or verify
unsubstituted OS calls. See the [build rationale](record/checking.md#how-production-code-takes-part).

Run `cargo +stable test --locked -p ritsu-check --test locks` for one
target. To replay a generated failure use its exact test filter and
`RITSU_CHECK_SEED`; preserve `RITSU_CHECK_STALLS=1` for stalled orders.
`RITSU_CHECK_SCALE` increases the sample count, not the search limit.

## A whole scheduler from one seed

The [simulation](../crates/ritsu-check/src/sim.rs) uses Shuttle workers,
in-memory sockets and a clock moved by the test. A seed controls scheduling,
events and faults. Optional [stalls](../crates/ritsu-check/src/stall.rs)
hold back one thread while others advance. This is not a latency test.

`Clock` counts turns even without a deadline to advance to. In [the 29 December run](https://github.com/mkusaka/ritsu/actions/runs/52441039174),
`RITSU_CHECK_STALLS=1 RITSU_CHECK_SEED=20816008180 cargo test -p ritsu-core-proto --test hostile_shuttle -- --exact the_driver_hides_no_task`
failed at 4,000 turns. Counting turns until `Clock::stop` with the job's features
`lazy-role,ritsu-core-shuttle/lazy-role` gave 442, 1,189, 5,045 and 462. The check now stops at
8,000. Reaching that bound calls for a longer replay, not a conclusion about deadlock.

### Code of the user that stops

A waker or its destructor can block. [Native thread tests](../crates/ritsu-check/tests/hostile_threads.rs)
stop callbacks and check which unrelated work still runs. For `RwLock`,
[cancelling a queued writer](../crates/ritsu/src/sync/locks.rs) now wakes
newly admitted readers **before** retiring the old observer. The opposite
order in the [record](record/checking.md#code-of-the-user-that-stops) was a
bug. See the [handoff regression](../crates/ritsu-check/tests/cancel_wake.rs)
and [shutdown exceptions](runtime.md#shutdown-with-a-deadline).

A [rendezvous receive](../crates/ritsu/src/channel/rendezvous.rs) clones the
polling waker even when an offer is ready. A raw waker can run a destructor
on **each** clone, not just the last reference. The tests stop that destructor:
a budget yield must already have released the channel lock, and an accepted
send must already have received its wake. Worker eviction also calls wakers
in sequence: a stopped timer cannot delay the preceding reader notification,
but a stopped reader can delay timers. Neither test assumes parallel callbacks.

## Does it find faults?

[Failures and counterexamples](record/checking.md#does-it-find-faults)
show what particular models and schedules caught. A passing history says
nothing about schedules that did not run.

### Verifier controls

`bash scripts/check.sh io-controls` runs independent scripts in the proof
worker pool. Set `RITSU_PROOF_JOBS=1` for serial diagnosis, or pass one
script to `python3 scripts/run-proofs.py scripts/http1-control.sh --fresh`.
Each script owns its scratch tree. It edits production text, runs Verus and
checks the expected diagnostic again even on a cache hit. A successful
verification of a mutant, a missing diagnostic or a solver resource limit
fails the suite. The runner prints the failing script's log and waits for
its siblings. The positive roots still run without the mutation filters.

### Mutations on a push

The [stable suite](../scripts/check.sh) checks the inventory and mutation
accounting. The [deep workflow](../.github/workflows/deep-checks.yml)
runs partitioned mutations and swaps neighbouring calls. The swap tool skips
`tests.rs` and `*_tests.rs`: changing the test schedule does not test the
production callback order. Unexplained survivors fail the
[gap check](../scripts/mutation-gaps.py); accepted ones
need a reason in [mutation-gaps.txt](mutation-gaps.txt). See the
[original costs](record/checking.md#mutations-on-a-push).

### Callback order results

The [Linux recount](https://github.com/mkusaka/ritsu/actions/runs/52549651883)
noticed 82 of 181 swaps (45%), 13 by a hang. Of the 99 survivors, 98 were
[known](mutation-gaps.txt) and one was new. Only timeouts with an unfinished
test count as hangs.

| Configuration | Viable | Detected | Of which hung | Survived |
| --- | ---: | ---: | ---: | ---: |
| Default, all seven parts | 168 | 74 | 10 | 94 |
| Inline readiness and test clock, two files | 13 | 8 | 3 | 5 |

These are runs, not distinct defects. The jobs overlap, and repeated source
lines can share an inventory key. The failure logs confirm that the
[rendezvous test](../crates/ritsu/src/channel/rendezvous.rs) caught all four
`send_guarded` swaps. The [clock test](../crates/ritsu/tests/test_clock.rs)
caught the `resume` swap in both the default-labelled and feature jobs.
A build without `test-clock` omits that code.

The new survivor moved `Runtime::drop`'s worker joins before `answer_waiters`.
A worker can be waiting for an admission callback, and draining the threads
also makes the subsequent nonempty check false. After the recount, the
[shutdown test](../crates/ritsu/tests/observer_order.rs) was extended to keep
the only worker in a poll until the callback releases it. The reversed order
failed locally at the guard timeout; the original passed. This does not
change the recount totals.

### The fault that is none

A test can require an internal wake that the channel contract does not
promise. See the [retry example](record/checking.md#the-fault-that-is-none)
and [current rules](fair-queue.md).
