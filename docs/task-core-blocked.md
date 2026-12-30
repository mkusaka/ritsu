# When all workers are blocked

The [new task core](task-core.md) now has the small lookout in the shared-queue prototype. The larger replacement and spare workers below are separate proposals. Numbers are measured only where that is said.

## The case

A task calls something that waits without `.await`: a lock of the standard library, a file, a channel, a foreign `block_on`. Its worker stands still
until that ends.

| Blocked | Shared queue before the lookout | Present core |
| --- | --- | --- |
| Some of the workers | The others take over, tasks and sockets. Within about 1 ms if one of them sleeps. If all others are busy it [takes longer](task-core.md) | Tasks next to the blocked one wait. Its sockets and timers are served after 10 to 20 ms |
| **All** of them | **Nothing happens until one returns.** If it waits for a timer of its own runtime, it never does | Sockets and timers after 10 to 20 ms. Tasks wait |

So there are two questions, and they can be answered one after the other:

1. Who serves sockets and timers then? The rehearsal exposed both waits; the [regressions](../crates/ritsu-core-proto/tests/lookout.rs) failed for both with 1, 2 and 8 workers.
2. Who runs tasks then? Neither core has an answer.

## What others do

| | Go 1.24 | Tokio 1.55 |
| --- | --- | --- |
| Who notices | A thread of its own, `sysmon`. It sleeps 20 µs, and after 50 quiet rounds up to 10 ms. It rests while the whole process is idle | Nobody. The program says so with `block_in_place` |
| Sockets | `sysmon` asks for events if nobody has for 10 ms | Wait for a worker |
| Tasks | A thread in a system call loses its place to another thread, at the earliest after 20 µs | The place moves to another thread before the closure runs |
| Blocked or computing | Known, because each system call is marked. A lock of Go parks only the goroutine. A long computation is interrupted after 10 ms | Not looked at |
| Limit | 10,000 threads, then the program ends | 512 threads for blocking work. If none is free, the place waits in their queue |

