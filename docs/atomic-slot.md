# Atomic transfer slots

Use `Runtime::with_atomic_slots(workers, capacity)` for the experimental
inline admission cells. Existing constructors retain their storage policy.
The new backend shares atomic lane words, lease masks and the ticket
executor with `with_atomic_stealing`. It replaces the individual admission
seat's mutex with a checked in-place transfer. The future body and result
still have their own synchronization.

## Safety and progress

`verus_memory::AtomicSlot<T>` accepts ownership of one value. A push
claims EMPTY and a pop claims FULL. Both operations make a single CAS
to BUSY. Success uses Acquire, and failure uses Relaxed. The winner
replaces the owned Option and uses a Release store to publish the tag. No reference to the data is ever returned. A failed
push returns the value and a failed pop returns None. Failure can indicate
a competing operation, so None alone cannot establish stable emptiness.
A suspended claimant delays reuse of its one seat. No other seat depends
on its progress.

The only unsafe operations are the Sync implementation for Send payloads
and the [private replacement](../crates/verus-memory/src/atomic_slot.rs).
The winner exclusively owns an initialized, aligned Option in UnsafeCell.
The replacement moves the previous value out without invoking Drop.
Neither callbacks, destructors, user code nor fallible assertions occur
between the claim and the final store. Shared access never exposes T.
The final owner drops any remaining initialized value through ordinary
Rust field destruction. Unwinding outside a transfer cannot interrupt
a claimed transition.

The worker lease forbids two producers from writing the same seat. A
producer stages the job before publishing the lane ticket. A failed publish
leaves that producer responsible for cleanup. A successful ticket claim
identifies the unique consumer. The bit remains reserved until transfer
or retirement. The cell independently checks the tag, even if this higher
level protocol changes.

## Verification boundary

- [Concurrent proof](../crates/verus-memory/proofs/atomic_slot.rs) uses
  vstd atomic ghost state. EMPTY and FULL own the PCell permission with
  corresponding content. BUSY transfers it exclusively to the caller.
  A failed CAS never grants access. The winning caller restores the
  permission with the new content and receives the exact prior content.
- [Exclusive proof](../crates/verus-memory/proofs/exclusive_slot.rs)
  checks the exact before and after value for the lease holder, including
  the failed-push result. The [worker proof](../crates/ritsu/proofs/atomic_pool.rs)
  uses this specialization through slot staging and destructive take.
- Both harnesses match the [production transition](../crates/verus-memory/src/atomic_slot_steps.rs),
  including the orders, and instantiate the same public method bodies.
  They check permissions at SC cuts. The separate
  [iRC11 proof](../crates/verus-memory/irc11/atomic_slot.rs) takes the
  production orders directly from the transition. When a winning CAS
  reads a completed publication, the winner sees the prior replacement.
  This holds for FULL and for EMPTY, including reuse after rollback.
  A failed CAS changes no cell permissions or tag history. Weakening
  either successful acquisition or publication fails the visibility
  proof. Mapping Rust executions to these related cuts remains open.
  The replacement primitive is interpreted as PCell::replace. Its pointer
  representation, Sync boundary, compiler and standard atomics remain
  trusted. A local negative control that made push claim FULL instead of
  EMPTY failed the concurrent proof's exchange postcondition.
- Loom substitutes its checked UnsafeCell access for the raw replacement.
  The storage tests race publication and reuse. The worker tests cover
  closure against publication and competing owner and thief claims. Miri
  exercises the real replacement under strict provenance and Tree Borrows,
  including Send-only payloads, repeated reuse and destructor accounting.

## B55. Ordering comparison

The [round-trip runner](../perf/src/bin/slot_roundtrip.rs) performs 262,144
push/pop pairs per round, checking every returned word. Four release
binary pairs alternate the old SC implementation and the current one.
[Measurements](../perf/slot_roundtrip.csv) exclude round zero from each
median. Cell transfers took 4.50 ns per pair versus 9.71 ns before.
InlineQueue took 14.23 ns versus 19.25 ns. These local measurements
exclude contention, wakeups and thread scheduling.

## Earlier measurements

Run the release atomic_workers benchmark pinned to CPU 3. The
[same-process comparison](../perf/atomic-slot-worker.csv) rotates backend
order and uses nine warm rounds. Median nanoseconds per joined task follow.

| Workers and placement | Atomic lanes with try_lock | Atomic lanes with AtomicSlot |
| --- | ---: | ---: |
| 1 rotating | 293 | 297 |
| 2 rotating | 343 | 353 |
| 2 hot | 304 | 317 |
| 4 rotating | 594 | 626 |
| 4 hot | 549 | 547 |

