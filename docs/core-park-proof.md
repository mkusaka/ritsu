# Can a worker miss work?

A token protects a worker once a publisher reaches its seat. That is only
one part of proving that every queued task gets service. Where a wake is skipped because of a
value read elsewhere, [the audit](core-skipped-wakes.md) names who is responsible.

| Obligation | Production path | Evidence at baseline | Consequence of failure |
| --- | --- | --- | --- |
| A publication prevents sleep or leaves a call outstanding | `runtime::give` → `tell`, `Marks::take_asleep`, `Duty::park`, `Marks::{try_park,set_token,take_token}` | `watch.rs` proves duty with substitute marks; `runtime_loom` tests production races | A request can strand a worker indefinitely |
| Exactly one queue or hand owns each live runnable until poll or retirement | `push`, `push_woken`, `take_into`, `steal`, `hand_or_keep`, `distribute`, pinned push/pop | Runtime tests; task rights cover poll authority, not location | Lost requests or duplicate execution attempts |
| Free, stocked, reserved and held units sum to capacity; serve eligible waiters in order | `Room::{try_take,refill,settle}`, `line::release`, `Take::leave` and drop | `room_check` and `room_loom` tests | Capacity bypass or starvation under cancellation |
| Each placement charges exactly one destination; no exclusive slot issued twice | `Batch::place`, runtime `place` | `proofs/place.rs` proves choice and saturating update, not reservation | Overcommit if a load estimate is used as a permit |

## Second pass: obligations before implementation

| Property | Production cut | Starting evidence | Failure |
| --- | --- | --- | --- |
| A transfer preserves the multiset of all queues, groups and hands, including refusal | `Queue::take`, `Locked::push_woken`, `place`, `hand_or_keep`, `steal`, `pop` | Placement proved, transfers tested; try vstd iterators with a drain contract | Lose a request or run one candidate twice |
| Unlock of a nonlocal push owes a tell; from an empty observation to take, a sleeping seat is covered through ring selection | `give`, `hand`, `has_work`, `tell`, `Marks::wake`, `find` | SC seat proved, guard and routing tested; try induction across guard and atomic steps | Indefinitely strand queued work |
| Constant capacity and ordered single service across cancellation, stop and restart | `line::serve`, `Take::leave`, `Room::refill`, `Part::clear`, `go_on` | Locked prefix proved; stock-word steps tested | Bypass a limit or starve the head |

The steal-buffer trial reserves outside the victim lock, then `take_into`
transfers into the empty buffer. `keep` empties it into the thief queue
before the offer or another callback. The [queue proof](../crates/ritsu-core-proto/proofs/queue.rs)
checks this collect/deliver multiset cut and FIFO insertion at `keep`.
Its controls reject dropping a collected prefix or rotating the retained
buffer. The delivery source guard pins the lock boundaries and offer
order; neither check verifies the allocator. For a custom large haul a
failed capacity check drops the lock before reserving and retries from the
queue's new state.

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
An offer is withdrawn only after the matching locked observation of zero
movable work; clearing the offer bit does not itself prove the queue empty.

### Scheduler mark transitions

[The production SC steps](../crates/ritsu-core-proto/src/mark_steps.rs)
run in the [word client](../crates/ritsu-core-proto/proofs/scheduler_marks.rs).
The role and watcher claim only a zero word and encode the worker plus one;
a failed claim preserves the incumbent. Ending writes zero. The proof
client issues the one matching release right on a successful claim and
consumes it when ending. `watch.rs` checks that the duty caller reaches
that end only from the corresponding place. The runtime does not store
proof tokens. It relies on native SeqCst operations and on the field and
worker connections checked in [duty-proof.py](../scripts/duty-proof.py).

`clear_asleep` and `stay_awake` clear only their own sleeper bit. `set_deep`
and `clear_deep` set or clear only their own deep bit. `aim`, `stop_search`
and `clear_searching` change only the designated search bit. `count` and
`uncount` change the limited count by one; `try_uncount` requires a positive
expected count and subtracts only on a match, otherwise returning the
observed count unchanged. `add` and `remove` change the source/timer count
by one. The unconditional arithmetic is exact modulo pointer width; the
duty invariant and distinct caller credits supply the non-wrap conditions.
`set_resting` writes the encoded owner, `clear_resting` clears it, and
`take_resting` clears it and decodes exactly the prior owner, or returns
None for zero. [Controls](../scripts/gapclose-control.py) cover every
shared operation, including setting or clearing unrelated worker bits.
These claims do not prove delivery after a mark or acquisition fairness.

### Foreign-thread park token

[The locked token](../crates/ritsu-core-proto/src/park_token.rs) keeps a
wake posted before `park`; only false-to-true requests a condition-variable
ring. A true check consumes it once and returns; false goes back to waiting.
[Meter](../crates/ritsu-core-proto/proofs/foreign_park.rs) bounds the prefix
of checks by one plus condition-variable returns, counting spurious returns
as well. Progress is conditional: the first check after a posted wake
consumes it (one parker); the mutex and condition variable must let that
check run. This is not a bound on external false wakes, time, poisoning or
OS delivery. The controls break storage, the ring decision, and consumption.

### Timer registrations and the role

`Duty::park` takes the role before `try_park` and keeps it through token
consumption. The [watch proof](../crates/ritsu-core-proto/proofs/watch.rs)
now checks `Duty::waiter` with an optional tracked borrow of the holder's
`Me`. With a queue place, `read_role` agrees with the shared places inside
the atomic invariant: the role word is exactly that worker plus one. With
no borrow, the read makes no promise about who stays. The wrong subtraction
is rejected by `python3 scripts/duty-proof.py`.