Sources: `sysmon`, `retake`, `handoffp` in [proc.go](https://github.com/golang/go/blob/go1.24.0/src/runtime/proc.go), and `block_in_place` in Tokio's
`runtime/scheduler/multi_thread/worker.rs`.

Ritsu cannot copy Go, because it does not see the calls of a task. It only sees that a turn does not end.

## Part 1: a lookout for sockets and timers

One thread beside the workers, as the watchdog of the present core.

- **It looks every 10 ms.** If every worker is awake and none has begun a new turn since the look before, it takes the events and the due timers once and delivers them.
- **It rests without a limit** once all workers have slept for a whole look. The first worker that wakes up after that wakes it.
- The tasks that it wakes go into the queues. Whoever returns first runs them. A blocked turn that waits for a timer or a socket itself is freed.

| Question | Answer |
| --- | --- |
| Why not a worker? | All of them are stuck. The watcher of today is one of them |
| Cost when idle | None. One wake when a pause of more than 10 ms ends |
| Cost under load | 100 looks a second. A sleep that ends by its limit costs [5.6 to 6.5 µs](task-core-balance.md#proposed-design), so about 0.06% of one processor. An estimate |
| Cost with one request every 20 ms | One more thread is woken for each. This is the worst case and has to be measured |
| Threads | One more for each runtime |
| Proof | [Production gate steps](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue): when all workers are awake, the lookout cannot rest indefinitely without a wake obligation. The worker watcher is unchanged |
| A waker that blocks | A waker is code of the program. If it blocks, it blocks the lookout, and then nobody is left again. In a worker that costs one worker. This gap stays, as in the present core. Wakers of the same look that were not called yet wait for one that blocks, as today. Tasks that were woken before it do not |
| Shutdown | It ends after the last worker, or when the limit of the shutdown is over |

### Shared queue implementation

The builder starts `<prefix>-lookout` last, before publishing the runtime:
thread creation can still fail the build. No thread is added to the private
executor. The runtime holds one join handle, a mutex protecting one count
and three flags and a condition variable. The thread has the standard
thread stack, two `u32` samples per worker (8–512 bytes of payload) and,
only on the first rescue, one worker scratch buffer (default 128 kernel
events, growing event and waker vectors). No task or connection field.

One gate spans the decision to rest through condition-variable registration.
The first departing worker signals under it; no other worker sees rest
cleared before the request. The lookout takes a baseline one worker tick
(1 ms) after startup or rearming, then looks every 10 ms. Sampling immediately
on startup missed the first turns and four of six bounded checks: two full
waits left no scheduling margin. Relative waits subtract elapsed time with
saturation; no unchecked deadline addition. A long callback can cost a
sample. A sample with zero sleepers and no changed turn authorizes a single
nonblocking fetch. This cannot exclude progress **after** a read.

Collection finishes under the gate; it excludes entry into worker sleep
and final driver close, not another nonblocking look. Detached wakers run
outside it. Each wake schedules directly as an outside caller, not in a
private worker batch. The last worker stops the lookout before driver
retirement. Shutdown at its limit also stops it, without waiting for a
stalled callback. It then closes the driver: a worker that is left can wait
for a timer or a socket inside of its poll. The timer goes on in the queue
of the process, and the socket reports the end of the runtime. A task
dropping its runtime leaves final stop to the last worker. No callbacks are
preempted and no thread replaces a blocked lookout. This is not a guarantee
about when a queued task runs.

### Small-form screen (2026-12-30, before measurement)

Compare `proto` to `proto+9c157bf9` on stable 1.101.0, two workers, same build
options, seven alternating rounds on each of three hosts per architecture
(x64 and ARM). Use the prototype echo and skew groups, including serial,
paced, busy and blocked-worker loads. Report the median paired ratio per
host, then the median of hosts separately for each architecture. Reject if
CPU/reply or p99 exceeds 1.03, or busy throughput falls below 0.98, in any
cell. Missing replies, rate misses, failed checks or a duplicate control
that differs by over 3% make that comparison inconclusive, not a pass.
Report p99.9 without gating. Expect no added ready-turn locks, atomic RMWs
or syscalls; count separately from the cost of ending an idle interval.

Require zero periodic wakes per settled idle second and both foreign waits
served within 20 ms with 1, 2 and 8 workers all blocked. Run the rescue
checks without CPU burners. These are service checks, not a real-time OS
guarantee. On macOS 900 rescues of a 2 ms timer took 15 ms in the median and at most 17.4 ms, so the
margin is about 3 ms. The tests give each case five attempts at 20 ms, and no attempt may lose the wake. Reject lost wakes, delivery despite observed progress, or waiting
past shutdown's limit for a blocked callback. The larger trial below has
additional requirements that do not apply to this form.

**Result: passed on the repeat.** The first screen
([x64](https://github.com/mkusaka/ritsu/actions/runs/52692076234),
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52692080375), `ea7f391b`, six rounds instead of
seven) kept CPU/reply within 1.03 in every cell. It broke two limits on x64: replies/s 0.976 at 5,000
busy connections with 64 bytes, and p99 1.034 at 5,000 with 16 KiB and with one busy worker. ARM p99
went to 1.069 at 64 paced connections, 1.052 with even pacing, where the duplicate also left 3%.
On top of the smaller sockets (`2aba2b1a`, eight rounds, four hosts,
[x64](https://github.com/mkusaka/ritsu/actions/runs/52697460665),
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52697464974)) all repeated x64 cells passed. On ARM
p99 was 1.079 with even pacing (hosts 0.905 to 1.194) and 1.065 with a blocked worker (duplicate 1.038).
A wrong filter left out the 5,000 connections. Measured
[again](https://github.com/mkusaka/ritsu/actions/runs/52702993808) on x64 with eleven rounds on four hosts, replies/s were
1.000 of the base with both sizes and p99 1.002 and 0.989, so the first excess did not repeat. On
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52702998205) replies/s were 1.018 and 1.000, p99 0.974 and 0.995, and even pacing went back to 0.985.

### Counts, not timings

One stable debug `counters` run of the same harness with the production
files from `ce4c8278` and then with the lookout. `cargo +stable test
--locked -p ritsu-core-proto --features counters --test counters --
--test-threads=1 --nocapture`. The socket case echoes 1,000 one-byte
loopback requests serially after idle, with two workers. The ready case
self-wakes on one worker, without sockets. Counts vary with scheduling.

| Counter | Before | Small lookout |
| --- | ---: | ---: |
| Worker looks / settled idle second | 0 | 0 |
| Lookout wakes / settled idle second | 0 | 0 |
| Task queue locks / ready poll | 1.000 | 1.001 |
| Lookout locks, signals and queue fetches / ready poll | 0 | 0 |
| Task queue locks / socket reply | 11.188 | 10.081 |
| Sleeps / socket reply | 3.571 | 3.095 |
| Fetches / socket reply | 1.950 | 1.771 |
| Extra worker gate locks / socket reply | 0 | 6.150 |
| Lookout wakes / socket reply | 0 | 0.006 |
| Requests to end rest / socket reply | 0 | 0.001 |

The extra queue lock in 1,000 ready polls coincided with a worker patrol.
There is no new operation in the ready loop: the lookout reads the existing
turn word. Zero added ready-turn RMWs and syscalls follow from the absence
of gate entries and signals there, **not** an instruction or syscall trace.
The two mutex acquisitions per sleep attempt (not per kernel wait) are a
real cost. No CPU or tail-latency conclusion follows from these counts.

### The larger form: the lookout replaces the watcher

By the author of the proof. **Nothing of it is built, modeled or measured.** The lookout is the only thread that sleeps with a limit, and workers sleep without one.

- The first worker that wakes up while all slept sets a one-shot timer of 1 ms. One exchange on a shared word decides who sets it, and nobody ever stops it.
- When it goes off, the lookout reads the turn number of every worker. If all sleep, it goes on sleeping without a timer. Otherwise it helps where needed and sets the timer again.
- **If a worker sleeps,** the lookout wakes it for the tasks behind a stuck one, or for the place in the event queue.
- **If all others are busy,** it writes a word with one bit for each stuck worker, new in each look. A worker between two turns takes one bit and then the tasks of that one. This is only a hint:
  a wrong one costs one look at a queue, and a lost one is written again. It costs each turn one read of a word that hardly ever changes.
- **If all are stuck,** it serves sockets and timers itself.

**A waker that blocks must not end this.** Today the watcher is a role, and another worker takes it over. One fixed thread would be lost for good. So:

- **The lookout calls wakers only if all workers are stuck.** It sets a mark, looks once more whether they still are, and only then calls the first one.
- **Whoever comes back and finds the mark takes over at once** and starts a new lookout. A worker looks at the mark after it has set its bit for sleeping, so one of the two sees the other. This is the one
  new claim for the proof: while the lookout is in a waker, no worker sleeps that has not seen the mark.
- **One exchange decides who goes on.** The word holds the number of the lookout and the mark. The new one raises the number, the old one takes only its own mark away. If that fails, it ends.
- **The rest of the batch lies in a shared place** under a lock, and the lookout takes one waker at a time out of it. The kernel does not report those events again, so they must not be in the hand
  of a thread that may block. The new lookout goes on there. The same holds for timers that were due.
- **It can hold the place in the event queue** as one more besides the workers, but only if all are stuck, and it gives the place back before the first waker.
- **Shutdown:** a lookout that is in a waker is not waited for beyond the limit of the shutdown.

| Repairs | How |
| --- | --- |
| No help while all are blocked | It is not a worker, so it is never stuck behind a task |
| No help while the watching worker is stuck in a waker, although others sleep | No worker has the watch any more, and the lookout calls wakers only if all are stuck |
| Help that comes [later with each further stuck worker](task-core.md), 8 ms for seven of 8 | It reads all numbers in each look and has not to confirm one before the next |
| Help that waits for 32 turns of a worker without sockets | Its look does not depend on turns |
| Timers of workers on Windows, which any limit makes late | Workers have none any more. The help itself comes only about every 15.6 ms there, as today |

| Saves | |
| --- | --- |
| Rules | The watcher, the count of limits, the rest and the relief: 5 of 35 functions in duty.rs, 15 of 65 in marks.rs, about 120 lines and their part of the proof. The rule for a blocked lookout takes some of that back |
| Wakes with single requests | The relief of a sleeper, counted at 0.10 to 0.14 for each reply |
| Rule 3, the alarm | It would be the same thing |

| Costs | |
| --- | --- |
| Under full load | A look each 1 ms, where no worker sleeps with a limit today: about 0.6% of one processor, an estimate. Every 10 ms would cost a tenth, but then help takes up to 20 ms |
| One request in an idle process | One system call for the timer, and one wake of the lookout for nothing |
| Work | The rules for sleeping are written and proved again. How much that is, is a guess |

**Whether it saves CPU is open.** Rule 1 looked cheaper on paper too, and [saved nothing](task-core-balance.md#run-2-the-result).

## Part 2: spare workers for tasks

The lookout is the one that can notice. If all workers are stuck, and a task or an event waits, it starts one more worker.

- **A spare is an ordinary worker** with a number of its own. Nothing has to be moved out of the blocked thread. The spare steals, as an idle worker does today.
- **One at a time.** If all are stuck again 10 ms later, the next one starts, up to the limit.
- **It leaves** after its turn as soon as enough of the others make progress. Its thread is kept for 10 s for the next time.

| Question | Answer |
| --- | --- |
| Automatic or explicit? | Automatic. An explicit call helps only where the author knew that the code blocks, and `spawn_blocking` serves that already. It would save the first 10 to 20 ms, and can be added later |
| Is it blocked or does it compute? | It cannot tell without unsafe code on macOS. On Linux `/proc/self/task` tells it. **It need not know:** if all workers compute for more than 10 ms while tasks wait, one more thread shares the processors. The work takes as long, the waiting tasks get their share, and the computing ones become slower by that |
| How many? | At most as many as there are workers, and 64 together, because the rules keep one bit for each. Configurable, 0 switches it off |
| At the limit | As today: tasks wait, and the lookout still serves sockets and timers |
| A hostile client | Whoever can make a handler block could already stop all workers. With spares it takes twice as many requests, and costs at most that many threads. It is no protection |
| A deadlock of the program | Tasks that wait in a blocking way for tasks that have not run yet get free as long as spares are left. With more of them it stays a deadlock |
| Tasks that may not move (`spawn_local`) | Wait for their worker, as today. One that is started on a spare keeps that spare alive |
| Cost while nothing is blocked | None beyond part 1. Loops over the workers have to pass over the numbers that are not in use |
| Proof | Their number can be fixed from the start: a spare that does not run is a worker that sleeps, and only the lookout may wake it. Its thread starts when it is needed. New are that kind of sleep, and that a spare with tasks of its own does not leave. This follows from reading the rules and is not proved |

## Original recommendation for the separate trial

**The larger form of the lookout, if it passes a trial before anything is proved.** It answers five gaps at once that would otherwise need several designs. If it fails the trial, the small lookout of
part 1 is built, because the new core needs an answer for blocked workers before it can be the default.

| Step | What happens | Goes on if |
| --- | --- | --- |
| **1. Trial** | The larger form as a variant, without a proof | See the limits below |
| **2. Rules and proof** | The model of the rules, then the production text, with the wrong rules that have to be refused | The proof holds, also for a lookout that is blocked |
| **3. Spare workers** | [Part 2](#part-2-spare-workers-for-tasks), about 300 lines, a guess | The owner wants them |

**Limits for the trial,** fixed on 2026-12-29 before it is built. Against the present version without rule 1, in the same runs, with two workers:

| Question | Limit |
| --- | --- |
| All workers blocked, with 1, 2 and 8 of them | Sockets and timers served within 20 ms. Both tests that fail today pass |
| 1, 2, 4 and 7 of 8 workers stuck in a row, all others busy | A waiting task gets help within 2 ms at p99, whatever their number |
| The same without a socket or timer, with turns of 100 µs | The same |
| Windows, a sleep of 5 and 20 ms in a task | Median delay at most 1 ms above that of `watch(None)`, which was 4.4 and 2.0 ms |
| **A waker of the program blocks the lookout** | Another thread looks again within 20 ms, and one stuck worker still gets help. When the old one returns there is one lookout again |
| The worker that took the events is stuck in a waker, another one in a turn, a third one sleeps | Help within 2 ms for the task behind the second |
| A waker blocks in the middle of a batch | The tasks behind it in the same batch, and timers due in the same look, are served within 20 ms |
| CPU, p50 and p99 with bursts and with single requests, all cells with a fixed rate | At most 1.03 |
| Busy cells and the skewed load | CPU and p99 at most 1.03, replies/s at least 0.98 |
| System calls for a pause of 2 ms and for one request every 20 ms | **At most those of today,** counted before and after. The goal for the pause is 2 for sleeping and waking |

- p99.9 is reported and decides only where two equal arms agree within 3%.
- **A gap that stays open is a failure.** So is a broken limit for CPU or p99. If nothing is broken but no load saves CPU, the owner decides whether the repaired gaps are worth the work.
- Two workers cannot show the cost of a thread that wakes each 1 ms beside 8 busy ones. That cell comes with the paid run.
- The runs for the [queues](task-core-queues.md) go first.

**How step 3 would be judged:** with all workers blocked for 50 ms, p99 of other requests is at most 25 ms. With all workers computing, throughput stays within 1.03. Nothing else changes by
more than 3%.

**The trial needs no decision of the owner,** because it changes nothing for good. To decide after it:

1. Is the lookout built for good, with its proof?
2. Are spare workers wanted at all, and should they be on by default?
