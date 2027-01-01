# Requirements for a task core with tasks that move

The goal is to let a started task move when its worker stalls, while keeping
local futures on their owner. The prototype has to earn its place against
both current Ritsu and Tokio. **Current Ritsu remains the default.**

- [Goals](#goals-for-stages-1-and-2) and [replacement criteria](#conditions-for-replacing-the-present-core) define success.
- [Queue model](task-core-queues.md) → [measured p99 gap](task-core-tail.md) → [per-worker experiment](task-core-shards.md) traces the hypothesis and the results.
- [Route to replacement](#route-to-replacement) describes the joined trial, its limits and the order of checks. See also the [roadmap](plan.md#direction-from-2026-12-27) and [replacement plan](task-core-stage2.md).
- [Mixed task sizes](mixed-task-sizes.md) covers FIFO, long polls and prior art including Go, Tokio, Chromium and PostgreSQL.

The requirements below predate the prototype. See the [security policy](plan.md#security-policy).

## Four separate questions

| Question | Answer |
| --- | --- |
| Who owns the memory of a task? | Reference counting. The allocation is never reused while an old waker can reach it |
| Where does it run next? | A preference only: the worker that woke it. An idle worker may take it. A wake from outside a worker goes to the shared entry |
| Who pays for it? | The scope in which it was spawned, on whatever worker it runs |
| When is its memory free? | The payload goes at the end of the task, the header with the last reference |

## Invariants

| Number | Invariant | Evidence |
| --- | --- | --- |
| 1 | At most one execution right exists per task. It is needed to poll **and to destroy** the future. Cancellation is only a request to its holder | Verus, inductive over any number of workers |
| 2 | A wake that is accepted leads to a later poll or the end of the task, across moves and merged wakes. The poll sees everything written before the wake | Verus for the state, iRC11 and Loom for visibility |
| 3 | The end is final. One result, one destruction, one return of the charge to the scope | Verus with linear resources |
| 4 | Moving a task changes neither its scope, deadline, budget nor its task-local values. Detaching a handle does not leave the scope | Verus for the accounting, property tests |
| 5 | A worker that stops hands over every queued task and every pending wake first | Verus, Loom |
| 6 | An operation keeps its buffer and driver entry until the kernel is done, wherever the task is | Present ring and registry proofs, extended to moves |
| 7 | A runnable task that can move gets service while some worker is not blocked. A pinned task depends on its worker | Temporal proof with stated fairness |

The [prototype](task-core-prototype.md) proves 1, 3 and the state part of 2 for any number
of threads. That proof assumes sequential consistency, so the word of a task uses only
SeqCst operations. They [cost nothing](task-core-prototype.md#memory-orderings).

If invariant 1 is found broken at run time, the process ends. Memory may be damaged,
and catching a panic does not repair that.

## Shape of the first version

- One allocation for a task that can move, `Arc<Task<F>>` with the standard `Wake`.
  No own reference count and no raw waker. The standard library then also guards
  against overflow of the count. Replace it only if a measurement asks for it.
- The unsafe code is one private module: storage of the pinned future, exclusive
  projection, destruction in place and the `Sync` implementation. Queues, policy,
  join and scopes stay safe. Address stability and aliasing are checked by Miri and
  review, because Verus [cannot check a pin into a shared cell](task-core-prototype.md#pins-in-verus).
- A future that is not Send stays in storage of its worker behind a header that is
  Send. It may take a second allocation.
- A socket stays registered with the driver that has it. A task that moved is
  normally woken there and so returns. Compare this with the present move of the
  registration.

## Limits for clients

The runtime cannot know who a client is. The application opens a scope for each one.

- A scope can limit live tasks, blocking jobs and time. Bytes are charged by the
  protocol crates. A child inherits the scope.
- Inside a limited scope `try_spawn` fails and an asynchronous form waits. A plain
  `spawn` without a scope does not fail.
- The charge comes before the work is built and ends when the resource is gone.
- Without a limit there is no atomic operation for it. No poll walks a chain of scopes.
- Blocking work has classes with a reserved share each, below one limit for the process.

## Known traps

| Trap | Consequence |
| --- | --- |
| A stale waker keeps the whole allocation, including the space of a large future | Measure retained bytes. Large futures get their own box |
| Thread-local values differ after an await | Document it. Never use the worker or a thread-local value for authorization |
| A task-local scope dropped inside `with` of the same key shows its destructors the outer value, see [task_local](../crates/ritsu/src/task_local.rs) | Do not base authorization on task-local values in destructors |
| A blocking poll or destructor cannot be interrupted | Hostile code needs a process of its own |

## Smallest set of mechanisms

| Mechanism | Holds | Replaces |
| --- | --- | --- |
| Task | The allocation and its execution right | Submission box, result pair, signal, recycler |
| Scheduler | Queues of execution rights and the sleepers | Inbox, worker as a root future, return handshake, vacancy for workers. A local executor is the same with one worker |
| Driver | Turns events and deadlines into wakes | Reactor thread, timer thread, watchdog, two driver modes |
| Scope | Ownership, cancellation, charges and joining | Limits per worker, separate rules for groups |

Moving a task passes on its execution right and nothing else. Its owner, its
charges and its sockets do not change.

### Scheduler, first version

- Each worker has one mutex around a FIFO of tasks that can move and a FIFO of pinned
  tasks. A mutex keeps the first version simple and
  serves later as the reference for a lock-free queue.
- **It starts with a plain FIFO.** An [earlier experiment](../perf/wake-order.md) with
  a slot for the latest wake cut the p99 of a pair of tasks from 2,794 to 140 ns
  beside 32 others, but raised that of the others from 2.9 to 37 µs. The slot is a
  second variant. If it is used, other workers can steal it. Tokio's is private, and
  a task there waits while its worker is stuck, which breaks invariant 7.
- An idle worker takes half of a FIFO, at most 32. That alone left unequal queues and a
  [high p99](task-core-prototype.md#why-the-p99-with-1000-connections-was-high), so busy workers
  now even theirs out at each look. A spawn or wake on a worker stays there,
  and a sleeper is told only if a task waits behind another one.
- **Changed after the first version:** that rule alone breaks invariant 7. A single task
  that is queued during a long poll tells nobody, and a sleeper without a limit never
  looks. So every worker looks at the others once in a millisecond, also from its sleep,
  and while any worker is awake at least one sleeper has that limit. An idle worker then
  takes any waiting task.
- **The cost does not grow with the workers.** One sleeper looks at a time and hands that
  on, for any number of workers. It reads the state of the workers that are awake. A busy worker looks at the next
  one that is awake, and further only past stuck ones. So each worker is looked at by one
  other. **How soon a stuck one gets help depends on the case,** see the table below.
  An idle process has no timed wakes. See the [counts](task-core-prototype.md#cost-of-looking)
  and the [options](task-core-prototype.md#who-helps-a-long-poll).
- A wake from outside goes to a worker in turn, without a global queue.
- A sleeper registers, then looks at all queues once more. A wake publishes its work,
  then looks for sleepers, and wakes at most one.
- **These rules are [proved](../crates/ritsu-core-proto/proofs/watch.rs)** for any number of
  workers: somebody has a limit, or is about to get one, while a worker is awake and another
  sleeps by the rules. Verus reads the order of the steps in the production text. What a worker
  does between them is assumed, see the [list](task-core-prototype.md#a-fault-in-the-first-version).
  The same proof covers who waits for events, also for a source that a thread outside
  adds while all workers sleep.

**Help for tasks behind a stuck worker, today.** Corrected on 2026-12-29 after a review. This page had said about 2 ms for any number of workers.

| Case | Longest time until somebody helps | Known from |
| --- | --- | --- |
| A worker sleeps | About 1 ms. It looks at all that are awake and takes any waiting task | Measured with two workers, 1.06 ms at p99 |
| All others are busy, sockets or timers are in use, one is stuck | About 2 ms and one turn | A model |
| The same, k stuck workers in a row | **About 1 ms more for each further one:** 3 ms for two, 5 for four, 8 for seven of 8. The look goes on past a stuck one only after it has seen it twice | A model |
| All others are busy, and there is no socket and no timer | The clock is read every 32 turns. With turns of 100 µs that is 6 ms for one, 16 for four in a row | A model |
| All are stuck | No limit, see [blocked workers](task-core-blocked.md) | A test |
| **The watching worker is stuck in a waker of the program** | **No limit, although others sleep.** It delivers events before it hands the watch on. Older than the review, found on 2026-12-29 | A simulated test |
| Windows | Timed waits end about every 15.6 ms, so none of these times holds there | Measured |

The table describes the present core. The owner revised the target for the next core on 2026-12-31 (see below). Repairing the third and the fourth case belongs to the design of the looks, together with
[rule 3](task-core-balance.md#proposed-design) and the lookout.

### Driver, two candidates

**Result: B.** A is dropped, see the [numbers](task-core-prototype.md#driver-a-is-dropped).

| Candidate | For | Against |
| --- | --- | --- |
| A: one queue per worker. A socket stays where it was registered | 10 to 44% more throughput than the reactor thread. A stuck worker delays only its own sockets | Someone has to serve the queue of a stuck worker |
| B: one queue per runtime. One idle worker waits in it and passes the role on before it runs a task | One registration, no watchdog, no second timer store | Contention. In Tokio, which works like this, a blocked worker delayed the sockets of others by about 48 ms |

Both are prototyped. Ring completions enter through the driver as an eventfd and keep
their own rules for buffers.

### Interface

```rust
ritsu::spawn(future) -> Task<T>             // inherits the current scope
ritsu::spawn_local(future) -> LocalTask<T>  // stays on this worker
let scope = ritsu::scope(limits);
scope.try_spawn(future) -> Result<Task<T>, Rejected<F>>
scope.reserve().await -> Result<Permit, Closed>
```

`spawn` always inherits the scope, so code in a limited scope cannot leave it. If the
scope is full, the future is dropped and the task ends with a `JoinError` that says so.
Use `try_spawn` to keep the future or `reserve` to wait.

Dropping a `Task` or `LocalTask` cancels it. `detach` keeps it running, still inside its
scope. Dropping the result of a spawn without use is a compiler warning. Tokio detaches
on drop instead. See [decision 0047](decisions.md#decisions).

### Limits for the prototype, fixed in advance

| Measurement | Reject if |
| --- | --- |
| Histories, Loom, Miri | Any invariant fails |
| Allocations per spawn and join | More than 1. On Linux, Ritsu needs 3 now and Tokio 1. On macOS, Ritsu needs 5 |
| Memory of a sleeping trivial task | More than 256 bytes. On Linux, Ritsu needs 185 on a worker now and Tokio 128. On macOS, Ritsu needs 344 |
| Even load, against Ritsu now | More than 5% worse |
| All connections on one worker, throughput | Below 90% of Tokio. Ritsu is at about 52% now |
| p99 of other workers' sockets while one is blocked | More than twice the present value |
| Wait of a runnable task that can move, while another worker is idle | More than 2 ms at p99. Added on 2026-12-28 after a review, before the variants were measured |
| Slot for the latest wake against plain FIFO | p99 of background tasks more than twice as high, or less than 10% gain in a server load |
| Driver B against A | Over 10% less throughput or 15% higher p99 |
| Spawn without a limit | Any atomic operation for limits |

The size of the smallest stripped program is recorded, not judged. The owner expects
to reduce it later. Ritsu has 453 KB now, smol 470 KB and Tokio 486 KB.

## Goals for stages 1 and 2

Set by the owner on 2026-12-28 with the approval of stages 1 and 2 of the [report](task-core-report.md#what-adoption-costs).
The default core of `ritsu` does not change in them. **Since 2026-12-29 stage 2 is
[one replacement](task-core-stage2.md)** and not a time with both cores.

- **The aim is to be better than Tokio in CPU, p99 and throughput, in every scenario.** That includes the load that one
  worker could carry, where the CPU is 1.41 of Ritsu and Tokio is at 1.39.
- **Help after quiet within about 10 ms plus the look, and stalls in series within about 1 ms.** The owner revised the target on 2026-12-31 for the [adaptive lookout trial](adaptive-lookout.md). A sampling interval is not a deadline. No CPU gain may come at the expense of ordinary p99.
- **Order:** first how workers sleep, wake each other and look after busy ones. The proof of shutdown waits until that
  design stands. Work that does not depend on it, such as `JoinSet`, goes on beside it.
- **Measurements with eight or more cores come early.**
- A scenario that stays behind Tokio does not stop reversible stage 2 work.
  It does not waive a replacement condition. Report the cause if known, what
  was tried and the remaining distance to both controls.

**The two rows with 8 and 12 workers weigh more than any with two,** because such a core is made for many workers. They came on
2026-12-28 from [a machine with whole cores](multicore.md). A change of the rules for sleeping, waking or looking is final only after a cell with 8
busy workers.

Cells that are behind Tokio at the start, as ratios to the present core. **Rows in requests/s are loads of bursts,** one each millisecond, see the
[correction](task-core-report.md). With single requests the start is not known well enough for a row:

| Cell | New core | Tokio |
| --- | ---: | ---: |
| CPU, 5,000 requests/s | 1.10 | 1.04 |
| CPU, 20,000 requests/s, 64 connections | 1.04 | 0.99 |
| CPU, 20,000 requests/s, all on one worker | 1.41 | 1.39 |
| CPU, 20,000 requests/s, 1,000 connections | 1.04 | 1.04 |
| p99, 1,000 busy connections, 64 bytes, two runs | 1.02 / 1.02 | 0.90 / 1.41 |
| p99, 5,000 busy connections, two runs | 1.03 / 1.08 | 0.95 / 0.98 |
| **p99, 1,000 busy connections, 8 workers** | 3.4 | 1.8 |
| **p99, 1,000 busy connections, 12 workers** | 4.0 | 2.3 |
| p99.9 beside turns of 100 µs, two runs | 2.3 / 1.8 | 1.1 / 0.8 |
| Replies/s, all connections on one worker, two runs | 208,000 / 399,000 | 220,000 / 391,000 |
| System calls for an accepted connection that ends at once | 13.8, then 10.5 | 7.0 |
| System calls for a pause of 2 ms in an idle process | 5.7 | 1.0 |
| The same, with an empty blocking job after it | 11.1 | 7.4 |

The last three rows are counts and not ratios, see [one accepted connection](task-core-prototype.md#one-accepted-connection). The
present core needs 2.2 calls for the pause and 5.6 with the job. Tokio ran without its I/O driver there, so its workers sleep more
cheaply than in a server ([run](https://github.com/mkusaka/ritsu/actions/runs/52288869153)).

### Conditions for replacing the present core

Set by the owner, in this form since 2026-12-29. Reversible preparation can
proceed. On 2026-12-31 the owner authorized replacement without further
approval of the switch itself once all six conditions
and the [blocking replacement checks](task-core-swap-checks.md) pass on the
exact candidate, including approval of any changed public contracts or
defaults. If any condition is missed or inconclusive, report the gap; the
candidate has not qualified.

**The measure in each cell is the better one of the present core and Tokio.** Up to 3% counts as equal. All are measured on the same machine in the same rounds.

| | Condition | Present core | Tokio | Shared prototype baseline |
| --- | --- | ---: | ---: | ---: |
| 1 | p99 with 8 busy workers, 1,000 connections, 64 bytes: at most the better one | **519 µs** | 946 | 1,778 |
| | The same with 12 | **353 µs** | 795 | 1,397 |
| 2 | CPU for each reply under a small load, with bursts and with single requests: at most the better one | 1 | 0.99 to 1.39 | 1.04 to 1.41 |
| 3 | Throughput: at least the better one, with busy connections. 8 and 12 workers | 2.0 and 3.0 million replies/s | Comes with the paid run | Comes with the paid run |
| | The same if all connections start on one worker | 0.23 million | As in the row above | As in the row above |
| 4 | Sockets and timers within 20 ms while all workers are blocked | 10 to 20 ms by design | | [Shared-queue lookout](task-core-blocked.md) passes bounded socket and timer cases for 1, 2 and 8 workers; repeat at replacement |
| 5 | The shutdown is proved, and the long soak has passed | | | No, and not started |
| 6 | Close every [security row](task-core-stage2.md#security-at-rehearsal): repeat both audits, recheck present-core verdicts, pass each runtime test or its named successor, verify default limits and deadlines, pass Miri and settle shutdown and counter findings | | | Open |

**How the better one is chosen,** fixed before any result is seen: for each cell and each value, take the median of the rounds on each host, then the median over the hosts, for the present core and for
Tokio only. The better of these two is the measure for that value in that cell, on all hosts. Our own arms are read after that choice. For condition 2 and the depth calibration the free runners compare our arm with each of the two [on the same host](task-core-swap-checks.md#rule-of-the-free-runners) instead, and both comparisons have to hold, from the second candidate on.

- The numbers for bursts in the second row are ratios to the present core. The [later two-worker comparison](task-core-shards.md#controlled-comparison-with-two-workers) also measures single requests.
- **If all connections start on one worker,** the measure is Tokio. In Tokio and in the new core one task accepts all connections in any case, so the usual cell with busy connections already is that
  load. It is measured and judged once for both.
- p99 with 5,000 busy connections and two workers is reported beside it and not judged.
- **If only the second one is missed,** that is no exception by itself. A report shows the distance to the present core and to Tokio apart, what was tried and what one gets for it, and the owner decides.
- The 2026-12-31 help target distinguishes the first stall after quiet (about
  10 ms plus the confirmation look) from stalls in series (about 1 ms).
  The adaptive screen uses 12 ms first-child p99 and at most twice the
  fast control's series p99. These are sampling and screen targets, not bounds
  under arbitrary scheduling. CPU is not bought with a worse ordinary p99.
- **The shared queue is the only replacement candidate.** Worker-owned
  queues cannot be selected until their help path is repaired; see the
  [layout gate](task-core-swap-checks.md#opt-in-candidate). The help screen is
  not a substitute for checking service of a lone movable task behind a
  blocked turn.
  - **Proved:** the [nap-patrol projection](core-park-proof.md#extracting-the-nap-decision)
    requires a due look after a nap. Two eligible observations by the same
    helper suffice to request a steal of an awake peer at a fixed visible
    turn. The lookout projection proves when to offer, not when another
    worker attempts a steal. The `watched` theorem gives the candidate no
    help guarantee because it runs with `watched=false`.
  - **Searched and sampled:** the [shared two-worker search](core-park-proof.md#one-task-behind-a-blocked-turn)
    checks small states against `2 × (1 ms + c × T + S)`, with a clock read
    each turn when a source or timer is used (`c = 1`) and every 32 turns
    otherwise. `T` and `S` bound a helper turn and nap. The model treats an
    offer as immediate help. [Shuttle schedules](../crates/ritsu-core-proto/tests/lookout_park.rs)
    and native timing samples are separate evidence, not an unbounded
    service proof.
  - **Busy coverage:** once the nearest turning predecessor has `d` stable
    intervening rows, each row can stop that helper's patrol at most once,
    on its first observation of the stable turn. Skipping a sleeper does
    not count as observing it. With visible stable samples, the helper
    reaches and confirms the owner within `d + 2` due looks. This is an
    argument for a fixed interval, not a collective proof: responsibility
    can move back if the nearer helper blocks. The [three-worker regression](../crates/ritsu-core-proto/tests/counters.rs)
    shows why the farther helper owes no bound of its own; it does not
    contradict service by the nearer one.
  - **Parked-path counterexample:** the shared lookout can run a user
    waker from an all-awake sample and still be in that callback when the
    only helper parks. The [test](../crates/ritsu-core-proto/tests/counters.rs)
    queues the child after the helper parks. At 200 ms it is still queued,
    with no steal or new lookout sample even though the callback is
    running. The `T = S = 1 ms`, `c = 32` substitution in the old expression
    gives 68 ms if `S` means resumption delay only. There is no helper turn
    or owed resume during the wait. Releasing the callback lets the lookout
    ring the helper, which steals before the owner returns.
  - **Assumed:** `T` bounds returning helper turns; `S` bounds resumption
    once a thread is runnable. Neither bounds the time a lookout spends
    in a user callback before issuing a ring. A wall-time guarantee for
    parked helpers needs a bound on that work in addition to sample cadence,
    scheduling, mark visibility, wake delivery and lock service. The
    small search uses `S` for the whole modeled nap, not just OS resumption.

What a [model](task-core-queues.md) says about the first one: 483 and 317 µs with the shortest queue, and 483 and 322 for the present core. The 322 is a value of the model that the [later replay](busy-tail.md#source-and-the-old-prediction) could not reproduce. By the model equal is possible, with no room to spare. Handing over only the surplus
gives 538 and 381, which is above the limit. The [paid comparison](task-core-tail.md) found 758 and 553 even with the shortest queue. Neither met the conditions.

## Route to replacement

The per-worker experiment joins an event queue per worker with one adaptive
lookout. Per-worker queues alone remove shared fetch and
redistribution from the ordinary path but leave periodic patrols; that design
missed the light-load CPU target in the [controlled trial](task-core-shards.md).
A slower shared lookout alone saved light-load CPU but missed the
[blocked-worker p99 limit](research-light-load.md#one-lookout-clock-for-sleeping-workers)
and leaves the shared delivery cost behind the [busy-tail hypothesis](busy-tail.md).
The joined trial keeps sockets and timers on their registration queue, keeps
movable tasks stealable and lets one adaptive lookout check awake shards
without holding the park gate through callbacks. It replaces shared role
selection, batch redistribution and peer patrols. This is an opt-in trial,
not the replacement. The shared trial starts with eight quiet fast looks;
its falsification replay sent 444 of 665 stalls recurring every 15 ms to the
slow clock and confirmed none of those 665 before a 4 ms expiry. The joined
trial keeps 100 quiet fast looks: the separate hold replay lowered modeled
9–30 ms series p99 from about 11 to 2 ms, but still gave about 10 ms across
9–100 ms gaps. Longer holds add timer activity after rare finds, not a known
CPU cost. Neither a short series nor two virtual observations promises
elapsed-time service under throttling or a blocking callback.

A later adaptive trial (`bf5f161b`) proves an upper bound on looks in virtual
time as a function of confirmed finds, plus progress under an advancing
clock, a scheduled lookout, visible stable work and returning callbacks.
Retries cannot renew the hold. Its changed demotion boundary can delay a
stall first seen on the last fast look, so earlier latency results do not
carry over. This is not a bound on CPU, native delivery or time to poll.
The [preliminary ARM64 screen](research-light-load.md#preliminary-arm64-adaptive-screen)
saved light-load CPU before the repair but missed the recurring-help limit
on both hosts. It is not a verdict on the repaired cadence.

1. **Replay and challenge the model.** The joined ARM64 projection was
   547/368 µs at 8/12 workers against limits of about 530/357 µs. This is a
   model, not a measured miss; the fit relies on one qualified two-worker
   high-connection host. Do not close the design on a roughly 3% miss with
   that calibration. Refit using free two-worker cells at 166 and 250
   connections (roughly matching connections per worker) and check both
   Linux architectures. No qualified recalibrated projection is available
   yet. Require both first-stall and recurring-stall checks, active gaps and
   rest, and light-load CPU, not only a busy average. The joined lane records
   the experiment at `70b06424`.
2. **Close correctness gaps and run free screens first.** Settle sleep, wake
   and lookout rules before the final shutdown proof. Check registration and
   single delivery, timers, callback boundaries, blocked-worker help and
   shutdown. Rehearse the public switch on native platforms, run both audits,
   and use present Ritsu and Tokio as paired controls. A prototype result or
   a rehearsal is not evidence on the public replacement.
3. **Use paid whole-core runs only after replay and free screens show a
   credible path.** Measure 8/12-worker busy p99 and throughput and small-load
   CPU (bursts and singles); finish the long soak on the exact final candidate.
   If the evidence does not pass, report what failed, the distance to each
   control and what was tried. Otherwise replace the core in one revertible
   range, with no dual backend in the public runtime.

The [twelve replacement checks](task-core-swap-checks.md) cover full-stack
protocols, deeper tails and first bursts, CPU shortage, contended primitives,
memory, idle activity, overload recovery, repeated start and shutdown, native
platforms, carried-over evidence, public contracts and rollback. They do not
change the six conditions or turn report-only measurements into gates.

### Checked beside the conditions

See the [replacement check table](task-core-swap-checks.md) for the workloads,
limits, required evidence and commands.

### Two principles

From the owner, on 2026-12-29:

- **What exists is no reason for a design.** Things may be built again any number of times. That a proof, a measurement or a place of a file would be lost does not count.
- **A new rule for the scheduler should take another one away.** Once the lookout has its form, each rule for sleeping and for spreading tasks is taken out once, to see which promise or which
  number breaks without it. A rule that nothing needs goes.

### Left for stage 2

| Work | Why not earlier |
| --- | --- |
| The protocol crates charge their bytes to the scope of the client, with `Scope::charge` | They run on the present core until then |
| Each connection of a server gets a scope with limits for tasks, bytes, jobs and time by default, as the [security policy](plan.md#security-policy) asks | The same |

## Tests that exist before the first benchmark

Generated histories of wake, poll, move, cancel, join, panic and drop, compared with
a simple model for invariants 1 to 5. The same histories run under Miri. Loom covers
the short races. Benchmarks count only for a version that passes these.

### Acceptance tests from the present runtime

These use only public behavior that the new core has to keep. They pass today.

| Test | Shows |
| --- | --- |
| `shutdown_matches_queued_bodies_to_their_cleanup_receipts` in tests/task_properties.rs | Shutdown with a blocked worker and a full queue drops each body once, also if a destructor panics, and reports each panic to its own handle |
| `sparse_terminal_members_keep_their_payloads_across_bulk_abort` in tests/join_set.rs | Results that were ready before `abort_all` arrive once, under their key |
| `finish_during_a_budget_split_scan_keeps_the_exact_generation` in tests/join_set.rs | A key never names a later task, and the other members keep their wakes |

Proofs of the same time stayed behind, because they verify text of the present runtime.
They are about the storage of `JoinSet` (expired keys, draining in order) and about replies
during the shutdown of a worker, with their visibility under weak memory. The new core
needs proofs of its own for these two subjects.
