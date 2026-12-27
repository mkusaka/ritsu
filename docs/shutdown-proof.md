# Bounded shutdown proof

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
exit. The worker must register before checking capacity and may release
the drain reservation only after the stop request. A single iteration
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
to scan again, not a counter of free seats.

The projected drain loop checks each register-before-observe edge and
returns an arbitrary successful seat reservation intact. A failed scan
is followed by the Bell decision. A separate ordering check requires
`stop` before the reservation is passed to its destructor. Negative
controls suppress registration, stop and the signal bit individually.
`refuse`, ticket creation, the clock and destructor invocation sites
are checked for source shape. Their effects, the seat scan and progress
across arbitrarily many iterations are outside this projection.

## Atomic drain feasibility

After the optimistic empty scan, a concurrent submitter may still win a
seat. The count check in each iteration of `claim_all` can be verified
against a duplicate-free batch of newly acquired leases drawn from the
current inbox. Equality to capacity must imply that the batch covers
every valid seat. A short batch must return the whole accumulated
reservation before advertising capacity. This finite obligation depends
on the lease API for the uniqueness and origin of issued seats. It does
not require a simultaneous atomic snapshot of all inboxes.

The script extracts the count check, return, publication and notification
order. It substitutes the length of a prefix and one fresh batch for the
flattened vector length. Both success and rollback preserve the precise
pair of batches at the ownership boundary. The successful branch also
passes the batch through the stop-before-release check. Negative controls
accept a short allocation or publish before the release. Destructor
effects and the number of actual signal recipients are not modeled.

The Loom vacancy test `graceful_drain_rechecks_the_last_release_after_a_refused_waiter`
runs the production queue and ticket with modeled synchronization. A
waiter notified by closure re-registers under its old key, then withdraws
while the last worker returns its seat. The draining thread must acquire
the seat before joining the worker. A condition-variable Bell stand-in
allows the model to deadlock if delivery or forwarding loses the signal.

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
