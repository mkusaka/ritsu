# Should started tasks move between workers?

Report for the decision of the owner, 2026-12-28. Today a started task stays on the worker that it was given to. The
[prototype](task-core-prototype.md) is a new core in which an idle worker takes over what waits behind a busy one,
as in Go. It is a crate of its own, and nothing in `ritsu` uses it.

**Recommendation: adopt it, in steps that can be undone, behind a switch.** Two things have to come first: the
[missing features](#what-adoption-costs) and a proof for shutdown.

**The strongest argument against it:** the present core is proved in more places, and it uses less CPU at a low, even
load. Whoever has short tasks and no blocking calls gains little and pays 7 to 16% more CPU there, depending on the run. And with 8 and 12 busy workers its p99 is
1.7 to 1.9 times that of Tokio and 3.4 to 4 times that of the present core.

| What it does better | Ritsu now | New core | Tokio |
| --- | ---: | ---: | ---: |
| p99 of requests while another task blocks a worker for 50 ms | 48 ms | **0.06 to 0.08 ms** | 49 ms |
| Replies/s if all connections started on one worker | 110,000 / 206,000 | **208,000 / 399,000** | 220,000 / 391,000 |
| Start a task on a worker and wait for it | 8.4 / 8.0 µs | **0.20 / 0.25 µs** | 0.60 / 0.47 µs |
| Allocations for that | 3 | **1** | 1 |
| Resident memory of a sleeping task | 231 bytes | **128 bytes** | 256 bytes |
| Replies/s, 1,000 busy connections, 64 bytes | 200,000 / 234,000 | **230,000 / 252,000** | 224,000 / 248,000 |

| Limits that are still missed: at most 1.05 of Ritsu | New core | Tokio | Why |
| --- | ---: | ---: | --- |
| CPU for each reply at 5,000 requests/s, in bursts | 1.10, earlier 1.07 and 1.16 | 1.04 | **Structural.** One worker looks after the others each millisecond, so that a waiting task gets help. Without that it is 1.04 |
| CPU at 20,000 requests/s that one worker could carry, in bursts | 1.41 | 1.39 | Mostly unknown. Two workers share the load and sleep three times as often. The look explains 0.06 |
| p99, 64 busy connections, 64 bytes / 16 KiB | 1.10 / 1.06 | 1.22 / 1.24 | Unknown. Missed on Intel hosts, met on the AMD hosts of that run |
| p99, 1,000 busy connections, 64 bytes | 1.02 / 1.02, once 1.07 | 0.90 / 1.41 | Nearly removed, and lowered by 4% since. With 16 KiB it is removed |
| p99, 5,000 busy connections, 64 bytes | 1.03 / 1.08 | 0.95 / 0.98 | Unknown. Not measured again |
| p99 at 5,000 requests/s, in bursts | 1.10, earlier 0.95 and 0.35 | 1.19 | Unknown. It differs between the runs |
| Start and join a local task, one at a time | 1.58 / 1.30 | 3.8 / 2.6 | Known: a turn of a task costs more instructions. With 1,000 at a time it is 1.19 / 0.90 |

**The largest gap comes with more workers.** 1,000 busy connections, 64 bytes, whole cores of one type of processor, three jobs that agree:

| Workers | | Ritsu now | New core | Tokio |
| ---: | --- | ---: | ---: | ---: |
| 8 | p99 | 519 µs | **1,778 µs** | 946 µs |
| 12 | p99 | 353 µs | **1,397 µs** | 795 µs |
| 8 | p50 | 490 to 497 µs | 385 to 398 µs | 437 to 441 µs |
| 8 | Speed against one worker | 8.2 to 8.7 | 7.3 to 7.7 | 7.5 |
| 12 | Speed against one worker | 12.3 to 13.1 | 10.8 to 11.4 | 9.4 to 9.6 |

It scales, and most requests are faster than with Tokio. But some take four to six times as long as the median. Over two seconds all
connections get the same, so it is not a few that are slow for long. Queues that differ in length for a short time would explain it. That
is a reading so far, their length was not measured. See [the run](multicore.md). A [later comparison](task-core-tail.md) measured the queues and found that equal lengths alone did not close the gap.

**Not known:** see the [list](#what-is-not-verified).

**A correction of 2026-12-28: every load with a fixed rate here is one of bursts.** The client slept with a timer that has steps of 1 ms. So
at 20,000 requests/s about 20 arrive at once and at 5,000/s about 5, and then nothing until the next millisecond. This was noticed only
later, when a [client with exact times](multicore.md) gave other results. Rows with a fixed rate say nothing about requests that
arrive one by one. Closed loads are not concerned.

With single requests and two workers on whole cores, the CPU of the new core for each reply was 1.09 to 1.30 of that with one worker at
5,000 requests/s, on three types of processor. Tokio had 0.99 to 1.04. The likely reason is the look each millisecond, and that is not
tested yet. See [keeping a small load together](task-core-balance.md).

## Which numbers are these

Pairs are two complete runs, [52157004712](https://github.com/mkusaka/ritsu/actions/runs/52157004712) and
[52157018132](https://github.com/mkusaka/ritsu/actions/runs/52157018132), three hosts for each group. Single ratios are from
[52180863417](https://github.com/mkusaka/ritsu/actions/runs/52180863417), six hosts. All have two workers on shared virtual
machines of GitHub, with the client on the same machine. Rules and rounds were fixed before each run, see
[every result](task-core-prototype.md#results-of-the-third-round).

**They are not of the exact code on main.** The runs used `a1b4fe43` and `87bdc45b`. Since then each worker has its own
timers, the steps of a sleep moved to another file, and a thief takes at most 32 tasks, a variant that was measured as well.

Counts compare `87bdc45b`, with that limit, and main, on four hosts each
([before](https://github.com/mkusaka/ritsu/actions/runs/52198565076), [main](https://github.com/mkusaka/ritsu/actions/runs/52198979220)).
The rule was fixed before: a count agrees if the ranges overlap. That finds large changes only.

| Cell | Counts: replies, calls, moves, sleeps, looks, locks | The times of the measured version |
| --- | --- | --- |
| 64 and 1,000 busy connections, 20,000 requests/s | All agree | No sign of a change |
| 5,000 requests/s | **Locks do not agree:** 6.2 to 6.6 for each reply, before 5.5 to 6.1. The rest agrees | Not carried over to main, although half a lock is little beside 15 µs |
| Timers | A sleep of 1 ms takes 4.6 system calls, before 4.0. A task that waits for a timer takes 247 bytes of heap, before 238 | Not carried over |
| Start and join a task, sleeping task | The same allocations and bytes | No sign of a change |

`a1b4fe43`, the version of the pairs, is older and was not compared like this. Its server cells were measured again at
`87bdc45b`, except for 5,000 connections. Its times for tasks and messages were not.

## More to know about the behavior

| Subject | State |
| --- | --- |
| A task that waits behind a long turn | Taken by an idle worker within 1.05 ms at p99. This is measured, not proved |
| Beside a task that computes in turns of 100 µs | p99 is 0.68 / 0.52 of Ritsu. **p99.9 is 2.3 / 1.8 times as high,** 1.0 and 0.3 ms. Tokio has 1.1 / 0.8 |
| Rare single requests | 8.0 system calls against 6.2, and 4.2 against 2.1 for a wake from outside. The helper has to be told that work began |
| An idle process | No timed wakes, no system calls |
| Shutdown | With a limit of time, as now. It names the workers that are stuck. Tasks that waited behind such a worker end on another one. No form yet that lets running tasks finish first |

## More than two workers

Speed was measured in one closed load and a few small tests with 8 to 16 workers on one type of processor, see [above](#should-started-tasks-move-between-workers)
and [the page about it](multicore.md). The counts below are older and allow no claim about speed.

Counts for each operation, one Linux host with **two processors** for all workers,
[run](https://github.com/mkusaka/ritsu/actions/runs/52197542035):

| Workers | 4 | 8 | 16 | 64 | Grows with the workers |
| --- | ---: | ---: | ---: | ---: | --- |
| Locks: start and join a task, or send a message there and back | 4.0 | 4.0 | 4.0 | 4.0 | No |
| Locks for each reply, 1,000 busy connections | 2.0 | 2.0 | 2.2 | 2.1 | No |
| Locks for each reply, 20,000 requests/s | 4.9 | 7.3 | 9.3 | 29 | **Yes** |
| Locks for each reply, 5,000 requests/s | 8.8 | 12 | 18 | 57 | **Yes** |
| Locks for a wake from outside | 14 | 20 | 27 | 73 | **Yes** |
| Sleeps for each reply, 5,000 requests/s | 1.23 | 1.25 | 1.24 | 1.25 | No |
| Calls of a sleeper for each reply, 5,000 requests/s | 0.40 | 0.39 | 0.38 | 0.38 | No |
| Reads of another worker's state for each reply, 5,000 requests/s | 0.23 | 0.25 | 0.21 | 0.18 | No |
| System calls for a wake from outside | 6.6 | 6.2 | 6.4 | 6.2 | No |
| Handovers of the event queue | 0 | 0 | 0 | 0 | No |

- **The three rows with Yes are out of date.** A worker that falls asleep now reads one word in place of taking every
  lock. See the [new counts](task-core-prototype.md#the-look-before-a-sleep).
- **What would limit first, by the counts above: a worker that falls asleep takes the lock of every other queue.** So the
  locks grow with sleeps times workers. It costs most at a low load, and nothing while all are busy.
- **What these counts cannot show:** waiting for locks. Another worker had the lock in at most 0.5% of
  the cases, but only two workers can run at once here. The event queue and the table of sources are shared by all
  workers, and could limit a busy server with many processors first.

## Proof, tests and unsafe code

| | Present core | New core |
| --- | --- | --- |
| One owner of each task | Proved | Proved for any number of threads, on the text that is compiled |
| No lost wake, somebody helps, events are noticed | Proved for pinned tasks, with a watchdog | Proved for any number of workers, on the text that is compiled, with [assumptions](task-core-idle.md#assumed) about queues, kernel and clock. "Somebody helps" is proved for the worker watcher only, not for [the lookout of the replacement candidate](core-park-proof.md#who-helps-a-task-behind-a-blocked-turn) |
| Shutdown | Proved | **Only tests:** Loom, simulation, real threads |
| Readiness of sockets | Proved | Proved for the [rules of a source](task-core-prototype.md#several-operations-on-one-source), on the text that is compiled. Only tests for the loop of an operation and the table of sources, which is simpler and in which nothing moves |
| Weak memory | Proved for several types | The new operations are all sequentially consistent, checked by Loom |
| Unsafe places for tasks | 9 in the storage crate that it uses | 3, with [what each relies on](task-core-prototype.md#unsafe-code-and-its-alternatives) |
| Lines for tasks and scheduler | 2,264 | 2,498, with fewer features |
| Lines for the driver on Linux | 1,393 | 822 |

- **The rules for sleeping were wrong four times on the way.** CI, the writing of the rules, the simulation and the proof
  found one fault each. Since the last one, 907,000 simulated orders with threads that are held up found nothing.
- It is not less code. The gain is one mechanism where there are several now: no reactor thread, watchdog, return of tasks
  to their worker, or limit for each worker.

## What is not verified

| Subject | What is there instead |
| --- | --- |
| Speed with more than two workers, beside one closed load and a few small tests on one type of processor | Counts on two processors. There is no verdict for 16 workers with sockets, because the client was the limit |
| Waiting for locks, the event queue and the table of sources with many processors | Nothing |
| Requests with a fixed rate that arrive one by one or at random | One run on whole cores with an earlier version. All other rows have bursts |
| Times of the code on main | Times of two earlier versions and the comparison above. At 5,000 requests/s and for timers it does not hold |
| p99 on the AMD EPYC 7763 | One host in the complete runs, where it was worse, and no answer in the last round |
| Why p99 with 64 connections depends on the host | Nothing |
| Why two workers cost more than one at 20,000 requests/s, beyond the look | A count of sleeps that fits |
| That a waiting task gets help within a millisecond | Measured with two workers. The proof has no bound in time |
| Shutdown, and the way of an event from the kernel to its source | Tests, no proof |
| Speed over hours and a network other than loopback | The [long soak](core-soak.md#runs) checked resident memory for 2½ hours per spread with HTTP and WebSocket over TLS on loopback, before the scheduler changes of 29 December |

## What adoption costs

| Missing | Needed for |
| --- | --- |
| Two operations of the same kind on one source, such as several receivers of one UDP socket | UDP servers |
| Halves of a stream, and the traits for buffered reads | HTTP, WebSocket, TLS |
| JoinSet, groups, supervisor, abort handles, shield | Most programs |
| A spawn that waits for room, and limits for bytes and blocking jobs in a scope | Servers for untrusted clients |
| Graceful and background shutdown | Services |
| io_uring, child processes, signals, the blocking pool | Their modules are separate, but need a driver to report to |
| Diagnostics, task names, test clock, Windows | Tools and tests |

| Public behavior that changes | |
| --- | --- |
| A task can continue on another thread after each `await` | Its future was already `Send`. Libraries that keep a value of the thread across an `await` break, and need `spawn_local` |
| `spawn` cannot fail any more | No capacity for each worker, so no returned future. Limits belong to a scope. All callers in our crates change |
| `spawn_on`, `spawn_preferred`, `work_stealing`, `IoDriver` | They lose their meaning and go |
| **If all workers are blocked, timers and sockets wait** | This is worse than now. The present core has a thread beside the workers that serves both after 10 to 20 ms. With a single worker, a turn that waits for a timer of its own runtime never ends. Shown by a test for one worker and a timer, expected for more workers and for sockets. Open, a [design](task-core-blocked.md) waits for a decision |
| A blocked worker no longer stops others | Programs that relied on one task after another on one worker lose that order |

| Step | Can be undone by |
| --- | --- |
| 1. Fill the gaps in the separate crate. Run the [acceptance tests](task-core.md#acceptance-tests-from-the-present-runtime) of the present core against it | Deleting nothing. `ritsu` has not changed |
| 2. Offer it as a second backend behind a feature of `ritsu`. Run all tests and the soak test with both | Switching the feature off |
| 3. Move the demo and our HTTP, WebSocket and TLS crates to the new `spawn` | A revert. The new `spawn` can also be offered on the old core |
| 4. Make it the default for one release, with the old core still there | One line |
| 5. Delete the old core with its proofs | Only by restoring it from the history. **This is the step without a way back** |

## Decisions for you

| Question | My suggestion |
| --- | --- |
| Adopt this core? | Yes, steps 1 and 2. Decide about step 4 after both backends have run side by side |
| Accept 10% more CPU at a low load for help within a millisecond? | Yes. Looking each 2 ms saves half a microsecond for each reply and breaks the limit of 2 ms for a waiting task |
| Accept the other missed limits? | Yes. Tokio is no better in most of them. The exception is the CPU at a low load, which is the row above |
| What would change my mind? | If p99 with 8 and more workers cannot be brought below Tokio's without losing throughput, or a fifth fault in the rules for sleeping |
