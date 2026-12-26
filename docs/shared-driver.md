# Shared driver checks

## Verification decision

The selected-driver implementation coalesces inner wakes, prefers the
previous driver, and forwards an unconsumed notification on withdrawal.
The historical wake-all argument cannot justify this behavior. A finite
protocol check against the reviewed Rust statements is feasible without
changing the implementation. Track three live identities, the waiting
set, pending callback deliveries, the selected observer, the last driver
and any in-flight poll. Three identities permit withdrawal followed by
a second handoff, competing drives and re-registration while busy.

Check every reachable state, including arbitrary repetitions. A wake
during a poll must select its driver until the poll finishes. If a
notification remains and a waiter exists, there must be a selected
live observer with a pending delivery. Completion must account for all
registered observers, including any already selected callback.
This bound does not establish arbitrary-clone correctness. Mutex
linearization, reliable callback delivery, eventual service or drop,
normal return from user code and unbounded identity assignment remain
assumptions. The model can guide a later unbounded Verus proof.

## Running the check

Run `python3 scripts/shared-driver.py` from the repository root. It uses
the same normalized body extraction as the future set checks. The
checker compares the relay, registration, drop and publication cuts,
then explores the transitions until there are no unseen states. Six
source controls remove selection, selected-ID clearing, drive, batch
dispatch and both panic isolation boundaries.
Three model controls remove driver preference, forwarding on withdrawal
and the terminal batch.

The model uses three distinct IDs available from the start. Not polling
an ID until later represents delayed subscription. Each ID can be
withdrawn once. A poll may be unsolicited. Each selected callback stays
due until a poll or withdrawal, even when another clone takes the drive
first. The terminal check considers all non-driver registrations in one
detached batch at publication. Interleavings after publication and failures during
delivery are outside this check. This is bounded model checking and a
source comparison, independent of the earlier wake-all proof.

The integration case `shared_turn_survives_merged_aborts_a_self_wake_and_tail_reuse`
in `crates/ritsu/tests/ticket_executor.rs` fills a physical ticket word
with real Shared observers. Successive aborts suppress polling and
transfer the pending turn. The survivor self-wakes inside its poll.
The test counts the exact owner ticks through final publication to a
second observer and then delivers old wakes after slot reuse.

## Terminal self-wakes

A final inner wake can select the current driver just before completion
or panic. Forwarding that turn on withdrawal invoked an arbitrary
observer before detaching the remaining waiters. An observer panic
could skip the terminal batch and even replace a child's panic.
Terminal publication now detaches the whole batch without forwarding
a turn. Each callback runs under the existing batch unwind guard,
including disposal of the driver's registration. On success the first
callback panic propagates after all deliveries. On child failure the
original panic takes priority. The regression
`a_terminal_self_wake_cannot_strand_clones_or_hide_the_original_panic`
in `crates/ritsu/tests/future_set.rs` covers both outcomes. The model
checks the delivery set. It assumes the unwind behavior of the guards.

## Arbitrary waiter maps

A local invariant over a real BTreeMap is feasible without modeling
either mutex. The cut starts after locking and ends before callback
delivery. A notified relay either has no remaining waiters or has
selected a removed registration. While a driver owns a poll, it is
registered before a wake and selected afterwards. A different ID may
register or leave in either state. Leaving a selected turn forwards
the notification exactly when another registration is present.

`crates/verus-async/proofs/shared_driver.rs` checks these actions for
arbitrary callback values and map sizes. The source checker compares
five normalized executable bodies with the current Rust. It moves
the driver's membership query out of the match guard, lowers Boolean
take and replace to a checked two-assignment helper, and projects the
fallback through the same minimum-key iterator as waiting spawns.
The key-order argument uses the standard iterator specification. An additional mutation removes selection from
the checked body.

The proof requires serialized access and a distinct busy registrant.
It checks driver priority and the minimum remaining key when that
driver is absent. Callback invocation and the combined mutex protocol
remain assumptions.
The older wake-all liveness argument still does not apply here.

## Final owner cleanup

A destructor panic while leaving a relay can unwind through the last
shared handle. If a pending future or cached output also panics in
Drop, a second unwind can abort the process. On an unwinding final
drop only, the core moves its state out through exclusive mutex access,
leaves the inert panic marker and destroys the old state under the
existing isolation helper. An ordinary final drop still propagates
destructor panics. Tests cover both a failing registration followed
by a failing pending child and an owner unwind through a cached value.
The source control checks that the isolation boundary remains in place.
User destructors and panic behavior remain outside Verus.

## Terminal map and callback ownership

The real visit loop can be reused because terminal publication extracts
a complete BTreeMap before invoking any callback. The projection lowers
take to swapping with an empty map. For the standard map iterator we
require a strictly increasing sequence containing every detached key
and its exact callback once. Given this iterator contract,
`terminal_batch` applies the same visit loop as `run_batch`. Every
registration has a corresponding invocation record, including the
driver whose registration is destroyed. The retained failure is the
first eligible failure and later failures are disposed. Catching an
unwind, callback behavior and the map iterator contract are trusted.

## Conditional service of a selected turn

Each subscription consumes a fresh u64 ID. The number of unused IDs
plus the live count therefore cannot increase. A selected observer
that drops instead of polling decreases this sum. The verified
BTreeMap operations supply the selected turn after an inner wake and
transfer it on withdrawal. A pending driver return also decreases a
separate phase component. The verus-tla client in
`temporal/shared_driver.rs` uses this rank to reach a claim, terminal
publication, or the absence of any remaining registration. A control
permits forwarding without charging the departed ID.

This claim applies to a selected wake. It requires well-accounted IDs,
service of a busy driver, eventual poll or withdrawal of a selected
observer and an execution refining these relay transitions. It does
not require FIFO selection. It does not guarantee progress for a clone
that indefinitely retains a turn or never registers.

The `subscribe` client also checks the concrete successful ID update.
The source guard maps the locked counter to an exclusive reference and
the successful expect to unwrap. Increasing the issued and live counts
together preserves the score. The proof excludes exhausted ID space
and mutex poisoning.
