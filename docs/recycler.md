# Recycler identity and lifetime

The [local executor](../crates/ritsu/src/executor.rs) reuses the allocations of
a finished task. The registry index, signal allocation and join allocation are
separate identities. No runtime generation counter is required.

## Intended properties

- Only an empty join enters the cache, so it cannot yield an earlier result.
- Admission requires unique signal and join ownership, at most 256 bytes for
  the join type and fewer than 256 existing entries.
- A retained waker, queued signal or still-live sender prevents immediate
  admission. The next task at the same index then uses other allocations, and
  the old signal fails the owner's pointer identity check.
- On a hit the signal is reused after a second uniqueness check. An
  incompatible result type drops the old join and uses a fresh empty one. A
  failed signal check replaces both.

## Evidence

The return and acquisition branches are finite owner-local code.
Verus can check their queue effects, identity choices and bound using
typed substitutes for handles. The results of Rc and Arc exclusivity
checks, type erasure and RefCell borrowing are library assumptions.

The [owner proof](../crates/ritsu/proofs/support/recycler.rs) runs with
`python3 scripts/vacancy-proof.py`. The script extracts both methods
from executor.rs and replaces library operations with explicit inputs.
It checks the two return decisions, including priority when there is
only one free entry. The active and deferred entries together never
exceed 256. On acquisition, only an exclusive signal can be reused and
only a compatible empty join can follow it. Controls bypass the delayed
and immediate return checks and the final acquisition check. No
assumption about subsequent worker placement is needed.

The tests `old_wakers_cannot_schedule_recycled_slots` and
`remote_wake_reaches_owner_and_stale_wake_is_inert` exercise the same-index and
cross-thread cases. Unit tests in the executor check the cache contents.

## Generated schedules

[Task properties](../crates/ritsu/tests/task_properties.rs) drive
the real local executor with shrinkable histories. One oracle tracks
task disposal, output ownership and the latest join observer after
each public step. It covers cancellation and withdrawal during a
poll on either side of a self-wake, plus detach and later delivery.
A second compares each owner tick with a FIFO of four live tasks.
Cancelling a resident triggers an immediate replacement once its
cleanup turn completes. Wakers from retired occupants remain usable
throughout the run. A third nests ticks to keep several leases live,
then checks reverse return order through self-wakes and cancellation.
These checks cover sequential owner operations
and explicit callback interleavings. They do not explore all
cross-thread schedules.

```sh
PROPTEST_CASES=10000 cargo +stable test --locked -p ritsu --test task_properties
```

## Reentrant receipt consumption

The local Sender may wake the joining task before returning from
publication. This is a finite operation on the real join slot. Verus
checks its result and callback selection under the assumption that a
live Sender blocks exclusive access to the Rc. Arbitrary callback code
and the standard library's reference counts remain outside the proof.

`publish_reply` follows success and cancellation through `join::finish`,
the `join::observe` call from Task polling and the recycler's checked
return path. The successful sender later offers a fallback cancellation
from Drop. The slot rejects this fallback whether it still holds the
result or the observer already took it. A nested observer receives the
result and leaves both recycler stores untouched. A control removes
the sender's exclusion. The Miri test
`deferred_observer_consumes_join_inside_sender_callback` consumes both
kinds of result from the callback and spawns a replacement before it
returns.

## Abandoning an unpublished or published result

The unregister path is finite as well. The checked withdrawal body
returns the old slot intact before its destructor runs. A second
unregister has no live handle. Before publication, withdrawal takes
the waiting observer and the sender recovers its result. After
publication, the sender takes the observer and withdrawal receives
the result. These two cases partition ownership without claiming
that arbitrary destructor code terminates. A mutation loses the
abandoned slot.

The Miri test
`deferred_observer_abandons_result_with_reentrant_panicking_drop`
withdraws before publication or from the publication callback.
The abandoned output schedules and ticks a nested job and panics.
The nested job runs once and the outer executor remains usable.

### Sparse teardown

The registry is exclusively owned while it is being dropped. A finite
sequence of occupied slots is enough to prove callback order and the
first unguarded panic. The filter iterator is projected to indexed
Option takes, preserving order. Production has no intermediate batch
allocation. Standard iterator semantics, arbitrary destructor effects
and unwind handling remain assumptions.

