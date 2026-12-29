# Can a worker miss work?

A token protects a worker once a publisher reaches its seat. That is only
one part of proving that every queued task gets service.

| Obligation | Production path | Evidence at baseline | Consequence of failure |
| --- | --- | --- | --- |
| A publication prevents sleep or leaves a call outstanding | `runtime::give` → `tell`, `Marks::take_asleep`, `Duty::park`, `Marks::{try_park,set_token,take_token}` | `watch.rs` proves duty with substitute marks; `runtime_loom` tests production races | A request can strand a worker indefinitely |
| Exactly one queue or hand owns each live runnable until poll or retirement | `push`, `push_woken`, `take_half`, `steal`, `hand_or_keep`, `distribute`, pinned push/pop | Runtime tests; task rights cover poll authority, not location | Lost requests or duplicate execution attempts |
| Free, stocked, reserved and held units sum to capacity; serve eligible waiters in order | `Room::{try_take,refill,settle}`, `State::serve`, `Take::leave` and drop | `room_check` and `room_loom` tests | Capacity bypass or starvation under cancellation |
| Each placement charges exactly one destination; no exclusive slot issued twice | `Batch::place`, runtime `place` | `proofs/place.rs` proves choice and saturating update, not reservation | Overcommit if a load estimate is used as a permit |

## Second pass: obligations before implementation

| Property | Production cut | Starting evidence | Failure |
| --- | --- | --- | --- |
| A transfer preserves the multiset of all queues, groups and hands, including refusal | `Queue::take`, `Locked::push_woken`, `place`, `hand_or_keep`, `steal`, `pop` | Placement proved, transfers tested; try vstd iterators with a drain contract | Lose a request or run one candidate twice |
| Unlock of a nonlocal push owes a tell; from an empty observation to take, a sleeping seat is covered through ring selection | `give`, `hand`, `has_work`, `tell`, `Marks::wake`, `find` | SC seat proved, guard and routing tested; try induction across guard and atomic steps | Indefinitely strand queued work |
| Constant capacity and ordered single service across cancellation, stop and restart | `State::serve`, `Take::leave`, `Room::refill`, `Part::clear`, `go_on` | Tested, not proved; try a minimum-entry contract and separate stock-word steps | Bypass a limit or starve the head |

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

### From an empty observation to a ring

The owner arms before looking. A negative answer under the lock means
that the actual queue, including pinned work and the latest slot, is empty.
A positive hint can only shorten this path. A successful external push or
batch issues one [publication](../crates/ritsu-core-proto/src/publication.rs)
under the guard. Rejection issues none. `after_unlock` consumes the guard
and returns the same destination. The length fits at construction and is
checked again before release, given space for the incoming work.

`token.rs` counts issued and outstanding publications. `begin` establishes
`Flight::valid` at an empty observation. `advance` preserves it across an
arbitrary push, batch, tell, park, call or ring before take. Its hands are
the actual `Queued`, `Wake`, `Ring` and `RingAt` results of the checked
steps; the proof client's vector collects outstanding returns, not copies
of the queue or additional runtime storage. Once any tell completes, the
bit is clear and a call or token covers all publications in that window.
A sleeper after a push therefore has an outstanding tell, a wake in flight,
or a ring requested. The [production routing steps](../crates/ritsu-core-proto/src/sleep.rs)
carry the worker through claim, set and the bed read. Seven more controls
break the unlock destination or one of these steps.

[The duty proof](../crates/ritsu-core-proto/proofs/watch.rs) connects the
guarded queue operations to a separate tracked debt per push. `covered_wait`
combines the wake and ring invariants: while a worker waits with queued
work, there is a tell, a wake, a ring awaiting its address, a ring for this
address or a completed ring. A late ring for a different bed does not pay
this debt. The client calls `Duty::tell` and `Duty::wake`; these use the
proof's tracked SC marks. The executable seat operations are checked
separately against SC words, not substituted for compiler atomics at run
time. [Source checks](../scripts/duty-proof.py) pin the connecting calls,
including the final branch to the event queue or the worker's bell. They
are not a proof of the entire driver. The cuts require the corresponding
worker lock and seat, normal return, and completion of outstanding calls.
Actual signal delivery and progress of the worker are outside the proof.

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

## Queue ownership

