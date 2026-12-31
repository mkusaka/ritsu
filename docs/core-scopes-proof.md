# New core: scopes, groups and reusable slots

**Expiry is not a join.** `Scope::close` closes configured rooms, not live tasks.
Dropping a scope clone does nothing. `Scope::over` reports the deadline even
if a child is still computing; `overdue` can name it. Dropping a group requests
abort without waiting. Only a successful drain should imply no outstanding
children. A stronger promise for all these exits would require a new API or a
change in behaviour, not a proof annotation.

## Obligations

T = production test, M = bounded schedule check, P = Verus on the named body.
An open row is not established by its tests. Paths refer to
[core source](../crates/ritsu-core-proto/src) and [tests](../crates/ritsu-core-proto/tests).

| Property | Production functions | Evidence today | What a hostile workload could cause if it fails |
| --- | --- | --- | --- |
| No forgotten child across entry, expiry, panic, abort, drop or shutdown | `Spawner::start`, `Limit::{enter,stop,leave}`, `Term::{enter,end,leave}`, `Rest::stop` | P serialized term maps, open through destruction; M `term_check`, T `scope::tests`, `limit` | Work runs beyond its accounting or escapes cancellation |
| No premature successful group drain; dropped waits keep children | `TaskGroup::{join_next,join_all}`, `JoinSet::join_next`, `Handle::drop` | P ordered drain on normal return; open on drop; M `group_check` (ready set), T `groups` | Caller reclaims resources still in use or hangs waiting for a lost child |
| Refusal returns the unpolled future and both places; no limit exceeded or credit stranded | `Scope::{try_spawn,reserve,charge,block}`, `Spawner::spawn_charged`, `Place`, `Permit` and `Charge` drops | P refusal routing and handoff, open room accounting; T `scopes`, `limit` | One client exhausts another's capacity or bypasses a quota |
| Inherited work shares the right term; cancellation and waiter delivery happen once in order | `Scope::current`, `Limit::stop`, `Term::portion`, `Over::{poll,drop}`, `Rest::finish` | P waiter transfer and cursor, open through abort delivery; M `term_check`, T `scopes`, `scope_time` | A nested task evades its limit or a waiter never learns of expiry |
| Supervisor terminates a run before restarting | `supervise::add_spawned`, `watch` | P run phases and restart budget, open through settlement; T `supervise`, `supervisor` | Two runs act on the same resource |
| Exactly one result receiver or disposer, including detached and aborted tasks | `Handle::poll_member`, `JoinSet::add`, `TaskGroup::join_next`, `DetachOnDrop::drop` | P receiver slot and both disposal decisions, [ready-set steps](proof-coverage.md#children-of-a-joinset); open through callbacks, identity and destruction; T `groups`, `rights` | Lost or duplicated completion, payload retained indefinitely |
| A slab never issues a live index twice | `Slab::{insert,remove,get,has_room}` | P insert/remove and mutable borrow under index bound; M `closing_check` indirectly | A stale removal or a new admission displaces another live task |

## Proof boundary

[Term proof](../crates/ritsu-core-proto/proofs/term.rs) checks the
[production maps and cursor](../crates/ritsu-core-proto/src/term/steps.rs).
`expiry` checks both orders. `retained` preserves an arbitrary child across
any number of late entries, repeated detachments and other retirements, then
returns it once. `waiter` checks replacement, cancellation on either side of
detachment and no replay. This requires distinct live header addresses,
one ticket per wait and fewer than `u64::MAX` tickets already issued when a
fresh one is needed. `scan` shows a still-listed key crosses the cursor once
and cannot remain ahead of a short final batch, given an ordered range prefix.
The nine [wrong rules](../scripts/scopes-proof.py) exercise these contracts.

**Open: expiry through retirement.** Stock vstd lacks native `Mutex::lock`,
guard and `BTreeMap::range` specs. A guard-access contract alone cannot
relate the map to the atomic: the stock atomic specs check legal orderings,
not the value observed. The end bit
must be stored under that lock before detaching; each entry and poll must
supply its locked observation. The coverage inventory now flags `end`'s
atomic store; `enter`, `leave`, `poll` and `drop` call checked map operations,
not checked wrappers. `portion` still supplies the range premise. Next: give
the lock an invariant tying the monotone bit to the maps, specify the range
iterator, then connect each returned reference to abort and the unique
retirement in `Header`. A scan assumes a single timer initiates it. An
aborted task may already be polling. Neither abort nor shutdown is a proof
of termination. Clock, allocation, library contracts, callbacks, unwind and
service remain [trusted boundaries](tcb.md).

## Ordered groups

[Ordered proof](../crates/ritsu-core-proto/proofs/ordered_group.rs) checks the
[production async loops](../crates/ritsu-core-proto/src/group/ordered.rs) for
arbitrary child futures. Append preserves the prefix. A returning `join_next`
reports None exactly on empty, otherwise removing just the head. The `join_all`
invariant equates the deque to the original suffix and the vector to the
sequence of received outputs. Their lengths sum to the initial count. The
last return leaves no handle and returns those outputs in order. Six controls
break insertion, emptiness, retirement, counting, order or final handoff.

## Result ownership

[Task rights](../crates/ritsu-core-proto/proofs/task_rights.rs) checks the
[receiver slot](../crates/ritsu-core-proto/src/task/rights.rs) used by `join`
and `unregister`. Starting with the unique matching `Side`, `wait` restores
one for the same cells on Pending or clone failure. `forget` restores it on
successful withdrawal. The other exits empty the slot and return exclusive
access to those cells' output. At detach the returned stage is present exactly
when DONE was set; at finish it is present exactly when HANDLE was clear.
Thus whichever of detach and finish comes second gets the disposal right.
Abort alone is not a take. Six controls lose a side, a raced output or a
returned disposal right. For a handle, the checked cell policy treats
`Some(waker)` as callable and `None` as absent; the policy is set at
construction, not assumed about arbitrary cell types.

**Open: callback, identity and destruction.** The smallest poll probe,
`cx.waker(); result.is_ready()` for `&mut Context` and `Poll<T>`, fails on
`Waker`, `Context::waker` and `Poll::is_ready` in pinned Verus. The ready-set
`Member` premise covers signal rights, not payload identity. The child queue
borrows the hand across the wait; its adapter contract supplies a matching
right only on a completed await. The FIFO proves head removal on return, not
the effect of dropping `Wait`. A plain `Drop`
probe with `if let Some(task) = self.0.take() { task.detach(); }` requires
`opens_invariants none`; even `Option::take` lacks that contract, and detach
needs a non-unwinding call through the task interface. Next carry one identity
from allocation through the key, callback, stage conversion and the saved
`Ended` mutex slot on a raced unregister. Prove transfer to the caller or
`discard`, including final Arc drop. Do not assume every added handle is
fresh: `detach_on_either_side_of_finish_and_join_after_take` inserts an
already polled handle. Its new entry yields cancellation, not another payload.
Eventual disposal also requires no leaked receiver and service of the task.

## Supervisor runs

[Run proof](../crates/ritsu/proofs/supervisor_runs.rs) checks the shared
[production transitions](../crates/ritsu/src/supervisor/restarts.rs) used
by `Group::start_due`, `Child::stop`, `Group::finish` and `History::next`.
Only Waiting can start. Cancellation moves Running to Stopping, not Waiting.
The client composes the steps over arbitrary finite sequences for one child:
starts minus ends is one in either occupied phase and zero in Waiting. Only
delivery of the outstanding end permits another start. A refused restart
ends that trace. The budget loop removes only an expired prefix and appends
exactly one timestamp iff the remaining count is below the limit, including
zero. These are decisions, not actual start times after backoff. A sibling
stopped for a group restart does not use its own budget. Six controls break
start exclusion, cancellation, shutdown, expiry, recording or the limit.

**Open: settlement before end delivery.** The client is not `run_with`'s
select loop. Even `fn convert<J>(f: fn(J) -> Result<Box<dyn Any + Send>, J>,
j: J) { let _ = f(j); }` fails on the function pointer in `watch`. Separately,
calling `&mut Box<dyn FnMut(()) -> T + Send>` as in the start table fails on
`dyn` with multiple traits. The proof cannot equate `runs.next()` with a
unique destruction of the same spawned task. `watch` awaits after requesting
abort; `run_once` can instead drop a run after the closing cleanup timeout
or a failing hook. Next carry a per-run retirement witness through the race,
panic containment and id dispatch, or establish that an unsettled exit cannot
restart. Shutdown cleanup is not itself a retirement witness.

## Reservation and refusal

[Reservation proof](../crates/ritsu-core-proto/proofs/scope_places.rs) checks
[production decisions](../crates/ritsu-core-proto/src/scope/places.rs).
`attempt` returns the original future on refusal, requiring permission to
start it only on admission and requiring the runtime to return its input on
its own refusal. `reservation` composes one arbitrary poll, handoff and both
consumers of a permit. A granted runtime seat wins even at expiry. While both
polls are pending the scope guard stays armed. Error leaves that guard alone;
success disarms it and the pair goes to spawn or drop, never both. Six controls
include offering a refused future, losing a seat and clearing the guard too soon.

`install_alarm` also checks that a late first alarm cannot displace a
successor. It returns exactly the losing value for disposal, cannot unwind
and opens no Verus invariant. A control reverses which alarm can replace a
live one. The lock, clock and actual drop after unlocking are outside the proof.

**Open: conservation across rooms and destruction.** Verus rejected the
`poll_fn` adapter (`PollFn` and mutable closure captures). The proof takes the
room answer, end poll and matching scope clone as inputs, not evidence of
available capacity. Next give the two polls a named future with a linear
receipt per grant; carry receipts through `Take::leave`, `Place::drop`,
`spawn_charged`/`no_seat`, `Header` retirement and `Charge::drop`. The room
lock and stock paths must conserve free, reserved and live units, including
bytes and blocking jobs.

**Open: nesting.** `limit_of` uses a `RefCell` in worker-local `CURRENT` or
thread-local `BLOCKED`, which the pinned verifier cannot represent directly.
Next specify the save, install and restore of the limit around each nested
`block_on`, including unwind, then relate the inherited `Arc` to the same
term at spawn. There is no automatic tree of separately constructed scopes.

## Slab: no live slot issued twice

[Slab proof](../crates/ritsu-core-proto/proofs/slab.rs) checks the
[actual vector and links](../crates/ritsu-core-proto/src/slab.rs). A ghost
sequence lists exactly the free slots without duplicates, in push order.
Every link points to the preceding slot and the head names the last one.
Empty establishes it. Growth, reuse, removal (including misses) and mutable
payload access preserve it. `insert` returns an index previously unoccupied,
installs the supplied value and preserves every other lookup. `distinct`
composes that operation with removal and replay while another slot stays live.
Six controls include reissuing the head and losing the rest of the free list.

The caller must keep the vector length representable as `u32` and have a
hole or room to grow before inserting. A positive `has_room` suffices. The
proof does not check that every caller does so, or that a caller cannot use
a stale index **after** removal and reuse. `iter` and the separate shutdown
proof's cardinality adapter are not part of this theorem.

## Reproduce

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/{term,ordered_group,scope_places,slab}.rs scripts/scopes-proof.py`
with the pinned Verus. For the receiver and supervisor also run
`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/task_rights.rs crates/ritsu/proofs/{children,supervisor_runs}.rs scripts/rights-proof.py` and
`cargo +stable test --locked -p ritsu --test supervisor`. `runtime-proofs`
includes the shared runtime roots; `library-proofs` includes the core roots
and both control scripts. For the bounded orders and native paths, run
`cargo +stable test --locked -p ritsu-core-proto --test term_check --test group_check --test closing_check --test groups --test scopes --test scope_time --test limit --test supervise`
and `cargo +stable test --locked -p ritsu-core-proto --lib -- scope::tests term::tests driver::tests`.

## Cases from the pinned implementations

- Tokio 1.55.0 `task/join_set.rs` keeps a pending child and removes only a
  ready one. Its `replace_parent_waker_drops_outside_lock` test and changelog
  #8554 prompted `term::tests::replacement_and_withdrawal_release_the_waker_outside_the_lock`:
  our waker destructor tries the term lock on both exits. No runtime nesting
  or timing is needed. Tokio-util 0.7.20 `task_tracker.rs` tests closed **and**
  empty with one word. A count would not identify overdue members here.
- Smol's async-executor 1.14.1 `spawn_inner` registers before schedule and
  removes on destruction. Async-task 4.8.0 `cancel` waits after asking for
  cancellation; changelog #119 records early return or hangs across panic.
  Keep the distinction between an abort request and an awaited outcome, not
  a second cancellation API. Slab 0.4.12 `try_remove` checks occupancy before
  linking a hole; the same double-removal case matters with our `u32` indices.
  These are source comparisons, not speed measurements.
