# Principles for many small tasks

What faults of Ritsu, measurements and other systems have in common, and where else it may apply.
Collected on 2026-12-29 for the owner. **Nothing here is a decision.** A change that follows from this page
gets its own row in the [decision log](decisions.md).

| | Principle | Kind |
| --- | --- | --- |
| 1 | [Let go of work before code of the user runs](#1-let-go-of-work-before-code-of-the-user-runs) | A promise breaks without it |
| 2 | [Do not wait for the slowest of a group](#2-do-not-wait-for-the-slowest-of-a-group) | A promise breaks without it, or a latency |
| 3 | [Try it in place, and hand over only what waits](#3-try-it-in-place-and-hand-over-only-what-waits) | Speed |
| 4 | [Meet less often, and take more each time](#4-meet-less-often-and-take-more-each-time) | Speed |
| 5 | [Let a measured signal set the amount](#5-let-a-measured-signal-set-the-amount) | Speed |
| 6 | [Count who can run, not who exists](#6-count-who-can-run-not-who-exists) | Speed and progress |
| 7 | [Go on early, and hold back only what others can see](#7-go-on-early-and-hold-back-only-what-others-can-see) | Speed |
| 8 | [Spread what would happen at the same moment](#8-spread-what-would-happen-at-the-same-moment) | Latency, and honest measurements |

**How to use them.** 1 and 2 belong into tests and proofs, because a fault there shows only when somebody is slow. The others are reasons
to measure something. Each of them costs more than it gains in some load, see [where they fail](#where-they-fail).

Words for the evidence: **shown** by a test or a measurement in Ritsu, **read** in the source of another system, **idea** without evidence here.

**Calibrate both directions.** A [same-binary duplicate](http2-measure.md#two-runs-without-a-sound-verdict)
can show runner drift, but not the effect of building at a different path.
A known loss also checks that the test can distinguish a slowdown from that
noise; the [public HTTP/2 rehearsal](http2-gate.md#rehearsal-contract-fixed-before-timing)
plants a large one. Detecting it would not establish sensitivity near 3%.

## 1. Let go of work before code of the user runs

A waker, a destructor and a poll can stop for any time. Whatever the thread still holds then stops as well.

| Found in the new core at `77e2b9a9` | Evidence |
| --- | --- |
| A task that woke itself was kept in a variable while wakers ran. Nobody else could run it | Shown. One of 2, 3 or 6 ready tasks stood still in 15 of 15 runs |
| `shutdown(5 ms)` took 1.5 s and returned success, because the last worker was listed as ended before it called wakers | Shown |
| `shutdown` called the wakers of a full runtime on the thread of its caller | Shown in the simulation |
| The result of a task reached its parent only after the waker of a stranger, who waited for a place in the full runtime | Shown. 1,504 ms with a waker of 1,500 ms |

**Found by machine.** Random programs whose user code may stop anywhere, checked only against documented promises, find all four. The last two were not known before.
A linear right to call user code, which is given up while work is hidden and for good when a worker has ended, makes Verus refuse
the first two orders in a small model.

A batch of one is not enough to justify a private handoff. A [forwarding waker](research-scheduler.md) can schedule work and then stop **inside the same callback**. Check who owns the code that runs after publication, not just how many callbacks remain.

A [task's own timer](sleep-floor.md#two-rules-and-their-breaking-schedules) can wait for its poll to return because the task cannot run twice. A different observer of the same timer cannot. Check the identity of the waker, not the thread registering it, and restore coverage before changing observers. A [separate clock comparison](sleep-parts.md#clock-choice) recovered the short tail, not the cost of a large batch.

**A remembered deadline is not a waiter.** [Cancel the next timer while the
previous callback is blocked](sleep-gate.md#alarm-coverage), then register a
later one. A minimum can still be useful for the next scan without excusing
a wake now. Republish any remainder before releasing a bounded batch.

**Elsewhere.** The marker of V8 has the same limit and says so: [work that is not published](https://github.com/v8/v8/blob/ad1a65ec399380e298e2f84ae6b04e574762cff8/src/heap/base/worklist.h#L59)
from a local list is invisible to other threads (read).

**Next places:** the loops of the present core that notify one source after the other, and every destructor that runs under a lock (idea). A [source lint](defect-lints.md) catches some direct waker calls under a named guard; the callback tests are still needed for roles, indirect calls and destructors.

## 2. Do not wait for the slowest of a group

A group is a good unit to start work, and a bad one to finish it.

| Place | Now | Evidence |
| --- | --- | --- |
| [io_uring](uring.md) | The next operations start when all of the batch have ended | Shown. After one read of 1 s, a cached read that takes 60 to 80 µs takes 1 s |
| `TcpStream::connect_any` | One address after the other, each up to its limit | Shown. 1.00 s and 2.00 s with one and two silent addresses and a limit of 1 s |
| Wakers of one look at the events | One that blocks delays those behind it | Shown, and [known](task-core-queues.md#how-it-is-built) |

A loop that refills each slot as soon as it is free, against one that waits for the whole batch, thousand cached reads of 4 KiB in a second:

| Slow operations of 2 ms | Whole batch | Refill | Ratio on four hosts |
| --- | ---: | ---: | ---: |
| None | 906 to 1,182 | 906 to 1,166 | 0.96 to 1.04 |
| 0.1% | 317 to 375 | 779 to 1,220 | **2.46 to 3.42** |

- The loops are small programs and not the driver of Ritsu. Its proofs speak about whole batches, so they are the larger part of such a change.
- On the disks of the runners both reach the limit of the machine, about 20,000 reads/s. That says nothing.

**Elsewhere.** A [study of io_uring in databases](https://arxiv.org/pdf/2512.04859) refills as well and flushes early if few operations are pending (read). For `connect_any`
the known answer is Happy Eyeballs, [RFC 8305](https://www.rfc-editor.org/rfc/rfc8305): start the next address after a short delay and keep the first.

**Share policy at the owner of the resource.** The [one-server trial](one-server.md)
can share connection seats across HTTP versions because one listener owns them.
An H2 stream stall and a blocked transport are different owners; resetting the
stream cannot unblock the transport. A WebSocket handed elsewhere no longer
belongs to the connection handler. A common timeout or report does not erase
those differences. The trial tested those API boundaries, not fairness across
clients or a shared bound on all application memory.

## 3. Try it in place, and hand over only what waits

A handover costs a queue, a wake and often another thread. Many operations would have been ready at once.

| Operation | Handed over | In place | Evidence |
| --- | ---: | ---: | --- |
| Read 4 KiB of a file that is in memory | 15 to 17 µs | 0.3 to 0.6 µs | Shown on four hosts. The second value is only the system call, without an interface around it |
| The same, not in memory | | 7 to 13 µs lost | Shown. So it pays from a third to a half of hits upwards |
| Start a task that never waits, and join it | 2,231 instructions | 413 | Shown for a trial without scopes, abort and panics. The real difference is smaller |
| The same for a task that waits once | 2,631 instructions | 2,318 | The same |

**A warning from Tokio.** Version 1.6.0 read files like this, with `preadv2` and `RWF_NOWAIT`. [Version 1.6.1 took it back](https://github.com/tokio-rs/tokio/blob/master/tokio/CHANGELOG.md)
after two weeks: on some kernels, 5.10 among them, a read that was only partly in memory [looked like the end of the file](https://github.com/tokio-rs/tokio/issues/3803). So:

- Only a full read counts. After anything shorter, zero included, the ordinary path reads again from the same offset.
- It is tested with files that are partly in memory, and stops trying after a few misses in a row.
- A large read would copy for long on a worker. It needs an upper limit.

**Elsewhere** (read):

- Deno [polls each operation once](https://github.com/denoland/deno/blob/5dc81de6790f4e801eb44cc78f2a313ed11b31f7/libs/core/runtime/op_driver/futures_unordered_driver.rs) when it is submitted and stores only what is pending. Its interface also has a lazy form.
- `UNDISPATCHED` of Kotlin and async functions of C# run up to their first wait in the caller.
- Chromium separates [a call that may block from one that will](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/base/threading/scoped_blocking_call.h#L24). "May" is the case for trying first.

**What stays different:** a task that starts in place delays its parent and does not run beside it. So it is a call of its own, and `spawn` keeps its meaning.

**A repeat is different.** An unrelated wake need not repeat a [stream read](http2-cpu.md) that already blocked after subscription. Refresh the observer instead. This needs a live notification path and the same operation: a caller-supplied callback can change between polls.
A [short stream read](http2-cpu.md#linux-short-read-trial) needs two distinct facts: the operation drained the source, and no later report was cleared. A generation comparison supplies only the second. Unix ancillary data can invalidate the first.

An [earlier alarm](http2-native-turns.md#counting-the-driver-after-rearming) can also stay registered when a deadline moves later. Check the actual time before expiring anything, refresh a changed waker and replace the alarm if a new deadline comes first.

**Time the result, not each step toward it.** A timeout that lets a ready
operation win will never stop a loop of individually timed, ready reads.
Wrap the whole operation and let its existing cooperative yield expose the
clock. A cumulative allowance needs a separate check before another
operation can enter a zero-duration race. [HTTP deadlines](http-deadlines.md)

No alarm is needed for a ready operation with a known absolute system deadline.
[Deferring its construction](websocket-cost.md#cut-2-a-ready-absolute-timeout-does-not-need-a-timer)
removed about 260 timer instructions from a short WebSocket echo, not 260
instructions of registration work: ready operations already did not enroll.
Keep the clock identity and initial time sample if they can change during
poll, and preserve the final operation-first attempt. Counts do not decide
CPU or tail latency.

Poll an operation that is usually ready [once before building its timed wait](websocket-cost.md#cut-8-poll-the-flush-once-before-building-the-timed-wait).
For the WebSocket flush this kept the gain of a constant that declared it a no-op, without
an API. Keep the cooperative checkpoint and commit delivery at the same cut. The operation
must have no effect when dropped while pending. Skip this for a turn that might need to
service another deadline.

Set up an async wait [after the buffered decode](websocket-cost.md#cut-10-enter-the-receive-future-for-waiting-only-after-buffered-decode).
Even when LLVM inlines a child coroutine, it can keep state setup and a
second result dispatch. A [ready write result](websocket-cost.md#cut-11-poll-the-write-chunk-directly-inside-the-receive-pump)
can be committed without a wrapper coroutine only if the commit still
precedes timer retirement. An enrolled timer may own a waker whose
destructor panics; absence of another await is not sufficient.

A buffered parser may skip intermediate decisions only when they cannot
reject or complete earlier. The [short WebSocket header path](websocket-cost.md#cut-3-admit-an-already-buffered-short-data-header-once)
checks this against the bytewise rule: valid header prefixes still wait for
the whole key, while invalid lengths still fail before it arrives.
Move [role-specific setup](websocket-cost.md#cut-12-reserve-masking-keys-only-on-the-client)
under the role check: even computing the arguments to a no-op helper can
leave a division and call on the ready path. Inlining [both decoder boundaries](websocket-cost.md#cut-13-inline-the-short-binary-dispatch-into-buffered-receive)
removes packaging on the eligible path but can grow the frame for fallback.
Inspect both paths rather than assuming the annotation helps them equally.


**Count the wait as well as the operation.** [Server-only echo counts](echo-cost.md#forced-park-changes-the-instruction-bill) differed by at most 3.0% between adjacent sample slopes when the peer verified a park, but by up to 30.6% in unforced short trains. An instruction budget that spans a wait needs an explicit batching and parking condition. Run the actual CPU and tail screen separately.

An empty result can survive [enrollment](readiness-loop.md#retaining-a-miss-across-enrollment)
if a generation sampled **before** the call still matches after enrollment.
Count reports even without waiters. Another waiter's clear is not evidence
that this waiter retried. The saved syscall trades against a shared update
on every report.

**Next places:** metadata of files, and name resolution from a cache (idea).

## 4. Meet less often, and take more each time

| Place | Evidence |
| --- | --- |
| Detach both TLS completion wakers under one lock, then wake or drop outside | [Work counts](tls-proof.md#small-exchange-work-counts): 58 to 54 locks per small exchange. Only the loan holder can register; another wake can only remove entries. Not a timing result |
| A receiver of a channel takes up to 32 values under one lock | Shown: 0.61 to 0.86 of the time for each message with 8 senders and 8 receivers. **1.02 to 1.15 with one of each on x64**, 0.81 to 0.83 on arm64 |
| A worker gives the surplus of a batch to the shorter of two random queues, at once | A model: p99 of 539 µs with 0.05 foreign locks for each reply. The [shortest queue](task-core-queues.md) has 483 and 0.42, the present rule 1,648 |
| All spawns count up and down on one shared `Arc` | Shown: with a list for each worker, four workers on four whole cores spawn 1.55 to 1.65 times as much (four hosts). It explains a part of why more workers do not spawn more |

**Elsewhere** (read):

- CockroachDB splits its Raft queue into [shards with workers of their own](https://github.com/cockroachdb/cockroach/blob/11147ab57483aac4cbd8bf18193ff0492f409db6/pkg/kv/kvserver/scheduler.go#L225), one of them for urgent ranges.
- Pingora keeps the newest idle connections in a [small queue without a lock](https://github.com/cloudflare/pingora/blob/cdf55a0f6e9daa73f4814e11e0ca88ea8069b77d/pingora-pool/src/connection.rs#L101) before a locked map.
- The thread pool of Bun lets [one waking thread wake the next](https://github.com/oven-sh/bun/blob/43ab102b1ac9af5b20e06553111791dacedea711/src/threading/ThreadPool.rs#L77), but has
  [a second call that wakes all](https://github.com/oven-sh/bun/blob/43ab102b1ac9af5b20e06553111791dacedea711/src/threading/ThreadPool.rs#L735) for a few long jobs, since in a chain the last of n starts n wakes late.
- Tokio's receiver has [`recv_many`](https://github.com/tokio-rs/tokio/blob/5b726c6fd0b058af3664fbbfd5fa20a75ebb73be/tokio/src/sync/mpsc/bounded.rs#L319), so the call has a known name and form.
- Tokio lets [at most half of the workers search](https://github.com/tokio-rs/tokio/blob/5b726c6fd0b058af3664fbbfd5fa20a75ebb73be/tokio/src/runtime/scheduler/multi_thread/idle.rs#L110) for work at a time.
- celld (Durable Objects by Deno, in Rust, now merged into workerd) commits log entries [in groups without waiting for a group](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/celld/node_log.rs#L160): block for the first,
  take what has already arrived, commit once. A burst of eight had paid for eight chains of `fsync`, about 4 ms each. Merging at the sender was tried there and gained nothing, because no queue forms on that side.
- [ffwd](https://www.cs.uic.edu/~jakob/papers/sosp17_draft.pdf) sends operations to one thread that owns the data, in place of a lock.

**Inspect the emitted loop.** In the [WebSocket mask loop](websocket-cost.md#cut-9-reuse-the-wide-xor-lanes-for-in-place-text-masking),
checking the last valid start exposed the range bound to the compiler;
checking remaining length emitted an extra bounds check. The wider step
still gives the same bytes and phase. In the [short append tail](websocket-cost.md#cut-15-apply-masking-to-four-byte-tail-groups-as-a-word),
explicitly packing four bytes emits a word XOR, where adjacent byte XORs
stayed scalar. The one-byte path gains checks rather than losing work;
static instruction counts do not bound p99 for short offers. Read the loop in the
shipped object, not only in a probe: a [wider append](websocket-cost.md#cut-6-group-the-fused-mask-copy-in-four-lanes)
halved the loop when compiled as one unit, but went through the stack in the library.

**Count work done for others during a wait.** A worker can drain the same queue depth more slowly if it also delivers large batches. In a [closed-loop replay](busy-tail.md), spreading the same CPU budget over polls instead of charging the batch winner cut p99 by 204 / 167 µs. A model, not a measured cause: compare the same requests at equal depth, not separate phase percentiles.

**Count lookups that return nothing.** In the [HTTP/2 control](http2-request-cost.md#baseline-server-only-instruction-slopes), the coalesced grant function rose from 166 instructions per serial request to 11,547 in the 100-stream replay. A scan for an eligible window can cost more than sending a grant. Count attempted lookups separately from selected updates before replacing the table or changing fairness; the burst slope itself was unstable. In the [indexed replay](http2-shape.md#where-the-gap-remains), the two grant bodies together fell to 72 instructions per burst request, but allocating and handling bytes still left the server above target. Charge index maintenance too: clearing already empty bits during collection cost more than choosing the next ready row.


**A nonblocking wait can still consume someone else's wake.** Before letting another worker scan a kernel queue, separate transferable readiness from private park and retirement bells. A bounded drain also needs a way to observe the remainder without another arrival. The [Linux trial](few-cpus.md) uses level readiness of an inner epoll set; it assumes kernel progress and does not protect against a blocking poll.

**Count the cost of keeping work local.** [Returning a wake to the previous worker](task-core-sticky.md#fewer-moves-almost-the-same-cpu) replaced steals with remote publications. On ARM64, worker changes fell from 0.569 to 0.116 per reply but CPU fell by less than 1%. Check both sides of the split: a successful remote wake does not advertise a singleton left behind a blocking callback.

**Identify what is waiting before moving a queue.** A peer can steal a runnable, not an unread socket edge. Conversely, waiting on every socket cannot reveal a lone child hidden behind its parent's poll. In the [joined replay](own-busy.md), even the median child wait exceeded the p99 budget in 47 of 48 pairs. Check that floor before tuning rare outliers.

**Balance is not a tail budget.** In the [shard replay](shard-lookout.md), independent queues at the archived shard CPU cost looked fast enough until the two-worker dispersion not explained by the queue model was carried forward. Report that residual and an idealized bound separately; do not transfer a p99 advantage from a saturated client or transfer a watch saving from a different reactor.

**Count activations, but trace the wait.** In the [one-CPU screen](one-cpu-tail.md), the lazy arm used the same CPU as the present core with about one eighth the activations and over four times the p99. This does not show whether the event waiter was runnable, asleep or working on other events. Join kernel and user traces by request, then compare additive terms on the same tail requests.

**Time the wake itself.** On [Xeon guests](single-tail.md#where-the-time-went) the interval from `sched_waking` to `sched_wakeup` averaged 159 µs on slow replies, before the worker was reported runnable. A trace starting at `sched_wakeup` misses it. Compare the same executable with itself and count consecutive uses of the same waiter: a shared driver and two fixed owners can expose different wake costs at the same arrival rate.

**Separate waking from running.** An epoll waiter can be awake in the kernel while the runtime still counts it as parked. In the [handoff traces](one-cpu-handoff.md), two waiters slept about 10 µs at median but then waited 87 versus 678 µs to run. Count compute boundaries crossed after the wake, and switches without a sleep, before changing who rings a bell. An earlier switch alone need not drain the old backlog.

**Next places:** permits of a semaphore that are given back together, and a scoped start of n tasks that wakes n workers (idea).

## 5. Let a measured signal set the amount

A fixed batch is right for one load. What others adjust, and by what (read):

| System | Adjusts | By |
| --- | --- | --- |
| [Tokio](https://github.com/tokio-rs/tokio/blob/5b726c6fd0b058af3664fbbfd5fa20a75ebb73be/tokio/src/runtime/scheduler/multi_thread/stats.rs#L33) | How many tasks run between two looks at the shared queue, 2 to 127 and 61 at first | A moving average of the time of a poll, for a look each 200 µs |
| [blocking](https://github.com/smol-rs/blocking/blob/3886a395058267a2eb444be9f6f63425516b9ced/src/lib.rs) of smol | Threads for blocking work | A new one while more than five jobs wait for each idle thread |
| [PostgreSQL](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/backend/storage/aio/read_stream.c) | How far it reads ahead | Whether recent blocks were in memory and whether it had to wait |
| [Umbra](https://db.in.tum.de/~kohn/papers/query-scheduling-sigmod21.pdf) | Rows in one piece of work | Measured speed, for pieces of 1 to 2 ms |
| [CockroachDB](https://github.com/cockroachdb/cockroach/blob/11147ab57483aac4cbd8bf18193ff0492f409db6/pkg/util/admission/elastic_cpu_granter.go#L37) | CPU for background work | The p99 between ready and running, 1 ms. Down faster than up |
| [CockroachDB](https://github.com/cockroachdb/cockroach/blob/11147ab57483aac4cbd8bf18193ff0492f409db6/pkg/util/admission/kv_slot_adjuster.go#L99) | Requests at once | Ready goroutines for each processor. Down from 32, up only below 16 |
| [Prometheus](https://github.com/prometheus/prometheus/blob/af9983c9b63dba93ac6ae78f1bc2b806bce8aec5/storage/remote/queue_manager.go#L1903) | Parallel senders | Arrivals and time for each send. No change within 30%, and never down while it is behind |
| [V8](https://github.com/v8/v8/blob/ad1a65ec399380e298e2f84ae6b04e574762cff8/src/heap/scavenger.cc#L1594) | Threads for a young collection | One for each MB, at most 8 |
| [Linux](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/networking/napi.rst#L352) | Interrupts of the network | None while `epoll_wait` finds events. They return when it finds none, or after a time as a safeguard |

**The common shape of a control that does not swing:** two limits with a gap between them, a fast step to the safe side and slow ones back, a bound for both ends,
and a safeguard that does not depend on the signal. The CockroachDB authors also chose [a raw signal over a smoothed one](https://github.com/cockroachdb/cockroach/blob/11147ab57483aac4cbd8bf18193ff0492f409db6/pkg/util/goschedstats/runnable.go#L36) where it has to be quick.

**Next places:** how often a busy worker looks for events (0.38 looks for each reply with 5,000 connections against 0.03 in Tokio), how many workers take part in a small load,
how many tasks a thief takes, and the size of an io_uring batch. The safeguard for the first is a separate limit for timers and for stuck workers.

Check that yesterday's signal predicts the next decision. In a [ready-burst replay](mixed-task-sizes.md), one deferral cut short p99 by 58% with repeatable polls but lost the gain after shuffling their costs. A bound on overtakes is not a time bound when the next poll can stop.

**Calibrate the worst-host veto, not just the median.** [One WebSocket calibration](websocket-cost.md#fragment-tail-miss-and-next-pilot)
passed with the assigned labels, but crossing 1.20 was possible on three of its ten x64
hosts by relabeling unchanged builds. Report host models, within-host paired rounds and
power for host-local losses before changing a future screen; never rescore a recorded miss.

**Check who stops voting.** The [single-arrival replay](task-core-swap-checks.md#what-the-archived-controls-can-and-cannot-detect) can detect a uniform loss and still pass a loss confined to hosts whose duplicates disagree. Repeatability of selected hosts is not coverage of a CPU stratum; retain those observations and confirm the stratum separately.

For a sampling clock, test gaps on both sides of the last fast look. Separate fixed start periods from delays after a find, and active gaps from all-asleep gaps. A longer hold can shift the next slow look past an arrival, and rest can hide the difference between holds ([schedules](lookout-schedules.md)).

A scheduled look before a deadline can save a signal, not the obligation. [A 1 ms look](task-core-idle.md#one-active-clock-trial) just before expiry must retain the request or commit another wait: the next ordinary look can already be 999 µs late.

Count the observations needed before a call, not just the tick length. A wake can resume an overdue patrol or start a whole new interval. A fresh turn may then need a second interval even when work is already visible ([confirmation trial](lookout-confirmation.md)).

For retained memory, count the live blocks after a completed exchange **and**
the allocation calls on return to work. A smaller idle footprint can just
move allocations to the next request. Separate shared table growth from
per-connection reservations; see the [idle connection counts](connection-memory.md).
Check the largest suspended phase too: setup can determine the size of the
whole future long after it finishes. A temporary box helps only if another
phase does not need the same space, and costs an allocation at setup
([TLS example](tls-idle.md#counts)). Sample after both small and bulk traffic:
a peer can force a private window to grow, and a library may leave its own
buffer large until the next receive. Separate the ability to trim storage from
having a true idle signal: pending I/O can be part of a busy transfer, and a
counter on received records cannot fire after the last one
([HTTPS example](https-memory.md#post-bulk-idle-reclamation)).

## 6. Count who can run, not who exists

| System | How it knows that a thread is blocked (read) |
| --- | --- |
| [Linux work queues](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/core-api/workqueue.rst#L123) | The scheduler tells the pool. Work starts only if nobody of that processor is running, and [long work stops to count](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/kernel/workqueue.c#L1586) |
| Chromium | The code says so. "Will block" adds a thread at once, "may block" [after 1 s](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/base/task/task_features.cc#L70) in the foreground |
| MySQL thread pool | A query runs [longer than a limit](https://dev.mysql.com/doc/refman/8.0/en/thread-pool-operation.html), 60 ms by default |
| Kotlin | The code says so. A thread returns its permit for the processor before blocking work |

The design for [blocked workers](task-core-blocked.md) uses only time, 10 ms. **An idea to add:** a hint in the types, as in Chromium. A call that says "will block" could start a spare worker
at once and need no guess. The time stays for code without the hint. That also reopens [0050](decisions.md), whose reason was that a started task could not leave its worker.

celld counts [two things for each of its V8 isolates](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/logic/isolate.rs#L11): turns that run or wait, which are load, and requests that live there, which are memory. Its reason to count the queue as well:
only one turn runs there at a time, so the running ones alone could never ask for help (read). For Ritsu that means length of the queue for placement, and tasks alive only for limits.

The same view for a small load: a worker that is awake without work is not free capacity but cost.
A wake without a poll can still buy coverage. Of [316 / 19 such lookout calls](sleep-wakes.md#which-wakes-bought-help) for alarm attendance, 313 / 19 led to an event wait. Separate who was signalled, whether the kernel found a waiter and which duty the receiver took before calling a wake wasted.

Count driver returns separately from task polls: [two event batches per poll](research-light-load.md) on one backend do not imply two runnable tasks or predict another backend's wake cost.

In a closed-loop benchmark, a busy server is not enough to qualify a result.
In the [ARM64 depth screen](task-core-swap-checks.md#depth-reviews-and-small-loads)
both server workers could be busy while the client ran out of headroom.
Measure the busiest client thread as well as server CPU; scaling the server
down can preserve local depth but removes the very handoffs a wider test measures.

## 7. Go on early, and hold back only what others can see

| System | What it does (read) |
| --- | --- |
| [workerd](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/io-gate.h#L18) (Durable Objects) | A write is confirmed to the program at once. Messages to the outside wait until it is on disk, and are never sent if it fails |
| The same, [SQLite](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/actor-sqlite.h#L29) | Writes of one turn join one transaction, which nobody asked for |
| [Bun](https://github.com/oven-sh/bun/blob/43ab102b1ac9af5b20e06553111791dacedea711/src/event_loop/DeferredTaskQueue.rs) | A streamed write goes out at the end of the turn, unless the buffer is full or the program flushes |

Separate receiving bytes from acting on them. A [header in a short read's spare space](http2-native-turns.md#ready-upload-bursts) saved a receive without moving the point where the driver collects credit. Readiness alone does not mean two pages can be decoded in the same turn.

A proved terminal boundary can also avoid preparing for a wait. In
[HTTP/1.1](http1-request-cost.md#cut-1-no-watchdog-for-an-already-complete-head-or-fixed-body),
a parsed head and the end of a fixed body need no timer; a partial head or
unfinished body does. Count timer construction separately from registration
and compare whole-server CPU and p99 before adopting: changing pipeline depth
alone substantially changed the instruction gap against Hyper.

Batching ready I/O is not the same as running more application code before
committing earlier output. In [HTTP/1.1](http1-request-cost.md#shape-follow-up-flush-before-the-next-handler),
read-ahead cannot guarantee that the next handler will return, even on its
first poll. Keep the earlier flush before entering it. A loan that comes
back before collection starts needs no notification; have the same lock
record both the intent to wait and the settlement so a genuinely pending
collector cannot miss the signal.

**Next places** (idea): one flush for all responses that a connection produced in a turn, which HTTP/2 will need, and one `fsync` for all writers that wait for it, as group commit does.
Neither may weaken what a completed call promises today.

## 8. Spread what would happen at the same moment

- Prometheus gives each target a [fixed offset in its interval](https://github.com/prometheus/prometheus/blob/af9983c9b63dba93ac6ae78f1bc2b806bce8aec5/scrape/target.go#L179) from a hash (read).
- WebKit hands a contended lock over fairly only [after a random time](https://github.com/WebKit/WebKit/blob/be01776d5e608f82be1915d6fc9ce90eca13626d/Source/WTF/wtf/ParkingLot.cpp#L178), at most once in about 1 ms, and lets others pass in between (read).
- The mutex of [async-lock](https://github.com/smol-rs/async-lock/blob/c51dd2792aa614b8600716ea4af9571791cee50f/src/mutex.rs#L22) of smol does the same with a limit: others may pass until a waiter has starved for 0.5 ms (read). It is safe code
  on top of a listener, so the closest example.
- **Our own case:** a load generator whose timer has steps of 1 ms sent bursts, and hid for days how single requests behave. A model whose bursts and patrol both had a period of
  exactly 1 ms had the same fault (shown).

**Next places** (idea): the first patrol of each worker, timers that many connections set with the same length, and a mutex that lets others pass for a bounded time. The last one gives up strict order,
so it would be a type or a mode of its own.

## Finding faults by machine

Principle 1 came from faults that no test had looked for. [celld](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/docs/testing.md) (read) is built so that such tests are cheap:

| It does | In Ritsu |
| --- | --- |
| All decisions about coordination are a pure core without I/O. A simulator drives the clock, the randomness and the store, and can stop a node at each `await` | The simulation has a clock, sockets and seeds. Stops in code of the user are new |
| A model with a fixed verdict for each configuration. Most of them must **fail**: an old fault, or a checker that was broken on purpose | Wrong rules that a proof must refuse, and planted faults. The same idea |
| The model also removed code: a safeguard that prevented nothing that was promised, and could lose data | Idea: ask of each rule for sleeping which promise breaks without it. A rule that none needs goes |
| A lint forbids clocks, randomness and spawns outside of one module | Idea, for the new core: whatever bypasses `sys` escapes the simulation |
| A `select` with a fixed order [needs a reason as text](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/celld/tokio_select.rs#L63) | Idea, for [`select!`](futures.md#macros), whose order is always fixed. A comment may do |

It does not run its model in CI and updates it by hand. The proofs of Ritsu read the production text, which is the stronger form.

A profile check needs both a workload control and an observation control.
Hold one host out of the same-binary spread estimate before counting false
alarms; testing on the samples that set the margin cannot refute it. A quality
gate can detect bad evidence, but it cannot turn an unknown result into
absence. The [profile trial](prof-assert.md#evidence-and-tuning) tests those
policy distinctions; native repeatability is a separate measurement.

A static artifact can show a cost that a per-operation counter merges into
other work, such as an outlined atomic. It cannot tell how often that code
executes. Conversely, an erased call can keep code small: in the
[stdio trial](static-cost-checks.md#source-and-dynamic-dispatch), specializing
one producer shrank text, while specializing two output callbacks duplicated
channel and future code. Check both the call site and the whole artifact.
Use [compiler source and inline locations](ir-debug.md) to identify the
operation before pricing it; an await state's field extent is not the full
future layout, and neither size implies a retained allocation. Debug points
and inline frames are witnesses, not full source spans: keep unavailable
columns and erased code distinct from zero work, and preserve the build and
workload that produced each attached count or sample.

**Name both the work and the resource.** The [memory assertion trials](memory-assertions.md)
show why a thread's allocation delta does not own the blocks another thread
may free. Track identity after attribution; do not subtract an unrelated free
from a measured allocation. Check a cold branch both taken and skipped. A
runtime stack watermark is evidence of bytes written, not a bound on paths
that did not run or on space the compiler reserved without writing it.

## Where they fail

| Principle | Counterexample |
| --- | --- |
| 3 | Files that are rarely in memory lose 7 to 13 µs for each read. A long computation in place stops its parent |
| 4 | Several values at once are slower for one sender and one receiver on x64. Batches of 128 writes raised their latency [from 12 to 201 µs](https://arxiv.org/pdf/2512.04859) in that study |
| 5 | Each control adds a state. A wrong signal swings, and a proof has to hold for every value that it may choose |
| Sharing work at all | [Pingora](https://github.com/cloudflare/pingora/blob/cdf55a0f6e9daa73f4814e11e0ca88ea8069b77d/pingora-runtime/src/lib.rs#L22) has a runtime without stealing, because stealing cost its load more than it gave. [InfluxDB](https://github.com/influxdata/influxdb/blob/185688a5a813016c0d26ec10abbad2ca770670ed/core/executor/src/lib.rs#L49) runs queries in a second runtime with low priority, so that long polls do not delay I/O |

## What fits Ritsu

Not everything here should be built. An idea fits if the answer to each question is yes:

1. Does it remove a stall that users can meet, or a cost that a measurement in Ritsu has shown?
2. Does it work in safe code, or with less unsafe code than now?
3. Do the proofs keep their claims, with the new part as a pure function or a separate type?
4. Does it leave the promises alone: strict order where it is documented, help within about 1 ms, cancellation that loses nothing?
5. Is the ordinary case at most 3% worse?
6. Does it replace a mechanism, or stand apart from the others? One more rule in the scheduler has to remove another one.

Count the obligations, not just `unsafe` blocks. When a proof replaces a storage type,
check implicit destruction as well as explicit transitions. In the [task cell trial](task-core-prototype.md#unsafe-code-and-its-alternatives)
the proof cell had the same allocation and atomic counts but did not destroy a pending
future at last release. Boxing alone and locking the transfer had different costs.

**Take.** They fit as they are, and touch the scheduler little or not at all.

| Order | Idea | From | Decided by |
| --- | --- | --- | --- |
| 1 | Tests and proofs for principle 1 | Our own faults | The simulation finds each fault again if it is put back |
| 2 | Start the next address early in `connect_any` | RFC 8305 | One silent address costs less than 300 ms |
| 3 | Refill the io_uring driver | Databases | A cached read beside one of 1 s stays below 1 ms. The proofs of the batch are the price |
| 4 | A call that receives several values | Tokio's `recv_many` | The table of principle 4 on the final interface. The ordinary receive does not change |

**Adapt.** The idea fits, its usual form does not.

| Idea | From | What has to change |
| --- | --- | --- |
| Read files in place if they are in memory | Tokio 1.6.0 | Trust full reads only, give up after misses, limit the size, and test partly cached files on old kernels |
| Start a task in place | Deno, Kotlin | A call of its own, with scopes, abort and panics. `spawn` stays |
| Look for events by a measured interval | Tokio, Linux | It replaces the fixed 50 µs and 64 turns. Timers and stuck workers keep a limit of their own. CPU at least 5% lower with 5,000 connections |
| Refuse a connection at the limit | celld | It [accepts and answers 503](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/logic/isolate.rs#L160), because a client in the backlog waits without an answer until its own deadline. `ritsu-http` leaves clients there on purpose. So this would be an option beside that |
| Fewer workers for a small load | CockroachDB, Erlang | Decided with the lookout, as one design. A raw signal and two limits |
| A hint for calls that will block | Chromium | Part of the design of spare workers, and optional |

**Leave.** They conflict with a goal or solve a problem that Ritsu does not have.

| Idea | From | Reason |
| --- | --- | --- |
| An arena for futures | Deno | Unsafe code for each poll. Reuse of memory alone saved 9% of the instructions and nothing in time |
| Moving young tasks to another place later | Generational collectors | A future cannot move after its first poll |
| A runtime without stealing | Pingora | It gives up help for tasks behind a stuck worker |
| Data owned by one thread, for the queues | ffwd | A queue was held for at most 0.8% of the replies |
| A thread for each query | PostgreSQL, MySQL | Against light tasks |
| A mutex that lets others pass, as the default | WebKit, smol | It breaks documented order. As a separate type it would need a user first |
| Holding back output until it is durable | workerd | It belongs to a program or a storage library, not to a runtime |

## The measurement

[Run 52342479887](https://github.com/mkusaka/ritsu/actions/runs/52342479887) on 2026-12-29 at `202a640`, four free runners of GitHub: two with Neoverse-V3, one EPYC 9V74 and one EPYC 9V45, Linux 7.0. All
[356 values](../perf/principles-52342479887.csv).

- The machines are shared and virtual, and there was one build of each program. Compare arms on one host, not hosts.
- A slow operation of the ring is a timer of 2 ms and not a slow disk.
- The programs and the channel method were a trial on a branch that is deleted. They are not in this repository.
- The instructions for tasks were counted on a Mac with arm64 and one worker, as the difference between runs of 100,000 and 2,100,000 tasks.
- Files of other systems were read at the revisions in the links, most of them only in the files that are linked. Claims about their speed are theirs.

For measurement lessons about locality, wake latency and worker help, see the
[performance guide](performance-guide.md#patterns-worth-checking-first).

A [compiler-version comparison](rust-version.md) needs two controls: the same
source on both compilers, and the old and new source on the same compiler.
Only the latter can justify requiring a new source-level feature.