`selected_jobs` in [visits.rs](../crates/ritsu/proofs/visits.rs)
extracts each occupied slot and empties the registry.
`drop_registry` maps every live index to its callback in the
production batch proof, including the first eligible error and
the disposal of secondary errors. The temporal gate checks the
filter and unwind adapters and rejects a lost job. The sparse
teardown test combines vacant slots, stale signals, an unstarted
replacement and an older sleeper. A failure in the lower reused
slot wins and both jobs are destroyed. Finished joins retain their
own results.

## Notification and one delayed uniqueness check

The local and compact schedulers now insert under the same signal and
ready locks but return the notification to the caller. A consuming wake
releases its own Arc before notifying. A borrowed wake cannot release
the caller's Arc. The signal lock is released before either notification.
A spurious return still checks the protected queue. The shared return
helper and [probe proof](../crates/ritsu/proofs/root_probe.rs) preserve
the notification obligation. Drop order and OS wakeup are trusted.
The park Loom model includes a second publication before reacquisition.

The local recycler can withhold one empty, uniquely owned join and its
nonunique signal from the available list. Only a subsequent eligible
return retries the old signal's uniqueness. Failure drops the pair.
Success admits it to the list, with another uniqueness check on use.
A pending pair occupies one of the 256 places. It contains no future
or user result. This adds one optional pair of handles to the recycler.
The unit test `deferred_waker_requires_unique_ownership_at_later_return` checks
that a still-shared signal stays out. The proof above assumes the
exclusivity answer is correct at each of the three checks. The unit
test `deferred_observer_last_cache_place_rechecks_signal_before_reuse`
fills the cache to 255, retains or releases a real alias and acquires
the winning signal with a different join type. The test includes
an oversized join and a nonexclusive return between the two eligible
returns. The `last_place` proof allows any finite number of such
skips and covers both outcomes of the final exclusivity check.

`guarded_return` and `guarded_acquire` preserve one exclusion invariant
over arbitrary owner operations. A signal held by an escaped waker
may be deferred, but cannot enter the available list or reach the
next resident. This depends on fresh allocation and on the two
return checks rejecting a signal with an outstanding alias. The test
`deferred_observer_remote_alias_cannot_reach_later_residents` keeps a
waker on another thread through repeated same-index cancellation and
reuse, checking that each pending resident stays asleep.

### Remote publication through join

Run the [e2e binary](../perf/src/bin/e2e.rs) in release mode with
taskset on CPU 8 or CPUs 7 and 8. The shared Linux 6.18.64 host used
an AMD EPYC 9V74, rustc 1.101.0 and Tokio 1.55.0. A producer thread
gets its sender only after the child polls Pending. Each timer starts
before channel allocation and stops after the parent's join. The
bounded command channel and clock calls are common to all engines.
Allocation totals include producer startup, sample storage and the 32
warmup requests. Each measured round times 2,048 subsequent requests.

[Paired data](../perf/e2e.csv) alternate the new notification order
and the old order on a2e04df8 in new, old, old, new order. Ignore
round zero in each process. Single-CPU medians over 24 rounds follow
in microseconds. The Tokio column uses the new binary's control.

| Operation | Local old p50 / p99 | Local new | Compact old | Compact new | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| Send | 6.34 / 10.73 | 2.11 / 6.41 | 6.22 / 7.81 | 2.07 / 6.32 | 2.55 / 6.94 |
| Sender close | 6.34 / 10.77 | 2.11 / 6.45 | 6.20 / 10.88 | 2.08 / 6.44 | 2.54 / 6.73 |

Two-CPU placement was unstable. Even the Tokio send median shifted
from 19.80 to 3.13 µs. No speedup claim is based on that placement.
Exchanging the two channel implementations exposed an allocation cost
for local tasks using Tokio's borrowed wake. Their single-CPU median
rose from 4,237 to 6,614 allocations per send round. This motivated
the delayed uniqueness check. A separate [single-CPU rerun](../perf/e2e-retry-single.csv)
and [two-CPU rerun](../perf/e2e-retry-pair.csv) returned that median to
4,168. Local native send p50 was 2.10 µs on one CPU in the rerun.
The benchmark does not time abort or forced worker migration.
