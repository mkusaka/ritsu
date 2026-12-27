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
