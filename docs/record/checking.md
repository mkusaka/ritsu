# One specification, every check

Design of `ritsu-check`, a development crate that is not published and that no
published crate depends on outside its tests. The [state](#state) says what exists.

**Goal:** the author of a concurrent type writes its sequential behavior once. All
kinds of tests follow from that, and CI fails for a type without a specification. A
tool that someone has to remember will be forgotten.

## What the author writes

```rust
impl Spec for Queue {
    type Op = Op;      // Send(u32), Recv, Close
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret>;   // None: this would wait
    // Only if the documentation promises more than that:
    fn dropped(&self, op: &Op) -> Dropped;        // a dropped call had no effect
    fn line(&self, op: &Op) -> Option<Line>;      // an order among waiting calls
}
impl Generate for Queue { /* random capacities and operations */ }

check!(bounded, Queue, lib => {
    pub struct Channel { /* endpoints from lib::channel */ }
    impl Subject<Queue> for Channel { /* one real call for each Op */ }
} as Channel);
```

`lib` stands for `ritsu`. Another crate names its own three builds:
`check!(scope, Scope, lib = [my_core, my_core_loom, my_core_shuttle] => { ... } as Real)`.
The macro compiles the body three times, with the normal build
and with those for Loom and Shuttle. It makes the tests `bounded::sequences`,
`bounded::threads`, `bounded::loom` and `bounded::shuttle`.
[tests/channel.rs](../../crates/ritsu-check/tests/channel.rs) is the example to copy.

## What follows from it

| Check | Question | Runs |
| --- | --- | --- |
| Generated sequences against the model | Is each single step right? | Every push |
| Linearizability of recorded histories | Can overlapping operations be explained by some order of single steps? | Every push, on histories from all rows below |
| Loom, small | Does every order of a few steps hold, with weak memory? | Every push |
| Shuttle, large | Do many random orders of many tasks hold? It treats atomics as sequentially consistent | Every push, longer at night |
| Deterministic simulation | Does the whole runtime hold with chosen order, time, delays and failures? | Every push, longer at night |
| Miri and ThreadSanitizer | Is memory sound on the paths that ran? | Miri on push, the other at night |
| Mutations | Do these tests notice a broken line? | At night, a seventh of them |

A failure prints a seed and one command that repeats it.

## Rules for asynchronous operations

- An operation starts at the first poll and ends when it returns ready.
- A dropped operation either took effect or did not. The checker tries both, unless
  the documentation promises that nothing happened. Then only that is accepted.
- A lost wake shows as an operation that the model allows to finish and that stays
  pending when nothing else can run.
- An order among waiting operations is part of the specification. `Spec::line` names
  the line of an operation, the free units, how many the operation needs and the rule:
  strict FIFO, or passed once at most. A writer needs all units, a reader one. The checker then also orders the polls that returned pending, because
  joining a line and losing a unit happen in them. Without a line, a checker of whole
  operations cannot see an unfair order at all.
- Payloads count their drops, so that a loss or a duplicate is found without a
  special test.

## How a run ends

Each thread runs its operations one after the other, and some give up after a pending
poll or after a wake. The run ends when every thread is finished or waits. The harness
counts them, because only these threads can wake each other. So no timeout decides, and
every operation that is pending at this point is held against the specification.

The bookkeeping uses standard locks that Loom and Shuttle do not see. It adds no orders
to explore, and no synchronization that could hide a missing one.

A failure prints the seed, the smallest failing program that was found and one command:

```text
RITSU_CHECK_SEED=6 cargo test -p ritsu-check --test channel -- --exact bounded::sequences
```

`Effort::again` holds the seeds that found a fault once, and every run begins with them.
`RITSU_CHECK_SCALE=20` runs 20 times as many seeds, `RITSU_CHECK_FIRST=1000` begins with another one, and
`RITSU_CHECK_STALLS=1` holds up threads in every simulation.

## How production code takes part

The internal module [`ritsu::sys`](../../crates/ritsu/src/sys.rs) supplies everything that a
checker has to control. A normal build re-exports the standard library.

| Path | Contents | In a model |
| --- | --- | --- |
| `sys::sync` | `Arc`, `Mutex`, `Condvar`, `RwLock`, `atomic` | A wait with a timeout never times out, so that it cannot hide a lost wake |
| `sys::thread` | `spawn`, `Builder`, `current`, `park`, `park_timeout`, `yield_now` | `park_timeout` is `park` |
| `sys::cell::UnsafeCell` | `with`, `with_mut` | Loom reports races |
| `sys::thread_local!` | No `const` initializer, use `with` | One value per model thread |
| `sys::hint` | `spin_loop`, `spins(n)` | Shorter advisory loops |
| `sys::time::now` | `Instant` | Stands still |
| `sys::random::seed` | `u64` | From the scheduler in Shuttle, constant in Loom |

Rules for code that uses it, such as the task core:

- A waker for `std::task` needs the standard `Arc`. The one of Loom cannot become a
  `Waker`, so `Arc<Task>` with `Wake` stays on `std::sync::Arc`, and Loom does not check
  its count. The fields inside come from `sys`.
- Do not name `std::sync`, `std::thread` or `Instant::now` next to it. One missed lock
  blocks the only thread of the operating system that a model runs on.
- Loom allows five threads with the main one, so make the number of workers a parameter.

**The selection is a package, not a flag.** `crates/ritsu-check/models/loom` and `shuttle`
compile the sources of ritsu by path, and their build script sets `ritsu_model`. So the
manifest of ritsu names no checker, no RUSTFLAGS are needed and one test binary holds
all three builds.

**One target directory for each worktree.** Two that share one can take the build of the other
as fresh, and then a check runs against the wrong sources without a sign. The build script
of the models watches the sources of ritsu, which covers an edit, but not a switch between
worktrees.

A normal build is unchanged: [same-code.sh](../../scripts/same-code.sh) builds one release
program before and after and compares symbols and instructions. For the channel all
1,364 symbols and 77,213 instruction lines are identical, and with all types moved so
far 1,504 and 88,590. A change of one constant is found.

### Replacing the two Loom crates

Their 45 test files include single files of steps and rebuild the type around them. With
`sys`, a test runs the real type instead, so the module can replace most of them. Do it
one type at a time: move the type to `sys`, derive its checks, show with injected faults
that these find what the old file finds, then delete that file.

| Part | Needs |
| --- | --- |
| Bounded channel | Done. `loom/tests` keeps its files until the comparison is made |
| Other channels, Event, Notify, Semaphore, Mutex, RwLock, oneshot | Done for their locks. Their `Arc` stays the standard one, because callers and wakers pass it |
| AtomicWaker, WaitQueue | `AtomicWaker::new` is const, and a Loom mutex cannot be created in a constant |
| Parker | Loom has no `wait_timeout_while` |
| The rest of sync | An import each |
| coop | Done. Each thread of a model has its own budget |
| Executor, runtime, blocking | `sys::thread` for all threads, and the thread-locals of the current worker |
| verus-memory | Has no dependency on ritsu, so it needs the module first. Move `sys` there and re-export it, or keep its nine files |
| I/O driver | Not useful in Loom. Simulation instead |

A source check that rejects direct use of the standard library comes with the last of
these moves. Before, it would be a list of exceptions.

## A whole scheduler from one seed

[`ritsu_check::sim`](../../crates/ritsu-check/src/sim.rs) replaces what lies below a scheduler.
Workers are threads of Shuttle, so the seed that orders them also orders the events.

| Part | Behavior |
| --- | --- |
| `World` | Holds the clock, the sockets and the queues. `advance` and `advance_to_next` are the only ways to move time |
| `Queue` | In place of epoll or kqueue: `add`, `remove`, `wait` with an absolute deadline, `notify`. Edges only. Any number of queues and of threads in each. An event and a notification reach one thread |
| `Event` | `key`, `readable`, `writable`, `closed`. An end of the stream before the wait is in the same event as the data |
| `Socket` | `World::pair` connects two in memory, with a capacity that forces partial writes |
| `now` | The clock of the current world. The Shuttle build of a crate can map `sys::time` to it |

`simulate!(name, (seeds, orders), faults, |world, rng| { ... })` makes a test. It fails if a
thread panics or if all are blocked, and prints the command for its seed.

**`simulate_stalls!` takes the same arguments and holds up one thread at a time**, for up to 1,000 steps of the others. A random order rarely leaves a thread alone for long, so a fault in a
window of one step can survive many seeds. [One did](../task-core-prototype.md#a-call-that-muted-all-later-ones):
150 seeds passed, and with stalls seed 35 fails. The code under test needs no extra yields for this.
Use it for protocols in which another thread has to finish a whole round inside of the window.

| Fault | A driver has to |
| --- | --- |
| `late`, `repeated` | Bear an event without work, and one of a socket that is gone |
| `spurious` | Bear a wait that returns for no reason |
| `short` | Bear a read that is short although more is there, as before urgent data |
| `lost` | Nothing. No kernel does it. It is a control that the test notices a stuck task |

A driver may take a short read for the end of the data and so save a system call. The
[tests](../../crates/ritsu-check/tests/sim.rs) show the two conditions: it has to look at `closed`,
and the socket must not have `short` reads.

`ritsu::sim` and `ritsu::time::TestClock` stay. They are for users and sit above the
scheduler, so they cannot replace its driver.

### Code of the user that stops

Polls, destructors and wakers belong to the user, and any of them can block. Whoever calls one has to make sure first that nobody else
waits for what it holds. Wakers that only set a flag never show that this is wrong. A review on 2026-12-28 found five such faults
in the new core by reading. All tests had passed with them.

[`ritsu_check::hostile::Gate`](../../crates/ritsu-check/src/hostile.rs) stops code until it is opened, or makes it slow. It makes wakers that stop when they are called or when the
last clone is dropped, and values that stop in their destructor. It works with Shuttle and with threads of the system. `sim::Clock` moves the time and fails with the promise that the program stated last.

[hostile_shuttle.rs](../../crates/ritsu-core-proto/tests/hostile_shuttle.rs) puts such code into random places of the new core: a poll, a cancelled future, an output that nobody takes, and wakers of
timers, sockets, joins and of the line in front of a full runtime. Tasks that never stop run beside it. The program judges only what the documentation promises:

| Promise | While |
| --- | --- |
| Each task goes on, and its result arrives | At least one worker is not stopped |
| `shutdown` returns by its limit, and names a worker if code still runs on one. The thread that tells those who still wait is none | Any number of them are stopped |
| A task behind a stopped one is found within about 2 ms, judged as 5 | All workers are busy or stopped |
| After the end each handle has a result and each future is destroyed | The gate is open again |

**One exception is documented:** a waker of the same look at the driver that was not called yet waits. So tasks have no timers in programs where a waker of the driver stops.

It found seven faults, the five of the review and two more. The test of a fault that is still there has `should_panic` and a name with `known_`. It fails as soon
as the fault is gone, and then its places go to the others.

| Fault in the new core | First seed | State |
| --- | --- | --- |
| A worker looks at the driver while it holds the task that has just woken itself. Nobody else can take that | 22 | Repaired |
| Whoever waits for a place in a full runtime is woken before the result of the ended task is there | 0 | Repaired, see [code of a user can block](../task-core-prototype.md#code-of-a-user-can-block) |
| `shutdown` wakes that line itself, before its time begins | 0 | Repaired. A thread of its own does |
| The last worker counts as ended before it wakes what waits for the driver. `shutdown` then joins its thread without a limit | 26 | Repaired in the same way |
| **New:** a worker drops the memory of the last task after it has taken the next one. If somebody joined the last one just when it ended, a waker lies in there | 20 | Repaired |
| With busy workers, the time to find a waiting task grows by about 1 ms for each worker that has stopped: 3 ms with one, 8 to 10 ms with six | 1 | Known |
| **New:** the worker that watches the others delivers events before it hands the watch on. A waker that blocks there leaves the others asleep without a limit | 0 | Repaired, see [who waits for a worker](../task-core-idle.md#code-of-the-program-while-others-wait-for-a-worker) |

**In the present core** workers cannot be simulated, so [hostile_threads.rs](../../crates/ritsu-check/tests/hostile_threads.rs) blocks wakers with threads of the system and checks that others go on.
What stands still by design is in [runtime.md](../runtime.md#a-waker-must-not-block).

**In the derived checks** one of five Shuttle programs has wakers that stand still, when they are called or when the last clone goes, until every other client has finished or waits.
A client that cannot get there waits for something that this thread holds, such as a lock. All 34 checks pass. A client whose calls block their thread cannot take part, see `Effort::wakers_block`.

**Order of statements.** cargo-mutants changes expressions, so it never noticed that an order had no test. [swap-calls.py](../../scripts/swap-calls.py) lets each call that runs code of the user change places with the statement
before and after it. The night job runs a seventh of them. Survivors go to the same [list](../mutation-gaps.txt). In the runtime, the timers, the locks and oneshot 38 of them survived a first run on 2026-12-29.
One shows a weakness that is not repaired yet: a cancelled call of `RwLock` drops its own old waker before it wakes the next in line.

**Not covered:** a waker that stops in `clone`, which needs unsafe code, thread-local destructors, and wakers of scopes. [blocking_wakers.rs](../../crates/ritsu-core-proto/tests/blocking_wakers.rs) has fixed cases for the last two.

## Gate

[concurrent-types.txt](../concurrent-types.txt) names every public type that uses locks or
atomics, or lies in a channel or sync module. Each has a derived check, or a date and a
reason why not. [concurrent-types.py](../../scripts/concurrent-types.py) compares the list with
the sources in the stable suite. It was also part of the former local push gate;
[full Checks on CI](../ci.md#before-pushing-and-landing) now gates landing. A new type without an entry fails,
and so does an entry whose check or type is gone.

It reads the sources and not the compiled interface. It sees structs, not type aliases or
types that a macro makes. Until 2026-12-28 it also stopped at the first item for tests and
missed eight types. It cannot tell whether a specification is complete.

The same sequential model should later be the abstract state of the Verus contract.

## Further parts of a specification

| Part | For |
| --- | --- |
| `Spec::waiting` | Tells the state how many calls wait. `Notify` stores a signal only if nobody does |
| `Spec::may_be_stale` | A call that is one atomic load, such as `is_cancelled`. In Loom it can miss what another thread has just finished, which C11 allows |
| `Spec::resolve` | A type that promises one of several answers |
| `Spec::kept` | What a call may keep from others if its future was woken and is then only kept, see [below](#futures-that-are-only-kept). Nothing, unless a type says otherwise |
| `Generate::op_of` | Calls of one client, which can own an endpoint that a call borrows |
| `Generate::last` | The last call of a client. If it ends the waits of all others, a run can contain calls that block their thread. A lost wake is then a deadlock |

## The checker

It is our own, about 350 lines after Wing and Gong with the cache of Lowe. These
crates were read first:

| Crate | Why not |
| --- | --- |
| porcupine-rs 0.3 | Has the cache, but one next state per step and a result for every operation. Nothing for a dropped, pending or blocked one |
| stateright 0.31 | Accepts unfinished operations that may have taken effect. No cache, no way to forbid an effect, no blocked operations |
| lincheck 0.2 | Finished operations only, no cache, last change in 2023 |

None knows lines. The tests compare our checker with a list of all orders on 10,000
small random histories, with every rule for drops and lines.

## Does it find faults?

Each fault was put into a scratch copy of the channel. The number is the first seed that
finds it with the default effort, and `-` means not found. A run stops there, mostly
within 3 seconds. Loom with its small programs needs up to 10, and 26 when it finds nothing.

| Fault | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- |
| `earlier_waiter`, since removed, accepts the wait itself (`<` becomes `<=`) | 783 | 25 | - | 137 |
| `admits` serves a wait before an overdue earlier one (`>` becomes `>=`) | 4 | 0 | 2 | 0 |
| Overdue waits are counted from the wrong end | 55 | 8 | - | 8 |
| A dropped wait keeps its wake | 6 | 25 | 45 | 25 |
| A dropped wait keeps its reservation | 6 | 0 | - | 0 |
| Reserved units are given away | 23 | 0 | - | 0 |
| A wait that lost is not made overdue | 23 | 0 | - | 0 |
| A sender does not wake the next one | 8 | 42 | - | 42 |
| A receive from a full queue wakes nobody | 3 | 0 | 3 | 0 |
| No second look at the queue before waiting | - | 3 | 0 | 0 |
| The value of a dropped send leaks | 0 | 0 | 3 | 0 |
| Last in, first out | 0 | 0 | 1 | 0 |
| An overtaken wait does not forward its retry | - | - | - | - |

**Run all four.** The first fault is the reason: the small programs of Loom never reach it,
and the other three do. The missing second look is the opposite case. No sequence on one
thread can show it, and Loom finds it with its first program.

The first fault passed 3,000 cases of each present property test. A wait wakes itself
over and over and uses a processor while another one owns the unit. The harness reports
operations that wake each other forever, here with eight steps.

The locks, `oneshot`, the signals, `broadcast` and `watch` have their own clients, and the
channel has two more: one in which every client owns an endpoint and can give it up, and
one with receivers that block their thread. These faults were put into the locks:

| Fault | Client | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- | --- |
| A permit of a dropped wait becomes free, although others wait | semaphore | 1 | 1 | 96 | 0 |
| The same in the turnstile | rwlock | 0 | 4 | - | 1 |
| `try_lock` takes a lock that is reserved | mutex | 0 | found | 34 | 0 |
| A reader passes a waiting writer | rwlock | 0 | found | 0 | 0 |
| The last reader does not wake the writer | rwlock | 3 | 5 | 7 | 0 |
| The writer does not look again before it waits | rwlock | - | 48 | 7 | 0 |

And into the signals, the fanout channels and the ends of the bounded channel:

| Fault | Client | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- | --- |
| The signal of a dropped wait is lost | notify | 1 | 2 | 4 | 0 |
| Stored signals do not merge | notify | 0 | 1 | 25 | 1 |
| Cancelling wakes nobody | token | 4 | 1 | 0 | 1 |
| A broadcast receiver does not look again before it waits | broadcast | - | 0 | 0 | 0 |
| The same | watch | - | 2 | 0 | 1 |
| Closing wakes no receiver | broadcast | 488 | 12 | 0 | 12 |
| The same | watch | 70 | 14 | 21 | 2 |
| The last sender leaves the channel open | sides | 92 | 7 | - | 7 |
| The last receiver leaves the values behind | sides | 460 | 0 | - | 0 |
| A blocked receiver is not notified | blocking | cannot run | 0 | 0 | 0 |
| A batch from a full queue wakes no sender | blocking | cannot run | 9 | - | 6 |

And into the types at which tasks meet, hand over or initialize:

| Fault | Client | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- | --- |
| Setting an event wakes nobody | manual | 0 | 1 | 3 | 1 |
| A notification reaches the first listener only | event | 0 | 0 | 4 | 0 |
| No task leads a barrier | barrier | 0 | 0 | 1 | 0 |
| A dropped arrival still counts | barrier | 0 | 1 | 1 | 1 |
| The last unit of work wakes nobody | group | 0 | 1 | 0 | 0 |
| The same | latch | 4 | 3 | 6 | 3 |
| Leaving does not complete a phase | phaser | 21 | 0 | - | 1 |
| No second look before a wait | phaser | - | 1 | - | 6 |
| The same | versioned | - | 2 | 1 | 0 |
| A dropped receive keeps its wake | rendezvous | 9 | 1 | 18 | 7 |
| A dropped send leaves its offer | rendezvous | 0 | 4 | 47 | 4 |
| A send into an empty queue wakes nobody | priority | 6 | 3 | 0 | 3 |
| A receive from a full queue wakes nobody | priority | 0 | 3 | 17 | 3 |
| A read wakes no writer | pipe | 1 | 1 | 3 | 1 |
| Waiting tasks do not hear of the value | once | 2 | 3 | 0 | 1 |
| A dropped wait keeps its notification | condvar | 482 | 31 | 18 | 0 |
| `send_modify` overwrites an update in between | watch | - | 33 | 3 | 0 |

`ready` is the part of `JoinSet` that both task cores share. And into the sets of futures, `shared`, the mailboxes and the plain wakers:

| Fault | Client | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- | --- |
| A wake during the poll of a child is lost | set | - | 89 | 2 | 7 |
| The same | ordered | - | - | 1 | 5 |
| A woken child does not wake its task | set | 21 | 1 | 2 | 1 |
| The same | ordered | 10 | 0 | 1 | 1 |
| Outputs come as they complete | ordered | 30 | 7 | 40 | 7 |
| A dropped clone keeps the wake | shared | 174 | - | 13 | 47 |
| The end wakes no other clone | shared | 2 | 0 | - | 0 |
| A receive wakes no sender | mailbox | 4 | 1 | - | 1 |
| A send wakes no receiver | mailbox | 20 | 0 | 1 | 0 |
| A request loses the right to a reply | actor | 0 | 1 | 2 | 0 |
| `wake_one` wakes nobody | queue | 0 | 0 | 3 | 0 |
| A new waker does not replace the old one | waker | 33 | 0 | 0 | 0 |
| The end of a child wakes nobody | ready | 21 | 1 | 2 | 1 |
| No second look before a wait | ready | 21 | 2 | 2 | 1 |
| The newest child comes first | ready | 8 | 8 | - | 1 |
| A dropped wait takes a child along | ready | 94 | 8 | 54 | 8 |

The fault of the last receiver was not found at first, because no call could see the
values. The client asks for the length since then. A specification finds only what its
calls can observe.

The two marked `found` in the table of the locks ended the process before it could print the seed. The seed is
printed since then.

**Real faults found in the code on main: two**, both in the rate limiter, with 27 rows of
the gate checked.

`RateLimiter::acquire` counted itself as waiting under one lock and joined the queue under
another. A later call could get a place in between, take the tokens and so overtake a
larger request, which the documentation excludes. Loom finds it with seed 4 and Shuttle
with seed 5, in programs of four calls. Older tests missed it
for one reason: tests/time.rs polls all calls on one thread, and there nothing can come
between two steps of a single poll. The limiter had no Loom test, and the proof covers the
arithmetic of each step but not the order of two calls. The queue is now joined under the
lock of the count.

The second one needed 20 times the seeds of a push, Shuttle with seed 1338 and nine calls.
`try_acquire` reads the clock before it takes the lock. A call that was held up in between
acted at the time that it had read, after a waiter had been served at a later one. The
bucket then gained the period in between once more, and the next call got a token that it
should have waited for. A user could see two tokens at one moment from a bucket of one.
Each such token needs a call that is held up for a period, and over a longer time the
limiter never gave out more than its rate. The bucket now remembers the latest time that
any call has read. The proof had not excluded it, because it covered one refill for a given
number of periods. Which time a call acts at was an assumption that
[time.md](../time.md#rate-limiter-admission) named. The proof now covers the order of the
times, and tests/time.rs repeats the case on one thread.

The first repair was not enough. Only calls that ask for tokens passed on their time, and
seed 1639 has a waiter that gives up instead. So leaving the queue passes it on as well.

**A symptom had been explained away.** The specification accepted that `try_acquire` reports
a delay that is too long when it is held up, with the reason that enough tokens do accrue
in that time. That was the same fault. Without this exception, Loom finds it in the
programs of a push, and only without it seed 1639 fails. So an exception in a specification needs the question what else its
cause allows.

**The same shape elsewhere.** All reads of a clock and all atomic loads shortly before a lock
in ritsu, its HTTP, TLS and WebSocket crates and the prototype were read on 2026-12-28 for a value that
is used after it can be outdated. None is a fault:

| Place | Why it is safe |
| --- | --- |
| Timers of a worker and of the process | Two threads can fire the timers of one owner with different times. `examined` keeps the latest, which is the same repair |
| `Timer::poll` | It registers under the lock, and whoever fires timers looks after that. It can be late and not early |
| `TestClock`, `sim::Clock` | They read and move the time under their lock |
| `Interval`, `Retry`, `Timeout` of a stream, supervisor | One owner through `&mut`, so nobody acts in between |
| `Parker::park_timeout` | The limit counts from the call. The token is looked at again under the lock and at the end |
| Idle connections of the HTTP client | The time is read under the lock of the map, for ages and for new entries |
| Limits of HTTP, TLS and WebSocket | They belong to one task, or a changed deadline wakes the wait, which listens before it reads |
| Alarm of the prototype | The first deadline and the clock are read under its lock. That was a fault once |
| Timers of the prototype | What falls due after the read of the clock stays, and is the first deadline of the next sleep |
| `Bell` of the prototype | The rest of the limit is computed before the lock, so a sleep can end later by the time for which the lock is held |
| Lengths of queues before stealing | A guess about how much to take. The lock limits it to what is there |
| Readiness, spinning of the executor, file cursor on Windows | They look again after the lock, or the flag is set before what it guards |

Loops with a compare and exchange were not part of this. The types that have them are checked
by the derived checks or Loom.

**The exceptions in the specifications.** Each lets more than one answer pass, so each needs a
reason that a user would accept:

| Exception | Reason |
| --- | --- |
| `try_` calls report `Full`, `Empty` or `Queued` although a unit is there (`set_aside`) | It is set aside for a wait that was overtaken or is ahead. Documented, since 2026-12-28 at each call of the channel and the actor as well |
| `is_cancelled` and `OnceCell::get` can miss what just happened (`may_be_stale`) | One atomic load, and nothing orders it after the change. Only in Loom, and never older than what the previous call of the same thread saw. A thread can miss the same news twice, which this check got wrong until seed 20815000028 |
| `pipe` moves fewer bytes than possible | Documented. At least one, and never more than there are |
| `Shared::peek` can succeed before a wait has returned | The output is there. That it does not poll the future has a test of its own |
| `FutureSet` chooses among complete children | "As they complete". **This one was too wide**: a set that serves the last one first passed all checks, and could starve an output. Now an output that is ready has to come before all futures that are added later, which is documented too. With this fault, `sequences`, `threads` and `shuttle` fail |
| A call that is only kept holds up others (`kept`) | See [the table](#futures-that-are-only-kept). Documented for each type |
| The delay of `try_acquire` | Removed, see above |

The other types had proofs, property tests and Loom tests before. That nothing was found
in them says that those were good. The injected faults show that the checks can fail.

**A trap of the kernel that a random order hardly ever meets.** Setting a timerfd again forgets that
it went off. A worker that read the first timer of the prototype, and set the alarm after another
thread had set an earlier one that had passed, lost that timer. The simulation of the whole
scheduler has the alarm, but passed 4,500 random orders with this fault, once with a test
written for it. Loom finds it in 0.01 seconds in a
[model](../../crates/ritsu-core-proto/tests/alarm_loom.rs) with two threads, the alarm and a clock that
moves once. So give a small part with its own rule a small model, even if a simulation covers it.

**Loom can skip the order that a test is about.** In 16,000 orders of a
[test](../../crates/ritsu-core-proto/tests/timers_loom.rs), the first load of the main thread never came after the store of a
thread that it had just started. The wrong version that the test was written for passed. With the
two roles exchanged Loom finds it. The cause in Loom 0.7.3 is not known. So put the fault in, and
see the test fail, before you trust it.

### Futures that are only kept

Until 2026-12-28 each client polled or dropped every future that it had started. But a
`select!` with a long branch and a task that is busy only keep one. If its waker was called,
it holds what it was woken for, and others may wait although something is there. The new core had
such a fault: it woke one receiver of a socket, and one that was only kept held up the others
(d1b11ddb). It was found by hand.

In one of five programs some futures are now only kept, in `sequences` for a while and in
the others until the end. A call that then waits although it could return is a fault, whichever
of the kept calls take their share. All four checks find the old rule of d1b11ddb. tests/kept.rs
makes sure that such futures occur.

Most types of ritsu hand a unit to one waiter, so they hold up others by design. This is what the
specifications say. The checks fail for a narrower rule. Tokio 1.55.1 was run with the same
steps.

| Type | A kept call that was woken holds | Tokio | Documented in ritsu |
| --- | --- | --- | --- |
| Tasks, bytes and jobs of a scope in the new core | Its units and no more. `try_` calls get the rest | Has none | Yes |
| `Semaphore`, `Mutex`, `Notify`, `AutoResetEvent` | Its permit, the lock or the signal. `try_acquire` fails too | The same | Yes |
| `RwLock` | A read holds one share, others read on. A write keeps out everybody. Until 2026-12-28 a kept read held up all others | The same | Yes |
| `channel`, receive | One value | One receiver only | Yes |
| `channel` and `actor`, send | All free places for those that wait. `try_send` passes once | One place | Yes |
| `rendezvous`, receive | One value | Has none | Yes |
| `RateLimiter` | The turn, also if there are tokens for others | Has none | Yes |
| `OnceCell`, the call that initializes | The cell | The same | Yes |
| `Shared` | The output, until it is polled or dropped | Has none | Yes |

`Condvar` has no rule of its own, because its client holds a mutex. Broadcast, watch, the
events for all and the meeting points hold nothing. The pool of the HTTP client
has no specification. It hands out places with a `Semaphore`, so a kept request can hold one, until
the others give up after `acquire_timeout`. That is documented and has a test.

### What these checks cannot see

| Kind of fault | Why | What sees it |
| --- | --- | --- |
| A wrong specification | The checks compare with it. A promise that nobody wrote down is not checked, like the length after the last receiver | Review, mutations |
| Something that no call returns | Extra wakes, too many allocations, a slow path | Benchmarks, counted limits |
| Starvation without a promise | `priority` lets waiting senders race, so any order is right | Nothing. The documentation says so |
| A spent budget | No client runs in a task with a budget | Tests of `ritsu` |
| A waker or a destructor that panics or calls back | The harness has well-behaved wakers and payloads | Tests of `ritsu`, ritsu-stress |
| A destructor of a payload that blocks | Payloads end at once. Wakers do block | [Programs with code that stops](#code-of-the-user-that-stops) |
| A forgotten future or guard | Every client drops what it starts | Few tests |
| Real time | A specification can have a virtual clock, as the one of the rate limiter. The checks do not see a timer of the system that is late | Tests of the drivers |
| Rare orders of more than a few threads | Loom is complete for tiny programs only, the others are random | More seeds at night |
| Weak memory beyond Loom's programs | Shuttle is sequentially consistent, and real threads run on one kind of processor | Proofs in iRC11 |
| Counts of a standard `Arc` | Loom does not see them | Miri, ThreadSanitizer |
| Memory errors | A specification has no memory | Miri, ThreadSanitizer |

### What specifying says about an interface

- `Condvar` has no specification of its own. A wait touches a second object, the mutex, and
  its result means nothing without the condition. The client checks a counter that uses
  it. An interface that takes the condition is easier to use for the same reason.
- `Phaser` keeps the arrival of a dropped call, unlike every other type here. That needs
  the line "Nothing happened, but it had before", and a user can miss it as well.
- `pipe` promises a prefix of any length. Its specification has to accept several answers,
  see `Spec::resolve`. That is right for a stream, and callers need `write_all`.
- `Event::listen` and `ManualResetEvent::wait` take effect when they are called, all other
  waits at the first poll. The clients call and poll at once, so they do not see a caller
  that relies on one or the other.
- The rate limiter judges a call by the time at which it arrived. That looked like a
  specification as long as the code. One number is enough: the time at which the bucket
  is full again. A clock that moves is a call like any other.

All four checks of the channel need about 12 seconds of processor time together. Miri runs
`sequences` and `threads` with fewer seeds.

### Mutations on a push

Not worth it now. One mutation of `ritsu` takes about a minute, because three builds of
the crate and the tests follow each. A small change of the channel has dozens. The
night job takes 1,700 mutations of the channels, sync, primitives and the HTTP parser, and
since 2026-12-28 those of `time`, in
seven parts.

**First measurement**, one seventh of each area at 635a81ed, with the tests of the crate
and the derived checks together:

| Area | Noticed | Share |
| --- | --- | --- |
| channel | 36 of 39 | 92% |
| sync | 12 of 12 | 100% |
| primitives | 44 of 45 | 98% |
| HTTP parser | 60 of 64 | 94% |
| Together | 152 of 160 | 95% |

[mutate.sh](../../scripts/mutate.sh) runs them in a group of processes with 12 GB, checks first
that this limit works, and names each mutation when it begins. A runner was lost
once, and GitHub kept no log. In the next run of the same mutations, `==` instead of `!=` in
`listening` reached the limit, so that was probably the cause. To make up for one area, start the workflow with
`area` and `part`.

**The HTTP part outgrew its job.** On 2026-12-31 it reached the limit of 240 minutes with 284 of
347 mutations tested, and [its log](https://github.com/mkusaka/ritsu/actions/runs/52893090689)
ended without a verdict. The time went to:

| Step | Runs | Minutes |
| --- | ---: | ---: |
| Tests of noticed mutations | 266 | 151 |
| Of these, the unit tests of `ritsu-http`, 23 seconds in front of all others | 218 | 82 |
| Hangs up to the limit of 400 seconds | 7 | 47 |
| Builds | 284 | 42 |

The unit tests had taken 0.4 seconds the day before. A new test explains it:
`scripted_peers_see_only_legal_output` replays 3,000 inputs without optimization, before most of
the tests that notice a mutation.

All seven parts of the day before had 2,413 mutations and took 149 to 229 minutes, 1,306 together.
Cut into four, the longest piece of any part is 90 minutes, or about 120 at the pace of the
31st. So four jobs share the HTTP part of each night. A week still covers every mutation, with
the same tests and limits. The other areas took 12 to 131 minutes and stay in one job.

Two other ways were left out. Tests chosen by file could change what counts as noticed: 185
of the 266 fell to tests of `ritsu-http`, which run first, and nothing shows that the parser's own
would notice them too. A first pass with the tests of the parser alone could save time, but `--iterate` of cargo-mutants 27.1.0 removes the noticed ones before it cuts
the shard, so the second pass would test other mutations.

[mutation-gaps.py](../../scripts/mutation-gaps.py) called the unfinished part "273 of 273
mutations noticed, 100%". It now compares the results with the list of planned mutations, runs
also after the limit of time, and fails with `NO VERDICT`. A cancelled daily run also
no longer leaves the pass of the day before in place on the summary of a push.

A test that always fails notices everything. cargo-mutants tests only the mutated package without
a mutation, so such a test in another package would have gone unseen. [mutate.sh](../../scripts/mutate.sh)
runs the tests of all packages first, and their failure is `NO VERDICT` too.

**A hang can hide a survivor.** All tests take up to 150 seconds, and the limit was 180. On a
slow runner eight mutations that no test notices ran into it and counted as noticed. The
limit is 400 seconds now, and a hang counts only if the log shows a test that did not end.
Applied to the old runs, this gave four mutations that nobody had looked at. One of them got a test.

**The first run in four jobs.** In [run 52930586248](https://github.com/mkusaka/ritsu/actions/runs/52930586248)
three HTTP jobs noticed all of their 83, 92 and 90 mutations. The fourth noticed 71 of 81. All ten
survivors were in `kani_http.rs`, which only Kani compiles, so no test could notice them. `mutate.sh` now leaves
`kani_*.rs` out. The jobs took 64, 82, 109 and 63 minutes, so the longest was over the 90 minutes
measured before and under the estimate of 120.

**Swaps in test files.** Without `tests.rs` and `*_tests.rs` the swap tool lists 215 instead of 262 candidates in
the present core and 82 instead of 191 in the prototype, counted before compilation. Three jobs of run 52893090689 had 12 new survivors. Six were swaps in test files. Two more swaps
are in the list of accepted ones. Four showed missing tests, and each has one now: two swaps that would drop
a waker while a lock is held, an empty queue that is not reported as empty, and a wrong count of detached waiters.
The code was right in all cases.

A mutation that makes the tests hang counts as noticed, which are 8 of these. Mutations
that do not compile are left out. The other six parts follow in the next nights, so these
shares are a sample.

The eight survivors: three change nothing that anyone can observe, three make a
difference that is not worth a test, and two showed a missing test, for
`ManualResetEvent::is_set` and `Address::is_closed`. Both have one now. None is a fault
in the code.

The same part again at 1cc22441 noticed 155 of 168. In the HTTP parser it was 61 of 72, with
seven new survivors in code that had changed. All seven were missing tests. One was for
something that users rely on: adding a field to a received head. The other six were for
the size of the buffer. Both have a test now, which also catches an entry that was in the
list before. The code was right in all cases.

[mutation-gaps.txt](../mutation-gaps.txt) lists the accepted ones with a reason.
[mutation-gaps.py](../../scripts/mutation-gaps.py) fails the night job for a survivor that is
not in it, and prints the share and the number of entries that nobody has looked at. An
entry names the source line and not its number. If that line changes, the entry no longer
applies and the survivor counts as new.

With the derived checks alone, fair.rs and fair/reservation.rs had 14 survivors of 36. Nine
are in `grantable`, which only a spent budget reaches, one is for single endpoints and
four are the forwarding below.

### The fault that is none

An overtaken wait used to pass its retry to an earlier one. Without this no check failed,
also not in 150,000 random sequences. The fault `>` in `earlier_waiter` was the same one,
because the condition was then never true. The forwarding is removed, see
[decision 0075](../decisions.md#decisions).

**Nothing is lost, for any number of waits.** The invariant `covers` in
[fair_channel.rs](../../crates/ritsu/proofs/fair_channel.rs) says that every sleeping receiver
has at least as many woken waits before it as there are values, and every sleeping sender
at least one while a place is free. So the oldest wait is never asleep while a unit is
free. A wait loses only if the overdue ones before it cover all units. If one of them
sleeps, its own cover also covers the loser and everybody behind it. Otherwise they are
all awake and are the cover.

**What about a woken wait that is never polled?** Two tests asserted the forwarded wake, so
this had to be asked. The documentation of the channel promises no more than the invariant
says: a stuck receiver holds back one value, and a stuck sender can delay the others. A
[bounded model](../../scripts/retry-model.py) with up to four waits on each side shows what
the forwarding added:

- Receivers: nothing. The wait that it woke could never take a value at that moment.
- Senders: with two or more free places it could wake a second sender early. That needed a
  third one that was overtaken in the same moment, so nobody could rely on it. With and
  without it, a stuck sender can hold back several places.

The two tests now check the order in which the waits are served and who is woken. A new
one checks the promise about a stuck receiver.

## State

| Step | State |
| --- | --- |
| Specification, history, checker | Done |
| Bounded channel | Done, except the gaps below |
| Module for atomics, locks and time | Done for the channel. Plan [above](#replacing-the-two-loom-crates) |
| Simulated events, sockets and clock | Done. The first user is the prototype of the task core |
| Semaphore, Mutex, RwLock, oneshot | Done |
| Gate | Done, with 27 rows checked and 31 with a reason |
| actor, mailbox, FutureSet, OrderedSet, Shared, AtomicWaker, WaitQueue | Done |
| Notify, AutoResetEvent, CancellationToken, broadcast, watch | Done |
| JoinSet | Its set is done, see `ready`. The handles of the present core need an executor |
| Nightly jobs: 20 times the seeds, ThreadSanitizer, mutations | See [deep-checks.yml](../../.github/workflows/deep-checks.yml). ThreadSanitizer found nothing in its first run in CI |
| Wrong use that must not compile | Done for tasks and guards, see [misuse.md](../../crates/ritsu-check/src/misuse.md) |

Of the 31 rows without a check, most wait for the task core or a simulated driver. Open among
the rest is `Parker`, whose source runs in a Loom test of its own. `Retry` is not in the
list, because it belongs to one caller. tests/time.rs tests it.