[The checked operations](../crates/ritsu-core-proto/src/runtime/queue.rs)
count occurrences of the runnable itself, not a task ID or a length hint.
The invariant is the sum of movable, pinned and latest-slot multisets plus
all local pinned deques, groups and hands. The roll is a separate set of
references, unchanged by these operations. An enqueue transfers one from
hand to queue, including when it displaces the previous latest wake. Pop
returns one to hand or proves emptiness. Steal and level remove a prefix,
possibly taking the slot too, and haul consumes that vector. Between locks
the caller owns the vector; there is no simultaneous two-lock requirement.

[The clients](../crates/ritsu-core-proto/proofs/queue.rs) compose those
transfers. A refused task remains the same task for the next attempt or
retirement. Refusal of a group leaves its whole vector untouched; keeping
it empties the vector into the owner's deque. The surplus path and the
placement drain partition the old deque. `Batch::scatter` maintains the
sum of the remaining iterator and all groups across `assign`, including
when the length estimates saturate. Other queues are an arbitrary frame.
`lifetime` takes an arbitrary next operation on any two queues, a pinned
deque, group and hand. The result preserves the entire inventory, including
any occurrence handed off to poll or retirement. That last occurrence
joins the immutable part of the frame. Induction from a unique occurrence
rules out both disappearance and a second such handoff before a new wake.
An in-hand occurrence cannot be popped again from a queue. This
is not the separate poll-authority proof, nor a guarantee that a worker
will eventually run a task. Rust moves, faithful lock and seat selection,
valid home indices, representable lengths, normal cursor consumption and
[std operations](tcb.md) are premises. The proof does not check task
creation, user callbacks or destruction. [Controls](../scripts/queue-proof.py)
also verify the optional slot build; the default root verifies FIFO.

## Room

### Stock and line obligations before the weak-memory check

| Property | Production cut | Starting evidence | If wrong |
| --- | --- | --- | --- |
| Free + low fields + transfers + reservations + held = capacity; `used()` stays in range | `Part::{take,clear}`, `Room::{refill,give_back_at,settle,used}`, `Stock::stop`, `go_on` | Locked debits proved; atomic values tested, not proved. Check the pinned weak RMW contracts first | A caller bypasses a resource limit or drains it permanently |
| A fitting head has a server, even during cancellation | `Take::{poll,leave}`, `Room::{give_back,settle,serve}` | Locked FIFO proved given valid tickets; stop versus return tested | A client can strand other requests despite available units |
| Close hands every registered waiter and observer to notification | `Room::close`, `Closed::poll`, `Later::run` | Tested in part; callback progress assumed | Shutdown can leave a client asleep |

[Locked service](../crates/ritsu-core-proto/src/room/line.rs) declines a
new request when closed, when anyone waits or when it does not fit. Each
iteration removes the minimum key, charges the exact request, records its
reservation and appends its waker. It stops at the first request that does
not fit. A [history induction](../crates/ritsu-core-proto/proofs/room.rs)
proves strict key order, correspondence of each output to the original
binding, disjointness from remaining waiters and the sum of debits. Leaving
removes a pending waiter or refunds a served ticket before running that
same loop. It requires the ticket's true size, disjoint sets and space for
the refund. The proof counts wake obligations, not calls into user code.
[Six controls](../scripts/room-proof.py) include a missing refund and an
exact-fit refusal.

The low 31 bits of a part hold stock. A test batch large enough to set
the stop bit broke accounting, even with a single caller. Halving the
maximum was not enough: three callers can miss before any refill takes
the lock. `Room::with_batch` now uses the production ceiling of 32 when
capacity alone does not bound the low field. The automatic batch and the
room's capacity are unchanged. The tests exercise these two cases, not
unbounded concurrent refills or returns.

**Open: the combined stock and line invariant.** The required sum is free
plus stock, transfers, served and held. In the pinned vstd, `std_specs/atomic.rs`
checks legal orderings but does not relate values of load, fetch-add, fetch-or
or weak CAS to the word. `atomic.rs` supplies value permissions for a different
wrapper with SeqCst operations. It cannot justify replacing the production
Acquire/AcqRel operations in a proof. The missing step is a value permission
for the actual part word at each successful update, including cancellation
racing stop and restart. Matched returns, ticket freshness, wrap of the
return count between scans, `Later` execution and delivery at close are not
proved by the locked result. `room_check`, `room_loom` and the restart test
exercise these paths; they are not that theorem.

Allocation, standard collections and locks, compiler atomics, advancing
clocks, scheduling, kernel waits, and user poll, wake and destructor behavior
remain [trusted boundaries](tcb.md). No failure or unwind guarantee follows
from these proofs.
