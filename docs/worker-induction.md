# Worker ownership under interleaving

## Verification decision

An inductive safety claim is feasible for the fixed-placement and locked
stealing workers. The existing Verus inbox lemmas describe each admitted
identity, and the shared local state transitions account for ticket,
poll and destruction rights. Quantifying over a map of workers and one
record per job avoids fixing a particular pair or order of actions.
The proof can check the exact serialized state changes after successful
admission, claim, transfer, cancellation, polling and shutdown.

At every cut a held reservation belongs to exactly one inbox. Unclaimed
jobs are queued at their home worker. A local claim or steal installs
one owner and consumes that queue entry. The owner is fixed from then
on. Cancel requests can race queued, claimed and running work. A closed
worker cannot accept new reservations. Destruction invalidates all poll
rights and releases the reservation. Consumed identities cannot reenter
the system. Pending returns are counted at logical release, before the
next protected capacity check.

The assumptions are linearization by the existing ordered mutex pair,
identity-preserving queue removal, generation freshness, exclusive owner
callbacks and Rust destruction semantics. Progress requires returning
polls, destructor completion and fair worker and wake service.

## Checked obligations

[The fleet proof](../crates/verus-async/proofs/fleet.rs) checks an empty
fleet, preservation for an enabled step and induction over every prefix
of a finite enabled trace. Each action gives its own preconditions.
A close changes one worker. A transfer changes two inboxes and one record.
All other jobs must remain associated with the right queues. Unsuccessful
attempts and unrelated program steps can be omitted from this projection.

`move_credit` calls the production `transfer_live` and checks both physical
counts against the updated worker map. `abort` calls `disarm` and returns
the displaced registration. `no_reuse` rules out duplicate admissions
and repeated release, preserves the owner of a started job, and makes
destruction, publication and consumption monotone. A request suppresses
a later user Begin. A poll already authorized can finish. Local steps
use the existing task rights proof, including a separate retirement
transition during shutdown. No new runtime transitions or proof axioms
are needed.

The theorem assumes that physical operations refine the stated actions.
It covers all interleavings of those actions. It does not prove every
Rust instruction implements an action or give a liveness guarantee.

```sh
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs --verify-only-module execution --verify-function preserve --cfg forget_thief_control
```

The second invocation must reject a transfer that leaves the source
in the job record. It fails when checking queue and owner agreement.

## Callbacks of a successful steal

A successful steal runs both vacancy callbacks after unlocking the inboxes. A
callback may block while bounded shutdown reports that worker abandoned.
Dispatch rechecks the destination's closed flag after a successful transfer and
before installation. The `checked_transfer` cut of `scripts/drive-proof.py`
follows the guard and the exact uninstalled payload to the Stop boundary. An
ordinary local dequeue and an unsuccessful probe skip this extra lock. Removing
the guard must fail verification. The regression in `tests/spawn.rs` holds both
workers until the timeout, with one blocked inside the notification for the
stolen job. Neither that job nor any executor installation of it may precede
cleanup. The check does not prevent shutdown racing a later event between
installation and a tick.

A worker with stealing asks for another scan after every admission, even when
its own queue had no successor. The check extracts this condition too.

## Abandonment after ownership transfer

`execution::abandoned_transfer` checks the closed-destination branch
with the fleet invariant. Here Install means the reservation moved to
the thief, before executor installation. After a destination Stop,
Release must account for the credit at that worker. The source remains
one credit lower, the destination returns to its former count and a
second Release is disabled. Retirement leaves one cleanup right and no
poll or ticket rights. Finishing the waiting slot transfers its exact
observer and installs the supplied cancellation once.

The proof uses the actual `transfer_live`, `release_live` and `finish`
operations. The counter decrement represents accounting for this one
return. The runtime can defer that decrement and drain other credits
together. The connection from the projected post-callback guard to
this particular Stop, identity of the dropped job, completion of user
destructors and eventual wake delivery remain assumptions.

`callback_interval` permits any finite enabled trace while the stolen
entry is inaccessible inside a callback. Other jobs can take arbitrary
steps, including refilling the source. This job can receive an abort
request and workers may stop. The new owner and the fresh, unpolled
rights must persist. A closed destination cannot reopen in that interval.
`retire_after_callback` then discharges the credit at the current
destination count, even if unrelated jobs changed it during notification.
Exclusive access to the held entry and consistency of the initial
installation remain premises.

The settlement uses `resolve_pair` with an unpolled worker route.
`consume_abandoned` runs the production `observe` transition, preserving
the exact observer and cancellation value. A second internal probe sees
only Taken. This second probe is a proof check, not a second public
join. The negative controls in `scripts/e2e.sh` withhold the destination
return or permit concurrent release while the entry is still held.

The production callback test also holds the thief before installation,
refills the source, and requests abort through a separate handle.
The victim stays blocked until the stolen job resolves. A stale abort
must preserve the replacement task, which then runs at its pinned owner.
This checks the abort branch without stopping either worker.

`callback_interval` also propagates any abort request inside the
interval to its last state. Starting from those held rights,
`abort_held` checks the physical ticket's enqueue and claim cuts,
excludes user Begin, and accounts for a single destination release.
It preserves an arbitrary different record and its worker, including
a job admitted at the original source during the callback. The Wake
label on enqueue and claim selects the existing queue-transition
alternative, not another invocation of user code.

The separate `unstarted_abort` client in `completion_queue.rs` follows
the actual disarm, begin decision, paired withdrawal or publication,
and receipt release. It tracks three independent typed allocations for
the handle, observer and cancellation outcome. A retained joiner
receives the value. Withdrawal takes the observer and forces publication
to return its payload. Both branches recover all three permissions with
no armed worker. This models resource identity at the transitions. It
does not establish the concrete layout or allocator behavior of Arc.
