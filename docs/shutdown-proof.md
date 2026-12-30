# Bounded shutdown proof

This page covers the present runtime. For the new core's `Stopping` phase,
see [shutdown decisions](task-core-shutdown.md#results-and-remaining-checks)
and [worker parking](core-park-proof.md#shutdown-at-the-park-check).

## Feasibility

At a locked snapshot of the worker exit flags, the deadline path of
`Exits::wait` must return exactly the running noncaller indices in
ascending order. The join predicate in `Runtime::finish` must select
exactly the stopped noncaller threads from that same snapshot. These are
finite claims about ordinary data. The projection can preserve the
source predicates and expand the filter and universal test to loops.
Empty, self-only and all-running populations must be included.

For graceful shutdown, a signalled Bell permits one retry and coalesces
further wakes while set. At an expired deadline with no signal it must
exit. The caller must register before checking capacity, and admission stays refused
until the stop request. A single iteration
and the ordering around it can be checked without a wall clock.

The mutex snapshot, correspondence of worker IDs to thread positions,
condition variable contract, thread cleanup, monotonic clock, notification
delivery and termination of callbacks remain assumptions. A worker may
exit after the snapshot and before its handle is detached. This is not
a proof of a hard wall-clock bound or of kernel thread termination.

## Snapshot checks

Run `python3 scripts/shutdown-proof.py` with `VERUS` set as in the
other runtime controls. The script extracts the filter, caller exclusion
and comparison inside `all` and checks the surrounding map and join
sites. The Verus expansion walks arbitrary flag vectors. Its prefix
invariant proves the returned indices are ordered, unique and complete.
Each index is joined exactly when it is neither running nor the caller.
Two negative controls remove the caller exclusion from each site.

The deadline and empty-report paths use the same snapshot. Diagnostics
labels, lock acquisition, actual handle consumption, elapsed time and
the descriptor count are outside these claims.

## Graceful drain

The same script checks Bell wake and one locked observation of its
predicate. A true bit wins even if the deadline has elapsed. It is
cleared on consumption. An unset bit requests another condition-variable
wait or ends the grace phase at timeout. Two wakes without an intervening
observation require only one retry. This is a level-triggered indication
to scan again, not a counter of free slots.

The projected drain loop checks each register-before-observe edge. It ends when
no task is left or the grace period is over. A failed scan is followed by the
Bell decision. Negative controls suppress registration and the signal bit.
`refuse`, ticket creation, the clock and the order of drain, `stop` and the
final wait are checked for source shape. Their effects and progress
across arbitrarily many iterations are outside this projection.

## Locked drain feasibility

The locked scan can be checked given one exclusive observation per
inbox, with no more returns than live reservations. The projected loop
should reach success exactly when every observed live count drains to
zero, while retaining all earlier guards through the final observation.
A two-inbox Loom check can exercise why the guard lifetime matters.
An unlocked sequential scan can appear empty as a reservation moves
from a higher index to a lower one. The mutex semantics and correspondence
between drained credits and actual returned reservations remain premises.

The script now extracts the scan body, `apply_returns` and
`release_live`. The projection supplies each locked observation as a
pair of counts and retains one zero-live guard per successful prefix
element. A mutation omitting the push must break the loop invariant.
`loom/tests/steal.rs` covers the higher-to-lower transfer with production
credit operations and gives a deterministic counterexample to separately
unlocking the inboxes.

## Shutdown comparison

Run `cargo run --release --locked --manifest-path perf/Cargo.toml --bin shutdown`.
One and four worker configurations alternate order across eight rounds.
The timer covers only `shutdown_timeout` with a generous 30-second limit.
The zero-task case immediately stops a new runtime, so it can include
unfinished startup. The loaded case waits for every submitted task to
enter its first poll. The last one may still be returning Pending.
Handles stay alive outside the timing window. Every body must be dropped
before shutdown returns. The harness checks the count even for Tokio,
whose shutdown call has no timeout result. Counts are process-wide
allocator deltas. The comparison excludes blocking tasks, callbacks
that never return and application I/O. It measures ordinary cleanup,
not behavior when the deadline expires.

The [Linux comparison run](https://github.com/mkusaka/ritsu/actions/runs/52032108005/job/160880807873)
completed 128 samples with all drop counts satisfied. Median elapsed
time in microseconds over eight samples per cell:

| Workers | Tasks entered | Tokio | Fixed |
| --- | --- | --- | --- |
| 1 | 0 | 40.11 | 35.31 |
| 1 | 32 | 37.02 | 36.48 |
| 4 | 0 | 84.46 | 90.47 |
| 4 | 128 | 85.50 | 69.86 |

In both loaded cases median stop-time allocations were one (32 bytes)
for Tokio and zero for Ritsu. Empty cases include startup
work on the worker threads. These exploratory shared-host results do not
establish latency guarantees for steady traffic.

## Shutdown during an I/O callback

A worker polling its own reactor can synchronously run user code during
a busy turn. If the callback waits until a bounded shutdown has already
reported that worker, no subsequent executor tick should start. A
post-service check of the local close bit is verifiable before the tick.
The check must preserve the existing turn count and the park protocol.
A timeout racing a later operation can still overlap a poll. The test
must distinguish a callback delivered on the owner from fallback service.

Closing the inbox wakes the root future of the worker, and the executor polls a
woken root before any task. The root then observes the closed inbox and leaves.
One gap remains: the executor also looks at its queue between a root poll and
the task that follows. If a callback blocks there, that one task is still polled. The worker
driver owns a private wake token, so consuming a thread park token in a callback
does not consume this notification.

`scripts/drive-proof.py` checks the service decision of a turn and projects the
closed check after a steal. `io_driver.rs` uses a busy owner and a loopback event. A helper delivery
retries the setup. An owner delivery holds the callback until the worker
is reported abandoned and then checks that the self-waking task was
cancelled before its next poll.

The countdown client extracts `TURNS` and `Poller::turn`, replacing
the checked service entry with its counter reset. Starting from any
legal phase, each window of 255 returning turns enters service at least
once. A park that actually serves may reset the countdown earlier.
Returning early on a pending token takes the same decrement as a busy
turn. A control hides a due service from its caller. The bound counts
turns, not elapsed time, delivered events or individual task polls.

## Saturated admission before shutdown

A nonblocking submission visits the workers one by one. A steal during that visit
can move the last free slot behind it, so an exact fill can observe Full. The
benchmark uses `spawn_wait` before measurement with a
single 30-second admission deadline. All 128 tasks remain movable on
the stealing workers. Shutdown timing still starts after all first polls.

The [corrected shared Linux run](https://github.com/mkusaka/ritsu/actions/runs/52038347701/job/160901004033)
completed all 128 distinct samples. Median shutdown time in microseconds
across eight samples per cell was as follows.

| Workers | Tasks entered | Tokio | Fixed |
| --- | --- | --- | --- |
| 1 | 0 | 50.51 | 44.80 |
| 1 | 32 | 35.77 | 37.69 |
| 4 | 0 | 115.23 | 97.11 |
| 4 | 128 | 95.25 | 90.04 |

For both loaded configurations, median stop-time allocations were
zero for Ritsu and one for Tokio (32 bytes). Variability between these
runs prevents a performance ranking.