For an uninterrupted wait this gives the callback contract for [timer
coverage](core-timers-proof.md#coverage-through-a-wait). A wake before the
park CAS prevents it; a wake after it owes a ring or coalesces. A delayed
wake can address the old holder, but its successor takes the role **after**
publication and scans anew, even if the worker number repeats. A nonblocking
look does not sleep. With no holder, `used` and `attend` cover the need to
look, not a particular alarm. Checked addition uses a finite, refundable
registration credit; the native driver must supply a distinct credit for
each live or provisional timer or source. The lookout is not a substitute for a missing wake of the current queue
waiter. A shared adaptive runtime may instead [schedule timer-only service](task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base)
when no worker holds that role and the lookout has published a timed wait.
The alarm enrollment and short-wait decision share the park gate. That
protocol is modeled separately, not included in the queue-waiter theorem.
The source checks pin the add, retry, fresh scan and fallback calls; they
do not transfer the tracked borrow between proof roots.

### Attendance across callbacks

`watch.rs` does **not** prove [attendance across two blocked wakers](https://github.com/mkusaka/ritsu/blob/475e3e17/docs/audit-candidate-3.md#attendance-invariant).
Its `Sleeper::deliver` contract starts after the role is released. It neither models
the lookout calling user code nor obliges the adapter to call `attend` again. No duty
transition or theorem changed. `scripts/duty-proof.py` pins the prototype
callback paths, delivery, poll and retirement rechecks, and their role or search
release. The same script checks the public adapter when present and rejects
planted deletions there. A passing link is not a proof that the adapter
implements the model.

In [lookout_park](../crates/ritsu-core-proto/tests/lookout_park.rs), Shuttle tests
both callback orders. A held event role or search, and independently an empty
sleeper set, can refuse a call. A late sleeper rechecks and claims the free role.
A worker check removed at delivery, poll or retirement leaves an already parked
sleeper stranded if the lookout's earlier call was refused. Removing the late
lookout call also strands it. The retirement case assumes a peer at its retirement
park; the model does not derive that from global shutdown. These SC schedules
model a call as ending the idle interval, not kernel delivery, and assume the
fresh scan after transferring a deferred alarm.

A nonblocking look or search need not cross the gate on release. These rely on the
SC order: if the worker reads the old false flag, its SC load must precede the
lookout's SC fence following the true store. Its earlier SC role/search release then
precedes the lookout's attendance loads. A successor holder owes the same check.
The gated Loom test needs no fence in the model. The separate ungated search
litmus models the real SC search RMW with a Loom fence on the worker side
(Loom alone weakens SC atomic accesses). Removing only the lookout's fence
admits both stale reads there. This isolating test is not a weak-memory proof
of the complete runtime or of the model abstraction.

Native tests in both cores also block a destructor from a retired scoped task's
forgotten observer while the lookout is in a callback; a remaining worker serves
the timer. They test shutdown completing after two blocked callbacks return. The
retired-scope case does not force a nonblocking look to release its role immediately
before the destructor, and the shutdown case assumes callbacks eventually return.
Progress also requires scheduled helpers, lock service and rings.

## Rest and rescue on the shared event queue

The lookout is not a worker seat. The `asleep` bits cannot count sleepers
for this purpose: a publisher can claim one before the worker sees its
ring. Instead `Asleep::new` enters a separate gate before `Duty::sleep` or
`sleep_at_end`. Their common `deliver` asks `kept` exactly once, after
`leave` but **before** any callback. This ends the interval, including on
an unsuccessful park. Thus collecting at zero intervals cannot steal a
park ring. Other workers can still make nonblocking looks. The worker
watcher, role and token rules above do not change. With `adaptive-lookout` at the default
interval there is no worker watcher, see [who helps](#who-helps-a-task-behind-a-blocked-turn).

[The induction](../crates/ritsu-core-proto/proofs/lookout_park.rs) calls
[the production transitions](../crates/ritsu-core-proto/src/runtime/arming.rs).
Start with no sleepers, no quiet credit and no indefinite wait. For any
number of workers in range and any legal next step:

* An unnotified indefinite wait implies `resting`, which implies quiet
  credit and all workers asleep. Only two all-asleep samples with no
  intervening departure allow rest. Departure erases credit even if the
  worker sleeps again before the next sample.
* The first departure from rest returns a signal obligation. While all
  workers are awake, the lookout is running or limited, or a wake is owed
  or requested. The same gate spans the rest decision through atomic
  unlock-and-wait and the departure through `notify_one`. No second
  departure can see rest cleared before the request. Stop also requests a
  wake, is irreversible and excludes further collection.
* Collection requires zero sleepers and equality of **every** sampled turn.
  This is a decision at a sample, not exclusion of concurrent progress:
  relaxed reads can lag, a counter can wrap, and a worker can return during
  dispatch. There is no lock across user code. The first sample after
  startup or rest is only a baseline for I/O collection.
* With `adaptive-lookout`, a mixed sample with an observed awake owner and
  movable work cannot enter rest. If the turn matches, it requests help and
  refreshes the selected fast budget. A changed turn consumes the current
  tick; only a slow look can add a fast confirmation. With saved credit an
  existing held tick can come earlier: `held_pair` checks 750 + 150 µs of
  requested waits for a funded head followed by a retry. The witness takes
  both samples and confirms a persistent observed stall within two fast
  intervals if at least two held ticks remain, or a slow plus a fast interval
  at any cadence. A quiet sample can demote the last fast tick without
  suppressing all-awake I/O collection at equal turns. First departure still
  requests the wake. The elapsed time can only reduce the remaining hold;
  an expired hold takes a fast baseline only if the elapsed rest pays for it.
  See the [budget and temporal properties](lookout-budget.md).

[Controls](../scripts/lookout-control.sh) break the production contracts.
[Separate Loom and Shuttle schedules](../crates/ritsu-core-proto/tests/lookout_park.rs)
race two departures with registration at demotion, including lost signals
if the gate is split. They also race a departure with the last fast tick
and take the slow sample, fast confirmation and help at unchanged turns.
They model wait registration and sample order, not the kernel or elapsed time.
The [simulated runtime](#one-task-behind-a-blocked-turn) runs this clock thread. The
general Loom models omit it, because Loom has no time. Pairing the
adapter calls, locking, sampling and actual notification remain
[assumptions](tcb.md#shared-queue-lookout). Eventual visibility of an unchanged
turn and a movable hint, progress of the sleeper and the steal under its
queue lock, and return of foreign callbacks are still premises. Neither a
running callback nor an OS thread is proved to finish within 20 ms.

### Linking candidate observations

`python3 scripts/premise-links.py watch` checks bodies sliced from the actual
candidate source (60 verified items in this cut). The
builder and `lookout_watches` expressions prove that owned queues and the
shared adaptive default both set `Duty.watched` to false. The old theorem
about keeping a limited watcher is vacuous there; the non-vacuous obligations
below concern the separate lookout and worker patrols.

- `Locked::has_offer` can withdraw only after the physical `Queue::movable`
  count is zero and requests withdrawal for that guard's worker. The actual
  `pile`, `Pile::grown` and `Pile::behind` distinguish a newly queued singleton
  from a singleton behind a turn. `Shared::has_work` cannot return false
  without a zero pinned sample and an empty physical queue, including its
  pinned entries, under the matching lock. This does not establish that a
  relaxed hint is current or that no task enters after the cut.
- The shared mixed branch uses the same worker number for both turn samples
  and the sleeper bit. A movable, awake worker requests help only if its
  sampled turn is unchanged. The owned branch can also request help with no
  sleepers: it skips a parked owner, uses the first or changed sample only
  for retry, and on confirmation requests help for movable work and rescue
  for a used event queue. The proof runs the actual `State::look` for that
  eligible confirmed step. A help bit does not find a sleeper, transfer a
  task, or guarantee service. In particular, the shared path needs an eligible
  worker patrol when the lookout never sees a sleeper, and the owned path can
  have no available helper at all.

The projection checks each held queue or per-peer iteration. Source checks
complement, rather than replace, it: the same worker supplies the lock and
row; the actual snapshot walks workers in row order, and the loop swaps
those arrays. The model records rescue as a direct request and omits scratch
allocation and driver internals. There is no proof of snapshot freshness,
actual enter/leave pairing, waking, or theft. The prior nap control remains
in `scripts/duty-proof.py`; the new controls also refuse a wrong queue, a
premature withdrawal, false watch coverage, parked-owner rescue, and a
first sample treated as confirmation.

### Who helps a task behind a blocked turn

One movable task that waits alone behind a turn is [not offered](../crates/ritsu-core-proto/src/marks.rs), so only a
look finds it. Checked in the code on 2027-01-01, for the shared event queue. "Watched" is the argument of `Duty::new`.

| Situation | Default build, watched | `adaptive-lookout` with the default `watch`, as in the replacement candidate, not watched |
| --- | --- | --- |
| Another worker sleeps | A sleeper with a limit looks. [watch.rs](../crates/ritsu-core-proto/proofs/watch.rs) proves that there is one or that somebody is about to give one | **The proof says nothing here:** nobody is `Deep`, so its claim holds without content. The lookout calls the sleeper at its second sample of the turn. The sample rules are proved, the rest is a [premise](#rest-and-rescue-on-the-shared-event-queue) |
| All others are awake | A busy worker looks once in 1 ms, from its clock read | The same. The lookout only collects events, and only if no turn has changed |
| The others nap, and the lookout samples between the naps | The end of a nap is a look | **Until 2027-01-01 nobody, without a limit.** A nap moved the deadline of the look. Now its end is a look |
| All others are blocked | Nobody | Nobody |

No lost wake, noticed events, the calls for spare work, the token and the order of the steps are proved for both values of
`watched`. With another `watch` interval the feature uses the watched form. With `watch(None)` nobody looks.
Worker-owned event queues have no busy look and [no help](task-core-swap-checks.md) in the second row.

### One task behind a blocked turn

**Two eligible looks by the same helper** suffice for a lone movable task
behind a fixed, visible turn. The first records the turn; the second takes
from its queue if the task is still there. An eligible look reaches the
worker and observes it as awake. A task already taken by someone else no
longer waits in that queue.

For two workers, the nominal bound to the clock read for the deciding
look is `2 × (1 ms + c × T + S)`. Here `c` is 1 if each turn checks the
clock and at most 32 otherwise, `T` bounds one loop turn including event
delivery and returning callbacks, and `S` bounds a helper's call to sleep.
This assumes that the stalled turn and awake mark are visible by the
first look and remain so, and that the helper gets CPU. With 100 µs turns
and negligible naps the nominal estimates are 2.2 ms or 8.4 ms,
respectively. Finishing the deciding look adds any remaining delivery,
lock and transfer time. This does not bound time to the task's first poll.

- A scan skips sleepers and in busy mode stops at the first awake peer
  whose turn changed. In a wider runtime, a changing set of awake peers
  can stop the scans or split the observations between helpers. The
  two-worker bound is not a bound for that case.
- The lookout requests help when a mixed sample sees an unchanged awake
  turn with movable work. Its requested interval is at most 10 ms, but
  samples are not a bound on `S`: the lookout and the helper also need CPU,
  callback return, successful routing and service of the offer.
- A turn advances at the top of the loop, not at the wake. A peer can
  therefore become visible as awake before its turn advances. The scan
  can mistake this peer for a stalled one and take queued movable work.
  Neither the sleep mark nor the turn is a reservation; the queue lock
  serializes that transfer with a pop, and pinned work is not moved.

Evidence: [a search of every state](../scripts/models/help_bound.py) of a
two-worker model, in which turns, naps and samples are chosen by an
adversary. The wait stays within the modeled bound in 15 cells of small
numbers. **The wrong rule, a nap that moves the deadline, gives a cycle
without help.** The model repeats the clock rules, assumes an eligible
look observes a fixed turn and abstracts a lookout request as immediate
help; it does not check the Rust text, wake routing or queue locking. `a_worker_whose_naps_hide_from_the_lookout_still_helps` in
[lookout.rs](../crates/ritsu-core-proto/src/runtime/lookout.rs) runs the production loop with a lookout that never sees a sleeper: 100 naps
brought no help before the repair. The test is not a Verus proof. The
[extracted decision](#extracting-the-nap-decision) checks when the worker must
start a look and the eligible-observation bound, not the clock or scheduler.

**Runtime model.** With `ritsu-core-shuttle/replacement-candidate` the general Shuttle suite uses
shared queues, the candidate's adaptive cadence and `Duty::new(.., false)` at the default `watch`.
It runs the same worker and lookout loops with simulated time. Two workers and one lone movable task
suffice to exercise each source of help: a sleeping helper woken by the lookout, a pinned task keeping
the helper busy, and a helper that naps after its patrol deadline passes in a turn. The busy test counts
turns for two looks with 100 µs turns and no socket or timer; the nap test advances time only during
a turn, so a late lookout sample can still race a nap.
[Three controls](../scripts/lookout-model-control.sh) must fail their corresponding case: a silent
lookout, no busy patrol, and the old rule that moves the deadline after a nap. The suite still uses
`watch(None)` in lost-wake cases so neither the lookout nor patrol can mask a lost wake.
Shuttle samples thread orders under sequential consistency. Its timed wait may return early after a
yield; it does not check native timed-wait notification or establish the elapsed-time bound.

**Measured** on 2027-01-01 in a Linux ARM64 container with 4 CPUs on a loaded Mac: two workers, one blocked with a lone task, the other with a
pinned task that another thread wakes. Six rounds of 100 waits with the arms in turn, medians of the rounds, p50 / p99 in ms. The p99
contains the load of the host, so it is no verdict.

| Turn / nap in µs | Socket or timer | Default build | Before | After |
| --- | --- | ---: | ---: | ---: |
| 200 / 5 | None | 0.7 / 7.9 | 5.6 / 37.3 | 2.4 / 16.2 |
| 200 / 5 | Timer | 1.9 / 6.8 | 2.9 / 17.6 | 1.9 / 6.8 |
| 100 / 10 | None | 0.5 / 3.3 | 6.2 / 34.1 | 1.8 / 5.1 |
| 100 / 10 | Timer | 1.5 / 12.8 | 2.6 / 19.7 | 2.3 / 21.6 |
| 300 / 5 | None | 0.6 / 3.8 | 8.0 / 61.2 | 2.2 / 22.5 |
| 300 / 5 | Timer | 1.8 / 4.7 | 2.0 / 7.0 | 1.8 / 4.4 |
| 10 / 10 | None | 0.5 / 7.7 | 3.6 / 25.1 | 1.8 / 18.3 |
| 10 / 10 | Timer | 1.2 / 9.5 | 2.9 / 20.2 | 1.9 / 22.1 |
| 990 / 10 | None | 1.0 / 12.4 | 7.5 / 63.4 | 3.2 / 26.1 |
| 990 / 10 | Timer | 1.9 / 18.0 | 2.9 / 21.0 | 2.3 / 29.3 |

#### Extracting the nap decision

The acceptance rule was unchanged runtime decisions and no rise in emitted
instructions on the local default and replacement-candidate builds, also with
counters enabled. These are static instruction counts, not timings. The trial
used stable Rust 1.101.0 on arm64 macOS and the exact `dca4e3bd` sources, changing
only `runtime.rs` and its new `runtime/patrol.rs` in each trial. Count the
instruction lines in paired assembly from the same source and target paths;
keep directives, labels and exception data out of the count. Use a scratch
target and retain each assembly file before building the next arm and feature
set:

```sh
cargo +stable rustc --locked --release -p ritsu-core-proto --lib \
    --features "$features" -- --emit=asm -Ccodegen-units=1
find target/release -name 'ritsu_core_proto-*.s'
# Use the assembly from the indicated build; count by function as well as in total.
awk '/^__R[[:alnum:]_]+:$/ { f=$1 } /^[\t][a-z]/ { n[f]++ } END { for (f in n) print f,n[f] }' "$asm" | sort
```

| Build | Baseline | Callback extraction | Predicate with eager deadline argument | Shared-queue guard before predicate |
| --- | ---: | ---: | ---: | ---: |
| Default | 69,508 | 69,518 | 69,508 | 69,508 |
| `replacement-candidate` | 71,033 | 71,037 | 71,032 | 71,033 |
| `replacement-candidate,counters` | 73,942 | 73,986 | 73,981 | 73,942 |

The callback and eager-predicate forms are rejected. The growth is in the
worker loop, not `Shared::patrol`. The pinned Verus also rejected both
`std::mem::replace` and `Option::replace`; the trial copies the old turn and
stores the new one explicitly rather than introducing an assumed contract.
The final form keeps the shared-queue guard in the caller so it does not
load an owned queue's deadline before the guard. Instruction counts match
for every emitted symbol in all three macOS builds; that trial did not
check byte equality or timing.

A follow-up ran the same assembly count on stable 1.101.0 in a Linux arm64
container, compiling for both `aarch64-unknown-linux-gnu` and
`x86_64-unknown-linux-gnu`. Each cell compared `ff92ff36`, that tree with
only the nap extraction, and the merged `ca27c4e6` tree at the same source
and target paths. All three arms gave the totals below; no cell exceeded
the predeclared stop threshold of a 0.5% increase. These are emitted
instruction totals, not per-symbol equality, execution counts or timings.

| Linux target | Default | `replacement-candidate` | `replacement-candidate,counters` |
| --- | ---: | ---: | ---: |
| arm64 | 71,708 | 73,359 | 76,309 |
| x86-64 | 76,795 | 78,917 | 81,599 |

The [Verus root](../crates/ritsu-core-proto/proofs/nap_patrol.rs) checks the
[production predicate and turn update](../crates/ritsu-core-proto/src/runtime/patrol.rs).
The predicate orders a patrol at or after the deadline. Its two-observation
client starts from any previous turn and proves that a first equal sample
already asks for help; otherwise the second equal sample does. The source
checks in `scripts/duty-proof.py` tie the predicate's true arm to actual
`Shared::patrol`, pin the sole deadline write inside that scan, and tie a
matching eligible observation to a steal attempt. They are not a proof of
native clock sampling, visibility, worker service or acquiring the queue
lock. Verus refuses skipping a due look, missing equality at the deadline,
and forgetting the first observation. The existing native nap test and
bounded help model still run separately.

#### Light-load counts for the nap repair

On macOS arm64 with stable 1.101.0, use `server` and `multicore_client`
from `perf/baseline` with `proto-candidate,proto-counters` on the server.
Compare `0c6446dd` to `4a1f97a8`, with two shared-queue workers, 64-byte
messages, 500 ms warmup and 2 s of 5,000 requests/s. Use fresh processes;
alternate the arm order over three paired rounds per cell. Snapshot `counts`
at the client's `begin` and `end`. For this probe only, include the
post-nap patrol in `Count::Looks` on the repaired arm. Count `moves`
(scheduler transfers, not all placement), `locks` (task-queue acquisitions)
and `wake_*` (classified returns from worker waits, not rings issued or
lookout wakes). A pair counts only if both arms have matching client
arrival and reply counts. These are counts per reply, not timings.

| Cell | Pairs | Patrols | Moves | Queue locks | Worker wait returns |
| --- | ---: | ---: | ---: | ---: | ---: |
| `single-5000` | 2/3 | 0.030 → 0.202 | 0.011 → 0.032 | 6.053 → 6.164 | 1.943 → 1.884 |
| `single-5000-64` | 3/3 | 0.033 → 0.201 | 0.029 → 0.026 | 5.745 → 5.902 | 1.831 → 1.825 |
| `burst-5000` | 2/3 | 0.067 → 0.283 | 0.153 → 0.191 | 5.213 → 5.674 | 1.295 → 1.337 |
| `burst-5000-64` | 2/3 | 0.100 → 0.318 | 0.299 → 0.292 | 5.564 → 5.665 | 1.260 → 1.215 |

Medians over the matched rounds, before → after. Four arms in the second
round had mismatched counts across three pairs; those pairs were dropped,
not treated as lost requests or zero progress. Added patrols ranged from
0.155 to 0.254 per reply, below the predicted ceiling of 0.4 for two
workers. Queue-lock deltas ranged from −0.169 to +0.789 and worker wait
returns from −0.147 to +0.183 per reply. The repair schedules no new wake,
but it can transfer work and publish spare work. These samples do not
establish unchanged wakes, stable migration rates or a CPU cost.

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

### From a queue value to a task allocation

`round_trip` proves that the first pop after one enqueue into a fresh
queue returns the supplied value, for either pin choice and either wake
choice. `lifetime` can now split a steal or level into `Collect` and
`Deliver`: arbitrary intervening moves can leave the vector in the frame.
`haul` appends that exact sequence. During shutdown, `retire_one` gives
priority to the local pop and closes exactly when both sources are empty
and the supplied pinned count is zero. The selected value leaves the
inventory for retirement, not for another pop. Controls discard a stolen
slot or a local candidate, rotate a haul without changing its bag, and
ignore a live pinned owner.

**The end-to-end claim is open.** Room stock counts permits, not queued
futures. The lookout passes a batch of `Waker`s to `task::deliver`, not a
vector of runnables to `haul`. A [direct request](tcb.md#waker-identity-is-not-a-call-receipt)
can coalesce with a previous wake or reach an already finished task.
Neither the request log nor equality of generic queue values proves that
one specific live allocation reaches `Run::run` or `Run::cancel`.

Here are reduced failures with the pinned verifier. Save as `probe.rs`
and run `"$VERUS" probe.rs`, then `"$VERUS" --cfg identity probe.rs`:

```rust
use std::sync::{Arc, atomic::{AtomicU64, Ordering::{Acquire, AcqRel}}};
use vstd::prelude::*;
fn main() {}
verus! {
fn debit() {
    let w = AtomicU64::new(1);
    if w.compare_exchange_weak(1, 0, AcqRel, Acquire).is_ok() {
        let seen = w.fetch_or(0, AcqRel);
        assert(seen == 0);
    }
}
#[cfg(identity)]
fn identity<T>(x: Arc<T>) {
    let y = x.clone();
    let same = Arc::ptr_eq(&x, &y);
    assert(same);
}
}
```

The debit assertion fails without a competitor, even conditional on
success. The identity check rejects `Arc::ptr_eq` as unsupported. The
same diagnostic occurs with `let y = round_trip(x.clone(), false, false);`
in the queue root. Equal contents cannot distinguish two allocations.
For the wake edge, add this function inside the `verus!` block of
`proofs/support/requests.rs` and check the timers root:

```rust
fn target<T: std::task::Wake + Send + Sync + 'static>(x: std::sync::Arc<T>) {
    let _w = Waker::from(x.clone());
}
```

Even with the opaque `Waker` declaration the isolated probe rejects the
undeclared external `Wake` trait. Declaring a trait would not prove the
callback. Missing are a live allocation receipt through clone, type erasure,
wake coalescing, Begin and destruction, and a separate matched grant/return
history through the [stock atomics](#why-the-stock-proof-is-still-open).
These are verifier limits, not runtime counterexamples.

## Shutdown at the park check

The [worker and descriptor histories](core-model-gaps.md) extend the finite
checks through first park, retirement, join and native re-registration. They
are not part of the park proof.

`Asleep::ends` uses the [shared phase decision](task-core-shutdown.md#results-and-remaining-checks).
Grace interrupts normal park only for a pending pinned report. Both `Stopping`
and `Ending` prevent normal park. This concerns the decision after observing
the phase, not an already sleeping worker: E2 still unparks every worker.
The lookout stays available through retirement. `scripts/duty-proof.py`
checks the calls connecting the phase decision, refusal and worker loop;
`scripts/closing-proof.py` rejects polling or parking during `Stopping`.

## Accepted connection seats

`TcpListener::accept_held` admits before registering. A rejection drops
an unregistered socket. On acceptance, the release occupies the inline
write-waiter slot while it is unused. A writer or second reader promotes
the table and moves the seat once into the boxed write row. This preserves
the inline registration size bound. `Keep` clones the readiness `Arc`, not
the release obligation. Normal receive, owned halves and a foreign protocol
wrapper retain the same source. Ending or moving a wait is not retirement
of the socket. Drop removes registrations and closes the descriptor before
releasing its original readiness owner; failed registration also unwinds
that owner. `into_inner` stops charging the detached descriptor once no
`Keep` remains.

[`accepted_seat_cut`](../scripts/readiness-proof.py) ties those native
adapter steps to the existing readiness proof boundary. It is a source
link, not a proof of Rust's `Arc`, kernel teardown or user callback
termination. The socket regression checks rejection and both release
orders with split halves; the registration error regression checks exactly
one release when kernel registration fails. The waiter regression cancels
inline and promoted tickets, checks the seat remains owned, and checks one
release on drop after promotion by either side.

## Room

### Stock and line obligations before the weak-memory check

| Property | Production cut | Starting evidence | If wrong |
| --- | --- | --- | --- |
| Free + low fields + transfers + reservations + held = capacity; `used()` stays in range | `Part::{take,clear}`, `Room::{refill,give_back_at,settle,used}`, `Stock::stop`, `go_on` | Locked debits and individual packed transitions proved; a native inventory over all parts is not. Check the pinned weak RMW contracts next | A caller bypasses a resource limit or drains it permanently |
| A fitting head has a server, even during cancellation | `Take::{poll,leave}`, `Room::{give_back,settle,serve}` | Locked FIFO proved given valid tickets; stop versus return tested | A client can strand other requests despite available units |
| Close hands every registered waiter and observer to notification | `Room::close`, `Closed::poll`, `Later::run` | Tested in part; callback progress assumed | Shutdown can leave a client asleep |

For all waiters, [locked service](../crates/ritsu-core-proto/src/room/line.rs) declines a
new request when closed, when anyone waits or when it does not fit. Each
iteration removes the minimum key, charges the exact request, records its
reservation and appends its waker. It stops at the first request that does
not fit. A [history induction](../crates/ritsu-core-proto/proofs/room.rs)
proves strict key order, correspondence of each output to the original
binding, disjointness from remaining waiters and the sum of debits. Leaving
removes a pending waiter or refunds a served ticket before running that
same loop. It requires the ticket's true size, disjoint sets and space for
the refund. The proof counts wake obligations, not calls into user code.
[Controls](../scripts/room-proof.py) include a missing refund and an
exact-fit refusal. The `grant` experiment in the same proof root splits one
served flag from a caller's receipt. Given a matching instance and the flag's
agreement with the set, the receipt proves that `line::claim` succeeds and
its immediate replay fails. Giving the exchange another ID fails verification.
This does not yet attach issuance to `serve` or follow the receipt through
cancellation. Keep the set history for FIFO order and refunds.

`refill_credit` debits the smaller of the free count and batch, reserving
one for the caller. A batch ceiling of 32 for a large room is not a low-field
bound: callers can miss before taking the room lock, and units also return
without it. Two deterministic regression cuts set the low 31 bits to full
while keeping the accounts balanced. A further return previously reported
2,147,483,648 used units instead of zero; a delayed refill reported
2,147,483,649 instead of one.

[The guarded credit](../crates/ritsu-core-proto/src/room/stock_word.rs)
now uses the checked word as its CAS expectation. A failed comparison,
stop bit, or unrepresentable credit transfers nothing to the part. Return
then settles the unit under the room lock; refill restores the unplaced
batch remainder and still grants the caller's one unit. The
[proof](../crates/ritsu-core-proto/proofs/stock_credit.rs) lets the successful
load and the later comparison see arbitrary different words and checks
that only a fitting credit commits, isolates the stop bit, and checks the
return stamp modulo 2^32. The same root now checks the actual debit and
clear computations and the restart mask: a debit cannot borrow from
bit 31, clear preserves the stamp, and restart changes only the stop bit.
The [packed-word inventory](packed-words.md#runtime-words) links the adapter
controls. These are separate field properties. The verifier assumes the
single native atomic operations; it does not establish AcqRel publication,
FIFO liveness, or the two-pass scan's separate no-wrap premise. Tests reach both overflow cuts without
allocating billions of tasks. No latency or throughput was measured.

The same root applies Meter to loop cuts pinned by the adapter check:

| Loop | Bound and conditional progress |
| --- | --- |
| Part update | One attempt plus strong-CAS failures with an intervening differing observation; a stable word finishes on the next attempt or declines without CAS. |
| Stock empty check | At most two complete passes plus invalidating passes; each pass has a finite part count and one collection pass. After changes cease it finds stock or two equal empty samples. The latter proves emptiness only with the no-wrap and observation premises. |
| Direct multi-unit take | Each collection either reduces the remaining unit deficit by at least one or returns zero and stops. At most the initial deficit many collections; this excludes work inside an individual stock scan. |
| Callback refund | At most one callback attempt plus subsequently handed out tickets. Each pop removes one obligation, including a failed callback. Draining needs terminating callbacks and finitely many additional grants. |

The wrapper text ties these projections to the actual branches but does not
turn kernel waits, changing native observations or arbitrary user code into
a theorem of bounded elapsed time. Waiting-free progress is not claimed.

### Retry admission

**One FIFO, one permit per runtime ticket.** `Spawner::retry_seat` (the
future public adapter) and scope grants use `Room::take(1)`. The first
waiter stops the stock and rechecks under the lock. Returns debit the seat
and record ownership before unlocking, not on the next poll. Immediate
submissions may use only unassigned seats. Dropping a pending ticket removes
it; dropping a served ticket refunds it through the same loop. After claim,
`Seat` returns it unless transferred to a task. Shutdown refusal also drops
the permit. No timer or offer remains.

**Why not just change the order?** With grants first, a fresh grant before
each return can pass an older retry forever. With alternating service, take
one seat, queue retries A and B and keep a grant waiting. Between grants,
an immediate submission can take each offer to A before A polls. A rearms
before B every time; expiry cannot recover a spent offer. One FIFO with
that same rearm rule has the same flaw. Refusing *all* immediate callers
while the notified head remains would instead let one idle caller withhold
all free seats. Removing the head on notification would reopen the race.

A live, unpolled wait holds **one seat indefinitely**. Its owner bounds the
wait by polling or dropping it. With one seat this may stop all admission.
[Tokio 1.55.1](https://docs.rs/tokio/1.55.1/src/tokio/sync/batch_semaphore.rs.html)
also assigns permits before wake and returns unclaimed permits on `Acquire`
drop. The [present core](../crates/ritsu/src/runtime.rs) reserves none on
wake: others can submit but the next waiter can sleep until another event.
See the [owner decision](task-core-stage2.md#owner-decision-capacity-handoff).

A deferred wake costs one wrapper allocation per selected ticket. It runs
outside the lock. If it panics, `leave` refunds only a still-served number,
so a concurrent claim or drop cannot refund twice. Failed deliveries drain
iteratively. Replacing a pending waker preserves the number while it is
registered. After discarding the old waker, poll decides under the lock:
claim a served ticket, report closure, keep a live binding, or use the
fresh enrollment path for a refunded number. Fresh enrollment can take
unreserved capacity or join at the tail. It cannot reuse the refunded number.
Close detaches pending calls; a served permit remains valid at the room boundary.

**Proof.** In the [history checker](../crates/ritsu-core-proto/proofs/support/handoff.rs),
`locked` calls production join, rebind, immediate take, claim, release and
leave and establishes the step relation. Withdrawal removes a waiting
entry or credits its served unit; a failed delivery, modeled separately as
`Refund`, can credit only a still-served number. Both run the same locked
`leave`. `batch` inducts over the actual FIFO prefix. While a watched ticket
remains waiting, every returned unit (including another ticket's refund)
consumes one older ticket. Older withdrawals can only help; arrivals and
immediate attempts cannot increase the number ahead.

`fifo` inducts over arbitrary finite histories, including events after the
watched ticket's own claim, withdrawal or refund. Those outcomes permanently
retire its number; a stale failure cannot credit it again. Without a terminal
outcome, an already served ticket stays served and a waiting ticket with
`a` ahead at registration is served by the `(a + 1)`st returned seat. A
refunded future can rejoin, but the new number has a new bound. No bound on
immediate submissions or assumption that a retry wins a race. The controls
inject grant priority and a non-reserving retry into production release.

This is a service bound, not elapsed time. It assumes an open room, valid
unit tickets, fresh numbers and valid credits under mutual exclusion. Progress
needs actual returns, lock service and callbacks that finish. Stock atomics,
projection of lock and callback code onto the steps, Rust RAII, shutdown
coordination and adapter wiring are not verified by `fifo`. The implementation
checks registration at the final locked poll decision. A waker that fails
before scheduling *after* that decision gets its reservation refunded, but
cannot be made to schedule a new poll; any later poll can enroll anew.
A future that polls an admission beside other registrations, such as a
timeout or a select, has the same limit within one poll: a later registration
can drop the last old waker, whose destructor returns the seat to a new waker
that panics. `Scope::reserve` looks at its seat again for that reason. A
caller that combines an admission itself gets no such guarantee.

**Historical stock hit counts, not timings.** Before guarded credits, on
stable 1.101.0, arm64 macOS, both `df213da7` and that handoff build took
33 instructions for `try_take_at` (one acquire load and one successful
CAS) and 25 for `give_back_at` (one fetch-add). These counts are not
measurements of the current load/CAS return path. Build the default
release library, compile single-call Rust wrappers taking `&Room, usize`
with `rustc +stable -O --emit asm`, and count through the first return,
including `Room::stock` and `Part::take` from `otool -tvV` on the rlib.
Valid part, first CAS succeeds, no spill or refill; not a whole-spawn count.

### Linking the stock predecessor and seat

`python3 scripts/premise-links.py stock` checks the actual `Part::change`
loop against arbitrary finite sequences of modifications between its load and
its strong CAS calls. After each failure the next operand is that failure's
observed predecessor, not the old expectation. A returned debit corresponds
to an actual success; a clear returns the units in the successful predecessor.
The projection desugars the loop and its final `break` without changing
which values left the call. It does not establish AcqRel visibility from this
transcript or make the experimental weak wrapper report the right operand.

The same cut checks `give_back_at` with the guarded cache operation: either
one unit enters the selected part, or the fallback clears that part and
serves exactly the cleared units plus one. A sibling part never changes in
this model. This assumes the caller returned one live unit and the native
lock and atomic references designate the modeled stock; this is not a proof
of ownership through task destruction or of a whole-stock snapshot. `Marks::find`
now links the actual ring worker to `Seat::at` and that seat's bed sample.
The read is not a receipt for delivery, nor proof that the wait stays parked.

Controls refuse a failed CAS counted as a debit, retry on the expected
operand, a mismatched part or bed, and losing the uncached unit. The packed
word control also refuses allowing the one-unit carry into the stop bit,
reproducing the missing guard of decision 0395 at the boundary.

### Why the stock proof is still open

Both pinned versions of `std_specs/atomic.rs` lack a value specification
for `AtomicU64`. Even `let w = AtomicU64::new(0); let x = w.fetch_or(0,
AcqRel); assert(x == 0);` fails in a Verus function. The [weak build](memory.md#optional-irc11-run)
does not change that contract. It adds a different type, `PAtomicWeakU64`,
with an `AtomicPointsTo` history and thread views. `fetch_add_wrapping`,
`fetch_or`, `fetch_and` and successful weak CAS have `update_success`
relations. A dense history of RMWs can support a frontier, as in
[worker returns](../crates/verus-memory/irc11/worker_returns.rs). There is
no such permission argument on the production std calls.

Even with a wrapper, the [pinned weak CAS](https://github.com/verus-lang/verus/blob/d2b273e8d5831a607c144597d57e885f8050d34a/source/vstd/atomic_weak.rs#L898-L925)
passes `current` (the expected operand), not `v` from `Err(v)`, to
`update_fail`. `Part::change` now uses strong CAS and retries with the
returned `v`. The weak-wrapper contract probe is still relevant to any
refinement using the pinned weak CAS. Save as `retry.rs` and run
`"$IRC11_VERUS" retry.rs` with the weak build:

```rust
use vstd::{atomic_weak::PAtomicWeakU64, prelude::*, thread_view::ReleaseViewSeen};
use std::sync::atomic::Ordering::{AcqRel, Acquire};
fn main() {}
verus! {
fn retry() {
    let (word, Tracked(mut pt), Tracked(mut view), _) = PAtomicWeakU64::new(0);
    let tracked rel = ReleaseViewSeen::new();
    let (r, _, _) = word.compare_exchange_weak(0, 1 << 31, AcqRel, Acquire,
        Tracked(&mut view), Tracked(rel), Tracked(&mut pt));
    if let Err(now) = r { assert(now == 0); }
}
}
```

The assertion failed with the pinned `atomic_weak.rs` and `thread_view.rs`
loaded as source under the normal verifier (the three internal macro
attributes on `impl` replaced by `#[verus_verify]`, no contract edits).
This is a contract probe, not a run of the separate weak compiler.
A spurious failure is legal, but no value other than zero exists here.
The postcondition leaves `now` unconstrained. Conversely, on a fresh
`AtomicU64::new(1)`, the same Rust CAS returns `Err(1)`. The wrapper would
require a read of zero from a singleton history containing only one.
This is not just an imprecise overapproximation. The missing failure rule
is an Acquire read of **the returned value** with unchanged history,
allowing equality with the expected value. A failure moves no units;
only a successful CAS authorizes a debit. A stale Acquire load alone
cannot grant one. There is no Relaxed stock load or non-atomic data race
here. Correcting the wrapper alone would not connect its permissions to
std, the lock, tickets or outstanding returns.

### Bounded checks, not the combined theorem

The [cut model](../crates/ritsu-core-proto/src/room/model.rs) reached a
fixed point of 1,575 states with capacity three, batch two, two parts,
one repeating stock caller and two one-shot requests of three and two
in that order.
It checks central + low fields + transfer + served + held at each cut,
including between clears and between restarts. A fitting waiting head
requires a settle on a part with enough units together with central, or a
close draining the line. A grant or close must produce a notification for
each affected ticket. The model uses `Part::take`, `Part::clear`, the line
functions and, on unlocked snapshots, `Room::used`. It models the other
steps, collapses immediate grant and return, and omits empty scans, return
sequence numbers and failed CAS stutters. It is not a weak-memory proof.

[Room Loom](../crates/ritsu-core-proto/tests/room_loom.rs) runs the actual
operations with Loom synchronization. The three-caller tests race a refill
and return with stop, cancellation and refund, and separately race close
with cancellation and a stopped return. They inspect wake counts before
repolling and check the balance after joining. Loom 0.7.3 explored 90,056
and 506 executions respectively, without a permutation, time or preemption
cutoff. Loom reduces equivalent schedules; it does not model every hardware
execution or arbitrary spurious failures.
The native close test also registers a `Closed` observer outside the line.

`used()` is a sample, not an atomic snapshot. A unit taken from an already
sampled part can return to a later one. With capacity `usize::MAX`, adding
the two observations to `usize::MAX - 1` overflowed before saturation.
Subtracting each sample with saturation keeps the result in range without
adding a lock or changing a load. The regression covered 25 Loom executions.
No exact concurrent count is claimed.

```sh
cargo +stable test --locked -p ritsu-core-proto --lib room:: -- --nocapture
cargo +stable test --locked -p ritsu-core-proto --test room_loom --test room_check -- --nocapture
```

With `RUST_BACKTRACE=1` the debug build of `room_loom` aborts on macOS in
`hostile_replacement_two_waiters` and `hostile_replacement_three_waiters`: a coroutine of Loom
overflows its stack. This happened on main (`9719f8d6`) and on the replacement candidate alike. Both pass with
`RUST_BACKTRACE=0`, and in a run with `--release`. It is not repaired.

Unbounded stock conservation and wake coverage remain open. They require
matched returns, fresh tickets, no carry into the stop bit and, for empty
scan evidence, no return-sequence wrap between observations. Delivery
requires running every returned `Later` and callbacks that finish.

Allocation, standard collections and locks, compiler atomics, advancing
clocks, scheduling, kernel waits, and user poll, wake and destructor behavior
remain [trusted boundaries](tcb.md). No failure or unwind guarantee follows
from these proofs.
