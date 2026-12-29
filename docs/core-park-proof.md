# Can a worker miss work?

A token protects a worker once a publisher reaches its seat. That is only
one part of proving that every queued task gets service.

| Obligation | Production path | Evidence at baseline | Consequence of failure |
| --- | --- | --- | --- |
| A publication prevents sleep or leaves a call outstanding | `runtime::give` → `tell`, `Marks::take_asleep`, `Duty::park`, `Marks::{try_park,set_token,take_token}` | `watch.rs` proves duty with substitute marks; `runtime_loom` tests production races | A request can strand a worker indefinitely |
| Exactly one queue or hand owns each live runnable until poll or retirement | `push`, `push_woken`, `take_half`, `steal`, `hand_or_keep`, `distribute`, pinned push/pop | Runtime tests; task rights cover poll authority, not location | Lost requests or duplicate execution attempts |
| Free, stocked, reserved and held units sum to capacity; serve eligible waiters in order | `Room::{try_take,refill,settle}`, `State::serve`, `Take::leave` and drop | `room_check` and `room_loom` tests | Capacity bypass or starvation under cancellation |
| Each placement charges exactly one destination; no exclusive slot issued twice | `Batch::place`, runtime `place` | `proofs/place.rs` proves choice and saturating update, not reservation | Overcommit if a load estimate is used as a permit |

## Park: what one seat guarantees

[The SC induction](../crates/ritsu-core-proto/proofs/token.rs) calls the
[production operations](../crates/ritsu-core-proto/src/token.rs) on a mutable
word per location. In `marks.rs` those words are references to atomics. The
proof supplies sequential swap, strong CAS, load and bit operations, not a
second implementation of the protocol. Start at `arm` or a successful
`sees`. End at the worker's next `take`, including a timeout. Only that
worker parks and takes, and it does not rearm or clear its own bit during
this interval. Other seats have distinct bits.

1. A tell clears the bit and returns a wake obligation exactly when it
   was set. Repeated tells cannot erase the first obligation. Until take,
   a clear bit implies an outstanding call or a pending token.
2. A pending token prevents the park CAS. If the CAS wins, the first set
   requests a ring; subsequent sets coalesce. `no_silent_sleep` shows that
   a waiting worker after a tell has either a call outstanding or a ring
   requested. Take reports precisely a pending notification and resets the
   seat. A request does not imply that the ring has already run.
3. These are inductive steps for arbitrary SC interleavings, not a timing
   guarantee. [Ten controls](../scripts/token-proof.py) break registration,
   claim, observation, CAS, set, ring or consumption. `call_loom` races a
   claimant and an independent notifier with park and checks the ring count
   and event-queue destination. `runtime_loom` exercises publication. Loom
   checks actual SeqCst calls and routing in bounded executions; the relaxed
   pinned hint and the room's Acquire/AcqRel stock operations have no
   weak-memory proof here.

**Open: enqueue through physical wake.** A publisher between push and tell
still owes tell. We rely on a locked empty check, correct seat selection,
completion of calls, and delivery to the bell or event queue. The existing
`watch.rs` duty proof supplies its own marks, not these wrappers. A Verus
attempt at `has_work` stopped on `Mutex::lock`, `MutexGuard` and
`PoisonError`. Next, give the queue guard an ownership invariant that hands
one outstanding tell to the publisher on unlock and returns an empty
observation to the sleeper. Connect those resources to `watch.rs` and track
`make_bed` through `find` even when an old ring crosses a timeout.

## Placement: a fresh position in a batch

`place.rs` does not allocate task IDs. Workers can choose the same queue
repeatedly. The slot here is `(group, index)` before the batch is drained.
[Batch::assign](../crates/ritsu-core-proto/src/place.rs) executes the runtime's
choice and append. It updates one estimate with saturation and appends one
task at the old group length, leaving every other group unchanged.
[The induction step](../crates/ritsu-core-proto/proofs/place.rs) preserves any
previously occupied position and separates it from the new one. This holds
even at `u32::MAX` because the estimate is not the index. The caller supplies
one group per length and a valid optional home. The overwrite control in
[place-proof.py](../scripts/place-proof.py) clears a group before insertion.
This is not a proof about registry slots in the shutdown roll or the later
transfer of a drained group.

## Open ownership obligations

- **Queues.** `Queue::take` drains a prefix before a thief can lock its own
  queue. The conservation cut is the multiset of queued tasks plus in-flight
  groups, including a rejected handoff, `latest` and pinned queues. Verus
  rejected `VecDeque::drain` and its `Drain` type in the prefix transfer.
  Next specify ownership of the drain cursor and its unconsumed suffix,
  then prove `collect` transfers that prefix into the thief's hand and
  `hand_or_keep` consumes it exactly once. Replacing drain with repeated
  pops could change allocation and was not used.
- **Room.** A serve-loop attempt tracked free units and the equality between
  removed entries and wakers accumulated. Verus lacks `BTreeMap::first_entry`,
  `OccupiedEntry::get` and `remove_entry`. Next give the occupied entry a
  least-key and removal contract. Transfer the request size from free to
  served at removal, then from served to held or back to free on cancellation.
  Compose with `try_take` and `refill` using one balance for central free,
  stock, units in transfer, served and held. Require matched returns, no
  waiter-number reuse, and account for wrapping return counters in the
  double scan. `room_check` and `room_loom` are tests, not this proof.
  The close-versus-cancellation test drops a served waiter while a second
  waits. It checks one wake per waiter, settlement by grant or closure,
  zero units in use after return and no admission through a stopped part.

Allocation, standard collections and locks, compiler atomics, advancing
clocks, scheduling, kernel waits, and user poll, wake and destructor behavior
remain [trusted boundaries](tcb.md). No failure or unwind guarantee follows
from these proofs.
