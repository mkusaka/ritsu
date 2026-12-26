# Atomic transfer slots

Use `Runtime::with_atomic_slots(workers, capacity)` for the experimental
inline admission cells. Existing constructors retain their storage policy.
The new backend shares atomic lane words, lease masks and the ticket
executor with `with_atomic_stealing`. It replaces the individual admission
seat's mutex with a checked in-place transfer. The future body and result
still have their own synchronization.

## Safety and progress

`verus_memory::AtomicSlot<T>` accepts ownership of one value. A push
claims EMPTY and a pop claims FULL. Both operations make a single SC CAS
to BUSY. The winner replaces the owned Option and performs an SC store to
publish the new tag. No reference to the data is ever returned. A failed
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
  including the SC orders, and instantiate the same public method bodies.
  The replacement primitive is interpreted as PCell::replace. Its pointer
  representation, Sync boundary, compiler and standard atomics remain
  trusted. A local negative control that made push claim FULL instead of
  EMPTY failed the concurrent proof's exchange postcondition.
- Loom substitutes its checked UnsafeCell access for the raw replacement.
  The storage tests race publication and reuse. The worker tests cover
  closure against publication and competing owner and thief claims. Miri
  exercises the real replacement under strict provenance and Tree Borrows,
  including Send-only payloads, repeated reuse and destructor accounting.

## Measurements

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
