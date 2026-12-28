# When all workers are blocked

A design for the [new task core](task-core.md), for the owner to decide. **Nothing here is built.** Numbers are measured only where that is said.

## The case

A task calls something that waits without `.await`: a lock of the standard library, a file, a channel, a foreign `block_on`. Its worker stands still
until that ends.

| Blocked | New core today | Present core |
| --- | --- | --- |
| Some of the workers | The others take over, tasks and sockets. Within about 1 ms if one of them sleeps. If all others are busy it [takes longer](task-core.md) | Tasks next to the blocked one wait. Its sockets and timers are served after 10 to 20 ms |
| **All** of them | **Nothing happens until one returns.** If it waits for a timer of its own runtime, it never does | Sockets and timers after 10 to 20 ms. Tasks wait |

So there are two questions, and they can be answered one after the other:

1. Who serves sockets and timers then? The present core has an answer, the new one has none. A test shows the gap for one worker and a timer. For more workers and
   for sockets it follows from the code.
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
| Proof | A new claim: if all workers are awake, the lookout has a limit, or somebody is about to wake it. It changes the rules in duty.rs. That deliveries come from a thread that is not a worker is new there too |
| A waker that blocks | A waker is code of the program. If it blocks, it blocks the lookout, and then nobody is left again. In a worker that costs one worker. This gap stays, as in the present core. Wakers of the same look that were not called yet wait for one that blocks, as today. Tasks that were woken before it do not |
| Shutdown | It ends after the last worker, or when the limit of the shutdown is over |

### Alternative: the lookout replaces the watcher

By the author of the proof. **Nothing of it is built, modeled or measured.** The lookout is the only thread that sleeps with a limit, and workers sleep without one.

- The first worker that wakes up while all slept sets a one-shot timer of 1 ms. One exchange on a shared word decides who sets it, and nobody ever stops it.
- When it goes off, the lookout looks at the workers. If all sleep, it goes on sleeping without a timer. Otherwise it helps and sets the timer again.
- It wakes a worker that sleeps. If none sleeps and none begins a new turn, it serves sockets and timers itself.
- The claim no longer needs a second worker that sleeps: while a worker is awake, the timer is set, or a certain thread is about to set it, or the lookout is about to look.

| Saves | |
| --- | --- |
| Rules | The watcher, the count of limits, the rest and the relief: 5 of 35 functions in duty.rs, 15 of 65 in marks.rs, about 120 lines and their part of the proof |
| Wakes with single requests | The relief of a sleeper, counted at 0.10 to 0.14 for each reply |
| Rule 3, the alarm | It would be the same thing |

| Costs | |
| --- | --- |
| Under full load | A look each 1 ms where no worker sleeps with a limit today, about 0.6% of one processor. A tenth of that with a look each 10 ms while all are awake. Estimates |
| One request in an idle process | One system call for the timer, and one wake of the lookout for nothing |
| Work | The rules for sleeping are written and proved again, in place of step 1 and rule 3 together |

Open is whether a wake of the lookout costs less than the timed sleeps that it replaces.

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

## Proposal

| Step | Gain | Size, a guess |
| --- | --- | --- |
| **1. The lookout,** as in part 1 or in the larger form | The new core is no longer worse than the present one in this case. **Needed before it can be the default** | About 150 lines and one new claim |
| **2. Spare workers** | Something that neither the present core nor Tokio has without a call by the program | About 300 lines, and one more kind of sleep in the proof |

Both would come after the [queues](task-core-queues.md). The alarm of [rule 3](task-core-balance.md) touches the same rules as the lookout, so the two should be designed together. The larger form is that.

**How step 1 would be judged:** the two tests for blocked workers pass, a socket and a timer are served within 20 ms with 1, 2 and 8 blocked workers, and CPU and p99 of all other cells
stay within 1.03, among them one request every 20 ms.

**How step 2 would be judged:** with all workers blocked for 50 ms, p99 of other requests is at most 25 ms. With all workers computing, throughput stays within 1.03. Nothing else changes by
more than 3%.

**To decide:** whether step 2 is wanted at all, and whether it is on by default. Step 1 is recommended in any case.
