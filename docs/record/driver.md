# Worker-driven readiness

Every `Runtime` uses this driver by default on Linux and macOS. A parked
worker waits in its own epoll or kqueue instead of a condition variable, so an
event for its own task needs no second thread. While it has no sockets and no
timers it keeps to the condition variable. It also sleeps no longer than until
its next timer, see [timers](#timers). Select the process-wide reactor thread,
with a second thread for timers, with
`RuntimeBuilder::io_driver(IoDriver::ReactorThread)`. A `LocalExecutor` keeps
those threads unless it is created by
`LocalExecutor::with_io_driver(IoDriver::Worker)`. Other targets have only the
threads. The [evaluation](../defaults.md) lists what the default gains and costs.

## Decision

| Question | One shared queue, polled in turns | One queue per worker |
| --- | --- | --- |
| Socket moves between threads | Nothing to do | The registration must move |
| Event for another worker | The poller must wake it, as the thread does now | Rare after the move |
| Polling worker starts a long poll | Every parked peer loses its events until someone takes over, so each turn needs a handoff | Peers poll their own queue |
| Waking a parked worker | Needs to know who polls | Always the same queue |

Tokio shares one queue. That fits, because a task woken by the poller usually
runs on the poller. A started Ritsu task never leaves its owner. In a two
worker exchange about half of all events would still cross threads, and more
with more workers. The same rule makes a private queue safe to reason about:
the thread that waits for the events is the only one that can run the tasks.

**Choice: one queue per worker.** The cost is moving registrations and
covering a worker that does not poll. Both are below.

async-io lets any block_on caller drive one shared queue with a helper thread
that backs off. The watchdog here borrows the backoff, but the helper never
competes for a queue that is being served.

## Who polls

| Queue | Polled by |
| --- | --- |
| Shared | The reactor thread, always |
| Private | Its owner when it parks, and without blocking every 50 µs while it has sockets or timers, see below |
| Private with sockets or timers, owner stuck in one poll | The reactor thread, once every 10 ms |
| Private, owner not running | Nobody. No wait may depend on it, see below |

### While the owner is busy

A turn is one poll of a task or root, or one scheduler iteration of a ticket
worker. The owner reads the clock at the end of each turn and looks at its
queue if 50 µs or 255 turns have passed since the last look. An event is
delivered in less than 50 µs plus the length of one turn. With turns of 50 µs
or more that is the end of the running turn. The count is a second bound that
needs no clock. It rarely comes first.

A look costs about a microsecond. One every 50 µs at most keeps the share of
the time small, also for a worker with a single idle socket and many timers.
The count used to be 32, and very short turns such as those of timers then
looked several times as often. Looking less often after several looks that
found nothing would break the bound for a socket with rare events.

**Without sockets and timers there is no look between turns.** The owner then
does not read the clock either. With timers alone a look compares the clock
with the next deadline and makes no system call. The owner cannot miss
anything:

- Only the owner registers in its queue. A socket is created with the driver of
  the current thread and moves to the driver of the current thread, never to
  that of another. So no registration appears during a turn of someone else.
- The number of registrations is stored with the table locked, after every
  change. The owner's own change is ordered before all later ones, so it never
  reads zero while one of its sockets is live.
- Other threads only remove. If the owner sees that late, it looks once too
  often.
- An interrupt can be left in the queue. It was meant for a park that has
  already ended, and the token carries the notification. It makes the next park
  return early.
- The clock is not reset meanwhile, so the turn of a first registration ends
  with a look.

The same holds for timers, which have a count of their own. The watchdog also
skips an owner that has neither. A wait on its queue needs a registration
there.

An average of past turns would need fewer clock reads. It reacts late when
long turns follow short ones, and then this bound does not hold.

**The place in the run queue matters as well.** Take four tasks that yield
after turns of length T. The reactor thread queues a ready task during the
running turn, so it waits for the rest of that turn and three more, at most
4T. If the owner looks only after the running task is back in the queue, a
fifth turn comes first. The local executor, which
also runs the workers, looks between the poll and that return. Events then keep
their order of arrival.

The table counts the long turns that start between an event and the poll of
its reader, in 15 runs. It does not depend on the load of the machine.

| Driver | Without the time bound | With it |
| --- | --- | --- |
| Reactor thread | 3 | 3 |
| Worker | 4 to 7 | 3 |

The turns took 2 ms, so the watchdog cut the numbers without the bound short.
It no longer matters here. It only acts on a turn of more than 10 ms, and the
tasks of an owner cannot run during its turn anyway.

Tokio looks after 61 polls and still halves these delays in the
[comparison](../defaults.md#skew). According to its source, an idle worker waits
in the shared queue, takes the event at once and runs the task itself. The
price is that busy tasks delay every socket of the runtime. Going below 4T
here needs started tasks that move, or ready tasks that overtake queued ones.
Both change the scheduling contract and are not done.

## Parking

Each owner has a token with three states: empty, parked and notified. It
behaves like the token of `std::thread::park`.

1. The owner checks its run queue, then changes empty to parked. If the token
   was notified it takes it and returns without sleeping.
2. It waits, resets the token, then dispatches the events.
3. A waker publishes its work first, then swaps in notified. Only the caller
   that saw parked ends the wait. Each sleep thus gets at most one signal,
   however many tasks are submitted.

| The owner has | It waits in | A waker signals |
| --- | --- | --- |
| Sockets or timers | Its queue | An eventfd or a user event, which nobody has to read |
| Neither | A [condition variable](../../crates/ritsu/src/io/plain.rs) | The condition variable |

Without sockets and timers nothing but a waker can end the wait, and only the
owner can add one. The queue would be a detour: on Linux a write to an eventfd
goes through epoll to the sleeper, where a futex wakes it directly. The default
driver sleeps the same way. Tokio also lets only the worker that holds the
driver wait in epoll and parks the others on a condition variable.

The owner stores its choice before the token becomes parked, so a waker that saw
it parked reads that choice. If it reads a later one, the sleep it had to end is
over already, and its signal is one early return at most.

All updates are read-modify-write operations on one word, so either the owner
sees the token or the waker sees parked. An interrupt is a kernel event and
stays queued if the owner has not entered the kernel yet. The condition variable
has a lock for that. Remote wakes,
spawns, idle workers called to steal, shutdown and timers of the timer thread
all use this path. The timers of the owner itself limit its wait instead.

An early return is always allowed, because every caller checks its queues
again. If another thread ever takes an interrupt from the queue, it must send
it again.

The token belongs to the driver, not to the thread. User code that runs on a
worker between its last scan and the sleep, such as a waker, can consume the thread's
park token but never this one. Without a driver the executor sleeps on a
condition variable, which no callback can consume either.

A waker holds the token strongly and the queue weakly. Keeping a waker does
not keep a descriptor open.

## Timers

A timer waits with the owner that polls it. [Time](../time.md#who-fires-a-timer)
describes which thread fires which timer. This is the owner's side.

| Question | Choice | Reason |
| --- | --- | --- |
| Storage | One map per owner behind a mutex, held by the driver and by each registered timer | Any thread can drop or reset a timer. A kept timer keeps no descriptor open |
| Who adds | Only the owner, when it polls the timer | The owner knows its next deadline before it sleeps. No other thread has to wake it for an earlier one |
| Limit of a sleep on Linux | A timerfd in the epoll instance | See below |
| Limit of a sleep on macOS | The timeout of kevent, at most a day | It takes nanoseconds. The bound is a precaution against kernels that reject very long ones |
| Order after a wait | End the park, tell the watchdog, deliver events, then fire what was due when the wait ended | A blocking waker is covered by the watchdog |

**Why a timerfd.** epoll_wait takes milliseconds. epoll_pwait2 takes
nanoseconds but needs Linux 5.11, and according to the kernel source both may
end late by a thousandth of the timeout and at least by the timer slack of the
thread, 50 µs by default. That is 100 µs for a period of 100 ms, more than the
delay to be removed. A timerfd has no slack. It costs a system call when the
next deadline is earlier than the one it is set for, or when that has passed.
A cancelled timer leaves it set, so the owner wakes up early at most once for
it. A server that arms and cancels a timeout for each request thus makes about
one such call for each length of the timeout, not for each request.

A timer never fires early. The limit only ends the sleep. The owner then reads
the clock and fires what is due.

The timerfd shares the token of the interrupt. If the watchdog takes its event,
it sends an interrupt, and it fires the due timers itself.

## Timed waits outside of the driver

On macOS, `Condvar::wait_timeout` and `thread::park_timeout` can end 160 ms late.
The delay does not depend on the length of the wait. These are 10 waits of 1 s per kind
in the [first run](https://github.com/mkusaka/ritsu/actions/runs/52106519904) on
macos-15:

| Wait | Least | Median | Most |
|---|---:|---:|---:|
| Worker driver, kevent | 0.2 ms | 2.8 ms | 7.4 ms |
| Timer thread, on a condition variable then | 9.4 ms | 92 ms | 160 ms |
| `thread::park_timeout` | 3.7 ms | 89 ms | 151 ms |
| `Condvar::wait_timeout` | 3.0 ms | 94 ms | 160 ms |

A wait whose end a user can see therefore uses `TimedCondvar` in
[timed.rs](../../crates/ritsu/src/timed.rs). A timed wait blocks in a kqueue of its own
there, and a wait without a limit still blocks in the condition variable. The kqueue
is created by the first timed wait. If the process has no descriptor left, the wait
falls back to the condition variable. On other systems the type is only that.

| Wait | On macOS |
|---|---|
| `Parker::park_timeout`, for code outside of an executor | kqueue |
| End of the workers and of a graceful drain in a bounded shutdown | kqueue |
| Timer thread | kqueue |
| Worker driver, reactor thread and watchdog | kqueue, as before |
| Keep-alive of a blocking thread | Condition variable. Nobody waits for its end |
| Retry of 1 ms after a failed queue or terminal | Sleep. These only prevent a tight loop |
| Poll every 100 ms for an orphaned child that cannot be watched | Sleep. It only collects the process |

**No lost wake.** The waiter says under the mutex which way it is going to block. A
notifier changes the condition under the same mutex, so it either sees that choice or
the waiter sees the change. An event sent before the wait stays in the kqueue. A late
one ends a later wait early, and each caller checks its condition in a loop. The
[Loom model](../../crates/ritsu/loom/tests/timed.rs) covers both kinds of wait, with
notifications inside and outside of the mutex.

**Budget of a bounded shutdown.** The demo may end 100 ms after its deadlines on the
runner above. The worst times measured there were 15 ms until the signal arrived and
56 ms for the exit of the process. Two waits with a limit follow each other in the
runtime, for about 8 ms each. That adds up to 87 ms.

The [run at 6cb2f87e](https://github.com/mkusaka/ritsu/actions/runs/52120336621) has 100
shutdowns per kind of blocked work on macos-15. These are the times past the deadlines:

| Blocked in | Before, median / most | After, median / most |
|---|---:|---:|
| A poll | 179.8 / 321.9 ms | 15.0 / 36.9 ms |
| A destructor | 178.0 / 313.4 ms | 16.3 / 31.5 ms |
| The blocking pool | 0 / 0 ms | 0 / 0 ms |

A timer thread now ends a wait of 1 s at most 12.3 ms late there. The exit took at most
3.2 ms, because the test no longer asks for it between sleeps of its own.

NOTE_CRITICAL would end a wait within about 0.05 ms, but it asks the system to give up
saving energy, and the budget does not need it.

## Sockets that move

A socket registers with the driver of the thread that creates it, or with the
reactor thread if there is none. Before each wait the current thread compares
the socket's home with its own driver:

| Home | Current driver | Action |
| --- | --- | --- |
| Same | Same | None |
| Shared or private, never moved | Another driver | Move to the current driver |
| Private, never moved | None | Move to the reactor thread for good |
| Private, moved before | Another or none | Move to the reactor thread for good |
| Shared for good | Any | None |

An accepted connection thus follows its task once. Halves used on two workers
end on the reactor thread, which is the behavior without this option.

A move adds the new registration before it removes the old one. Both point to
the same wait queues. Adding reports readiness that already exists, so an
event lost with the old registration shows up in the new one. A failed move
is returned from the read or write. The old registration is unchanged and the
call can be repeated.

On macOS a queue identifies a registration by its descriptor number, and each
queue keeps its own table of numbers:

| Case | Result |
| --- | --- |
| Wrapper leaked with a borrowed descriptor | Its number stays reserved in its current queue only, and is released once the descriptor is closed and the number registers there again |
| Socket moves into a queue where a leaked wrapper had its number | The closed owner is evicted first. If it is still open, the move fails with AlreadyExists |
| Evicted wrapper dropped or moved later | It leaves the new owner of the number alone |

A user's `as_fd` always runs before a registration takes any lock.

The order of a wait is subscribe, check the home, try the operation again.

## When the owner leaves

run_until and a worker's main loop attend their driver. On exit, also by a
panic, the owner first stops being the current driver and then notifies every
wait on that queue and wakes every timer. A wait that survived, for example in
a future sent to another thread, tries again and moves its socket or timer. For
a local executor this means one extra poll per waiting task and call of
run_until.

A callback that runs in a look can block until `shutdown_timeout` has given the
worker up. The worker therefore checks for shutdown again after a look that ran
between the admission of a task and the next poll. Everywhere else the check of
the next admission comes first. Looks that were skipped cost nothing.

A nested run_until or `Runtime::block_on` hides the outer driver, so waits
inside it move to the inner driver or the reactor thread.

## Watchdog

A task can block its owner while something waits on that queue or for one of
its timers. Examples are a foreign block_on inside a task, or the other half of
a split socket. The reactor thread covers this:

- While any owner is awake it checks every 10 ms. An owner that is awake and
  has not polled between two checks is stuck, and the reactor thread takes
  one round of its events and delivers them. Then it fires its due timers.
- When every owner has been parked for a full check it sleeps without a
  timeout. It announces that first and then looks at the owners again. An
  owner leaving park changes its state first and then looks for the
  announcement. With a fence on both sides one of them sees the other, and
  the owner wakes the reactor thread.

An idle process therefore has no periodic wakeups. A stuck owner delays
events and timers for others by up to about 20 ms. The owner can come back
meanwhile. Then both threads fire timers, each timer once, and wakers of
different timers can run at the same time.

## Failure and shutdown

| Case | Result |
| --- | --- |
| The queue, interrupt or timerfd cannot be created | That worker uses the reactor and timer threads. `Runtime::polling_workers` reports how many poll |
| Waiting on a private queue fails | Its sockets report the error, as with the reactor thread. The owner sleeps in 1 ms steps and still fires its timers. New sockets and timers use the threads |
| Runtime dropped, sockets kept | They move on their next wait |
| shutdown_idle_reactor | Returns false while a driver exists, because the watchdog needs the thread |

## Invariants

1. A wait never starts on a queue whose owner is not attending it.
2. An owner that stops attending notifies all waits after it stopped.
3. A registration is added before the old one is removed.
4. Whoever takes an event from a queue delivers it, including an interrupt.
5. An owner sleeps only after its token was empty: in its own queue, or beside
   it if it has neither sockets nor timers.
6. A busy owner with a registered socket or timer looks at the end of the
   first turn that ends 50 µs or 255 turns after its last look.
7. Only the owner adds a registration to its queue or a timer to its map.
8. The reactor thread sleeps without a timeout only if all owners are parked
   or gone.
9. An owner reads its next deadline after its token was empty, and nothing runs
   on it before the wait.

1 and 2 give no lost wake across owners. Suppose a wait passes the home check
and the socket then moves to a queue whose owner leaves. The subscription
came first, so the notification of 2 reaches it.

## What is checked

| Part | Check |
| --- | --- |
| Token, watchdog handshake | Loom compiles [parker.rs](../../crates/ritsu/src/io/parker.rs) in [io_driver.rs](../../crates/ritsu/loom/tests/io_driver.rs). Models with three threads explore up to three preemptions |
| Where the owner sleeps, against a waker that is late | Loom, with the production [condition variable](../../crates/ritsu/src/io/plain.rs) and token. driver-token.py pins the order of the choice |
| Interrupt taken by the watchdog, moves, an owner that leaves | Loom, against a model of the kernel queue and of the registration. This is not the production code |
| Sleep until a deadline against a cancellation, a remote wake and the watchdog | Loom, with the production token and [deadline steps](../../crates/ritsu/src/io/deadline_steps.rs). The alarm and the clock are modeled |
| When the timerfd is set | [driver-token.py](../../scripts/driver-token.py) projects `Alarm::set` for Verus: it goes off after now and no later than the next deadline |
| Timers that move, relief, order, hostile wakers, failure | [Unit tests](../../crates/ritsu/src/io/deadline_tests.rs) |
| Timers with and without stealing, changes from other threads, fallback to the timer thread | [Timer tests](../../crates/ritsu/tests/driver_timers.rs) and [thread tests](../../crates/ritsu/tests/driver_timer_thread.rs) |
| Moves, eviction, relief, failure of a queue | [Unit tests](../../crates/ritsu/src/io/worker_tests.rs) on private queues |
| Races with parking with and without stealing, blocked workers, sockets outside a runtime | [Integration tests](../../crates/ritsu/tests/io_driver.rs) |
| Descriptor leaks and reactor shutdown | [Shutdown test](../../crates/ritsu/tests/io_driver_shutdown.rs) |
| All stress suites | `RITSU_STRESS_IO=worker cargo +stable test -p ritsu-stress` |

Nine deliberate faults in the code or the models, such as a skipped interrupt, eviction or relief, each
failed at least one model or test. A complete Verus proof of the watchdog protocol remains open.
`scripts/drive-proof.py` checks how often a busy owner looks at its queue.

## Measurement

`worker_tcp` has two rows for this option, `fixed-worker` and
`stealing-worker`. Everything else in them equals `fixed-native` and
`stealing-native`. The [samples](../../perf/worker-driver-macos.csv) come from
three runs of eleven rotating rounds on a ten-core Mac with a load average
near 290. Values are p50 in microseconds over 33 rounds.

| Row | Readiness | Median | Minimum |
| --- | --- | ---: | ---: |
| fixed-native | reactor thread | 29.2 | 25.2 |
| fixed-worker | worker | 22.9 | 20.0 |

| split-tokio | each endpoint | 22.8 | 19.2 |
| shared-tokio | workers | 25.5 | 21.1 |

The option beat its own default in 31 of 33 rounds. It won about half of the rounds against split Tokio, so no
difference to Tokio can be claimed. The first run was much slower for every
row. Tail latency on this host only reflects the load.

This is one connection on loopback. Not measured yet: Linux, many
connections per worker, CPU time, idle cost and the price of a split socket.
The Linux worker TCP workflow includes both rows.

## Open

- An owner that wakes up for a timer after a rest of the watchdog interrupts it
  once, as for a socket event.
- A socket that moves between more than two threads stays on the reactor
  thread, even if it later settles on one worker.
- With a registered socket or timer the clock is still read after every turn,
  about 25 ns.
- The bound of 255 turns and the 10 ms check are not tuned. For 50 µs see the
  [decision](../decisions/0015-look-interval.md).

The default changed after two complete Linux runs with the skipped looks and plain
sleeps, see the [decision](../decisions/0012-worker-driver.md).

### First Linux run

The [Linux worker TCP run](https://github.com/mkusaka/ritsu/actions/runs/52028493461)
on 1d94e0b measured both modes with real epoll for the first time. The
hosted runner passed its idle and steal checks. These are medians of the
per-row percentiles, in microseconds.

| Mode | p50 | p99 |
|---|---:|---:|
| fixed, reactor thread | 34.3 | 45.1 |
| fixed, worker | 21.2 | 28.5 |
| Tokio, split runtimes | 21.2 | 30.2 |
| Tokio, shared runtime | 13.0 | 18.6 |

Worker mode lowers the median by 38 percent and matches Tokio when both
sides stay on fixed threads. The remaining gap to a shared Tokio runtime
comes with tasks that may run on the same worker, which Ritsu does not do
after a task has started. One loopback connection says nothing about many
connections, idle CPU or fairness.

### Competition on fixed endpoints

[Linux run](https://github.com/mkusaka/ritsu/actions/runs/52029637198/job/160872715815)
on `99562680` passed the idle and steal checks. All nine cases ran in
each of nine rotating positions, 4,096 measured round trips per case per
round. The entries below are medians of round p50 / p99 in microseconds.
[Raw rows](../../perf/competing-99562680.csv) use nanoseconds.

| Yielding tasks on client / server | Reactor thread | Worker | Tokio |
| --- | ---: | ---: | ---: |
| 1 / 1 | 25.00 / 33.78 | 12.72 / 18.72 | 10.55 / 16.11 |
| 8 / 0 | 32.46 / 43.19 | 17.27 / 25.72 | 16.86 / 23.35 |
| 0 / 8 | 32.08 / 42.36 | 17.32 / 24.50 | 16.61 / 23.13 |

Both Ritsu endpoints check that worker polling is active when requested.
Every competitor must complete a turn. This measures a single connection
on local executors. It cannot establish starvation freedom or idle cost.

### 128 live sockets on Linux

[Run b60c6425](https://github.com/mkusaka/ritsu/actions/runs/52030321613/job/160874951860)
used a separate blocking client and a single server executor. After a
warm-up exchange and one second idle, the client sent one distinct frame
per socket and checked all 128 replies before starting another wave.
Each [raw row](../../perf/many-b60c6425.csv) covers 255 measured waves.
A final untimed exchange keeps the server alive for CPU sampling.
All modes use the same Ritsu join_all child set. These times include
the client's serial work and do not measure individual socket latency.

| Server | Median wave p50 (ms) | Median wave p99 (ms) | Median server CPU (ms) |
| --- | ---: | ---: | ---: |
| Ritsu reactor thread | 2.461 | 2.620 | 570 |
| Ritsu worker | 1.166 | 1.662 | 270 |
| Tokio current thread | 1.166 | 1.269 | 250 |

The three rotations each used fresh processes. Idle CPU advanced by zero
ticks on all nine rows at 100 ticks per second. Smaller differences are
unresolved. Host load checks covered the preceding competition benchmark.
Repeat with longer idle windows and independent client scheduling before
making a default decision. Worker polling still trails Tokio at p99 here.

### Migration proof boundary

Under the registration mutex, the placement decision admits at most
one successful move to a private queue and at most one subsequent
move to the shared thread. A private address must differ from both
sentinels. The [registry client](../../crates/ritsu/proofs/registry.rs)
checks this bound for finite histories including failed attempts.
It checks transfer separately on two tables using production publish,
lookup and detach. Both routes refer to the same interest during overlap
even if token numbers coincide. Failure leaves the old route live.
The source check guards the locked decision and call order.

The proof projects Arc identity onto a label. Address lifetime, lock
exclusion, the fast atomic lookup, queue health and OS delivery are
assumptions. Duplicate callbacks on a held interest are possible.

[Linux worker stress](https://github.com/mkusaka/ritsu/actions/runs/52031236152/job/160877966745)
at `b59f919a` passed 67 release stress tests with two intentional
harness fixtures skipped and all 14 driver and shutdown tests. The
base seed was 52031236152. Repeating a seed cannot fix thread timing.

### Notification accounting

The [token check](../../scripts/driver-token.py) checks coalescing in
one modification order. It reads the token constants and method bodies,
replacing each RMW with its state transition. A second notification can
arrive between a failed prepare CAS and the owner's clearing swap.
The owner then rechecks work. In every legal finite prefix a pending
notification either stays in the token or has requested an interrupt
for a parked owner. Extra notifications preserve the request.

The checker verifies the source bridge to queue.interrupt. It assumes
a live queue for the parked owner, publication before notify and a
queue check on resumption. It does not prove acquire/release visibility,
kernel wakeups or watchdog progress. Loom runs the production atomics.

### Alternating duplex replay

[Linux run 52032672045](https://github.com/mkusaka/ritsu/actions/runs/52032672045)
on `5c7985fc` ran 16 concurrent copies per job for six minutes.
Every copy completed. The table sums each job's finished rounds.

| Alternating echo | Reactor thread | Worker |
| --- | ---: | ---: |
| Plain TCP | 6,396 | 8,425 |
| TLS | 3,158 | 4,181 |
| Unsplit TLS | 3,267 | 5,278 |

The virtual clock test isolates starvation when the read window repeatedly
misses the handoff. The loaded replay saw no timeout in 30,705 runs. These
are independent stress jobs with different scheduling. Their counts are
not comparative throughput measures.

### Checking the busy turn

The driver-token check projects Poller::turn and checks the clock
comparison, initialization and reset against the source. Verus checks
that a step with a registered socket or timer that does not serve consumes one
of the 255 remaining turns and has sampled an age below 50 microseconds. Without
either it changes nothing. The check also covers how both native tables and the
timer map update their counts and who can register. Either threshold triggers
service and resets the count. Removing either trigger must fail.
The input is the elapsed time at that boundary, rounded down to whole
microseconds. Clock accuracy, calls to turn, the end of a running poll,
a healthy queue and successful delivery are separate obligations.

### Private driver token visibility

The [iRC11 client](../../crates/verus-memory/irc11/driver_token.rs) uses
the same park CAS and token swaps as the driver and Loom. The owner
attempts EMPTY to PARKED. A failed CAS leaves the atomic history alone
and the owner resets by exchange. Each publication sets NOTIFIED and
owes an interrupt precisely when the previous byte was PARKED.

Given a successful park, a nonempty sequence of publications, and a
resume on the same uninterrupted modification order, only the first
publisher owes an interrupt. The reset acquires every publication.
The history and role ordering are premises. The proof does not derive
the OS wake, watchdog scan, or eventual owner service. A negative
control discards the first publisher's interrupt obligation.

The watchdog's end and disturb paths use the same AcqRel exchange
on a separate boolean. Starting from an announced rest, any number
of owners may reach that exchange before the watchdog. Only the
first can take the true flag. The watchdog detects an earlier claim
and acquires each intervening owner's view. This is conditional on a
single uninterrupted rest interval. The SC announcement, the two
fences, the preliminary load and the quiet scan are checked by the
source projection and Loom, outside this weak RMW chain.

The active_owner client projects the actual quiet predicate. If a
continuously attended, active owner is missed, the other fence order
forces a sufficiently recent announcement sample. An earlier claimant
or a contender between the sample and exchange may already own the
interrupt. The client checks the union of these cases and the owner's
own request against the watchdog end. SC fence ordering, per-location
visibility bounds, continued attendance and no re-park are assumptions.

The park CAS now exports the successful RMW record or an unchanged
atomic permission on failure. Between a previous reset and failed-park
cleanup, any nonempty run of publications incurs zero interrupts.
The cleanup exchange acquires every publisher's starting view, even
when more publications arrive after the failed CAS. This argument uses
the modification order of both resets and the intervening swaps. It
does not infer a latest value from a failed CAS or prove that the
owner reaches cleanup.