Before adding the separate constructor, alternating builds used either
try_lock or AtomicSlot exclusively in the atomic backend. [Six pairs](../perf/atomic-slot-pairs.csv)
on CPUs 1–5 measured uncontended submission at 67.81 and 72.18 ns.
[Eight pairs per affinity](../perf/atomic-slot-isolated.csv) on CPU 3
and on CPUs 4–5 produced conflicting throughput results. The one-core
measurements show a small overhead on most placements. The multi-core
results are too variable for a promotion decision.

## B56. Exclusive transfers under weak memory

[The inline transport proof](../crates/verus-memory/irc11/inline.rs)
combines the tag history with RMW chains on two other locations.
Ticket publication and claim carry the FULL store to the consumer.
The producer retains that view when publication rolls back locally.
The mask return and next reservation carry EMPTY to the next producer.
Each chain can include unrelated updates by other workers.

Given a latest tag matching the expected state, the acquired view sets
a lower bound on the timestamp read by the slot CAS. The latest-store
property supplies the matching upper bound. A failed strong CAS would
have to read the expected value and reject it, a contradiction.
The result explains the exclusive callers' success assertions after
publication. Removing the latest-tag premise breaks both timestamp
equalities. The separate phase ledger supplies the ownership protocol.
The proof still assumes its correspondence to the observed tag history
and initial publication of the containing queue before its first use.

## B57. Deriving the latest-tag property

[The history proof](../crates/verus-memory/irc11/inline_history.rs)
starts with a singleton EMPTY history. The first producer must see this
state. Its BUSY RMW advances the timestamp by one. Publication after that
claim advances it again and establishes the latest FULL tag. Induction
then maintains the latest-tag property for arbitrary finite histories.
Each step carries a ticket chain, a mask chain or the rollback owner's
local view. Failed unrelated probes leave the history unchanged.

This removes the need to posit a fresh maximum timestamp for every
handoff. The history still assumes that the ledger assigns the correct
expected state and excludes interfering writes to the same cell.
Erasing the ordering from BUSY claim to publication fails the timestamp
proof. This is an iRC11 relation result using the observed CAS value.

## B58. Projecting the six ownership phases

Both storage backends' SC lease operations now prove the same
[phase relation](../crates/verus-memory/proofs/support/slot_phase.rs)
used by the [iRC11 induction](../crates/verus-memory/irc11/inline_phase.rs).
A consistent tag names an occupied slot exactly in Initialized, Published
and Claimed. For a probe starting at Reserved or Claimed the shared
relation determines the expected tag and the next occupancy. Thus each
projected strong CAS succeeds, including across histories interleaving
steps on other cells. Returning directly from Reserved to Free during
a successful push fails the occupancy assertion.

This checks histories projected from completed atomic transfers. It
requires those histories to carry the correct slot's ticket, mask or
rollback views. Constructing that projection from all Rust worker
interleavings remains an open refinement obligation.

## B59. Unique producer and reservation origin

A [shared predicate](../crates/verus-memory/proofs/support/slot_route.rs)
identifies a slot in the packed queue and the free mask. Its
[SC proof](../crates/verus-memory/proofs/slot_route.rs) equates these
tests with Published and Free in the six-phase ledger. Only live lanes
count. Affinity and closure do not change slot identity.

[The iRC11 origin proof](../crates/verus-memory/irc11/inline_route.rs)
finds the unique insertion responsible for a successful removal in any
contiguous modification sequence starting without that slot. Insertion
is the transition from absent to present. The slot must remain present
through every intermediate modification, excluding an old grant from
a prior cycle even if the complete word repeats. Given the publisher's
view at each insertion, the claim receives the matching view. The same
argument finds the free-bit return responsible for a reservation after
initial use. The initial free bits belong to construction. The per-grant
annotation with the slot publication and the completeness of the
modification history are still premises.

## B60. Following a grant through reuse

[The grant proof](../crates/verus-memory/irc11/inline_grant.rs) replaces
the separate list of producer annotations with before and after slot
snapshots at each word modification. Ledger transitions and a worker's
own publication order give the initial view. Pooled slots keep the same
tag until the corresponding claim. Induction over the intervening RMWs
then identifies the claim's exact tag. The resulting acquired view
excludes a false slot failure for both a ticket take and mask reuse.

Changing the pooled condition to preserve only the phase name breaks
that result. Loom now forces six pinned tickets and one stealable ticket
to race with a replacement. The same queue word can reappear with new
contents. A successful replacement must observe the prior consumer's
marker and the next thief must receive the new value. The projection
still requires complete RMW histories and stable pooled payloads.

## Private transport variant

InlineQueue uses an internal LeasedSlot wrapper whose field cannot be
accessed by the queue. Only this path swaps to BUSY under a unique
transport lease. The shared replacement and Release publication have
the same safety contract as the public operation. A swap observing a
wrong occupancy restores the old tag without touching the payload.
A swap observing BUSY leaves it for the current owner. The public CAS
operations do not expose or share cells with this private path.
See [private leased swaps](storage.md#b175-private-leased-swaps).
