# Decision log

What was tried in design and optimization, and why each idea was kept or dropped.
Each row states one decision. The linked page has the evidence. This log does not
repeat it.

| Status | Meaning |
| --- | --- |
| adopted | On main, or the rule in force |
| rejected | Tried or examined, and not used. An opt-in form may exist |
| open | Not decided, or the present choice is under review |
| replaced by NNNN | Was in force until that decision |

**Rules.** A change of a default, an algorithm, a data structure or an API design adds
or updates a row in the same commit. So does an idea that was tried and dropped. New
rows go to the end with the next number. Numbers never change. If a decision is
reversed, keep its row, set the status to its successor and add a new row. Update the
row itself only when new evidence confirms or refines it.

- The date is the day of the decision. A later change of status does not change it.
- The reason is one sentence. Mark it as (inferred) if no source states it, and as
  (stated afterwards, date) if it was added later by someone who took part. Otherwise
  write "No reason recorded".
- Add a page from the [template](decisions/template.md) only if a row is not enough.
  Name it `decisions/NNNN-short-name.md`.
- `python3 scripts/decisions.py` checks numbers, dates, status, successors and links.

## Decisions

| Number | Date | Topic | Status | Reason | Evidence |
| --- | --- | --- | --- | --- | --- |
| 0001 | 2026-12-26 | A started task stays on its worker | adopted | Only the owner may poll or destroy a task, which keeps the first design and its proofs simple (partly inferred). | [details](decisions/0001-pinned-tasks.md) |
| 0002 | 2026-12-27 | A started task may move to another worker | open | The owner agreed to the goal of light M:N tasks, and a prototype has to show whether moving them pays (stated afterwards, 2026-12-27). | [requirements](task-core.md), [details](decisions/0001-pinned-tasks.md) |
| 0003 | 2026-12-26 | Stealing only before the first poll, off by default | adopted | An unstarted job can move without an argument about pinning and wakes, and contention was to be evaluated before stealing is on by default. | [details](decisions/0003-steal-before-first-poll.md) |
| 0004 | 2026-12-26 | Wake at most one idle worker for each job that can move | adopted | Waking all peers made submission slower with 4 and 8 workers. | [measurement](fanout.md#measurement) |
| 0005 | 2026-12-27 | Worker backends Ticket, Inline, Atomic, AtomicSlots and Embedded | rejected | Atomic slots broke six fixed limits and Embedded cost more CPU, so the mutex inbox is the only one left. | [details](decisions/0005-worker-backends.md) |
| 0006 | 2026-12-27 | Local executors ticket_executor and compact | rejected | The first lost its only users with the backends, and the second was unused. | [details](decisions/0006-local-executors.md) |
| 0007 | 2026-12-27 | A slot for the latest wake instead of a plain FIFO | open | It helps one pair of tasks but delays all others, so FIFO stays until a server load shows a gain. | [details](decisions/0007-wake-order.md) |
| 0008 | 2026-12-27 | Serve a new priority job in the first tick | rejected | The measurements depended on CPU placement, and no numbers for this variant are recorded or in the available logs. | [log](progress.md#guard-ownership-peer-service-and-timeout-disposition) |
| 0009 | 2026-12-26 | One run queue for each worker, no shared one | adopted | No reason recorded, not in the available logs, and no measurement compares the two. | [worker](runtime.md#admission-and-wakeups), [prototype](task-core.md#scheduler-first-version) |
| 0010 | 2026-12-27 | One I/O queue for each worker instead of a shared one | adopted | A started task never leaves its worker, so an event in a shared queue often reaches the wrong thread. | [details](decisions/0010-io-queue-per-worker.md) |
| 0011 | 2026-12-26 | A reactor thread waits for all sockets by default | replaced by 0012 | Each event had to cross from that thread to the worker. | [placement experiment](io.md#linux-placement-decision) |
| 0012 | 2026-12-27 | Workers wait for their own sockets by default | adopted | Two complete evaluations broke no limit, with 10 to 44% more replies per second at 1,000 busy connections. | [details](decisions/0012-worker-driver.md) |
| 0013 | 2026-12-27 | A LocalExecutor keeps the reactor thread by default | adopted | It is often created for one call, which would open descriptors for nothing. | [reasons](defaults.md#localexecutor) |
| 0014 | 2026-12-27 | A busy worker looks for events after 32 turns | replaced by 0015 | With long turns an event waited for up to 32 of them. | [details](decisions/0015-look-interval.md) |
| 0015 | 2026-12-27 | A busy worker looks for events after 50 µs or 255 turns | adopted | A bound in time holds for long turns, and 25 or 100 µs were not better on both machines. | [details](decisions/0015-look-interval.md) |
| 0016 | 2026-12-27 | A worker without sockets and timers sleeps on a condition variable | adopted | Only a waker can end that sleep, so the way through the kernel queue is a detour. | [details](decisions/0016-plain-sleep.md) |
| 0017 | 2026-12-27 | A worker fires the timers of its own tasks | adopted | A timer thread had to interrupt the sleeping worker, which broke the limit for timer p99. | [details](decisions/0017-timers-in-driver.md) |
| 0018 | 2026-12-27 | A timing wheel instead of the BTreeMap for timers | rejected | The wheel loses with deadlines over 16 minutes and holds over 4 MB for 1,000 timers. | [details](decisions/0018-timing-wheel.md) |
| 0019 | 2026-12-27 | Spin before a worker parks | rejected | Gains depend on placement, and single tasks and rare wakes can cost more CPU. | [details](decisions/0019-spin-before-park.md) |
| 0020 | 2026-12-27 | Inline readiness registration as the default | rejected | Throughput changed by less than 1% and some tails grew, so it stays a feature. | [details](decisions/0020-inline-readiness.md) |
| 0021 | 2026-12-27 | Fewer checkpoints and more inline hints in socket transfers | rejected | Neither changed throughput by more than about 1%, and some tails grew. | [checkpoints](polling.md#transfer-checkpoints), [hints](polling.md#cross-crate-inlining) |
| 0022 | 2026-12-27 | A poll(2) driver on macOS | replaced by 0023 | Each event scanned all waiting sockets. | [former driver](io.md#former-poll-driver) |
| 0023 | 2026-12-27 | kqueue with edge triggers on macOS | adopted | With 2,000 idle connections p50 fell from 16,488 to 12.5 µs on a loaded Mac. | [measurement](io.md#macos-readiness) |
| 0024 | 2026-12-27 | Readiness listeners borrow the wait queue of their descriptor | adopted | Registering a socket pair takes 2 allocations in place of 6. | [measurement](io.md#borrowed-linux-readiness-registrations) |
| 0025 | 2026-12-26 | io_uring for files only, as an explicit choice | adopted | It did not beat blocking threads in every cached read test, and a silent fallback could repeat a write. | [details](decisions/0025-io-uring.md) |
| 0026 | 2026-12-27 | Ring staging storage is allocated on demand by default | rejected | A burst of 32 reads was slower on demand, by 11.3% in one run and 1.3% in another. | [decision](uring.md#staging-policy-decision) |
| 0027 | 2026-12-27 | File reads use pooled buffers only on request | adopted | Pooling saves 4 KiB per read but was not faster in every run. | [measurement](files.md#fresh-and-pooled-reads-at-depth) |
| 0028 | 2026-12-27 | Lock-free queues in place of the mutex inbox | rejected | The generic queue was not faster than its reference, and the worker built on such words broke fixed limits. | [details](decisions/0028-lock-free-queues.md) |
| 0029 | 2026-12-26 | Search the inbox for a job that can move | replaced by 0030 | With one such job in four the scan took 506 µs against 227 for VecDeque. | [measurement](storage.md#storage-and-admission-comparisons) |
| 0030 | 2026-12-26 | Keep links to the jobs that can move in the inbox | adopted | The newest one is found and removed in constant time. | [measurement](storage.md#storage-and-admission-comparisons) |
| 0031 | 2026-12-26 | Recycle the signal and join cell of finished local tasks | adopted | A warm spawn needs one allocation in place of three. | [details](decisions/0031-task-allocations.md) |
| 0032 | 2026-12-27 | One allocation for each task that is spawned on a worker | open | A spawn and join takes 3 allocations on Linux and 5 on macOS against 1 in Tokio, but the backend that embedded tasks lost. | [details](decisions/0031-task-allocations.md) |
| 0033 | 2026-12-27 | Storage types of verus-memory that the runtime does not use | open | They are kept until the prototype decides, because BoxQueue and Strong may fit it (stated afterwards, 2026-12-27). | [details](decisions/0033-unused-storage-types.md) |
| 0034 | 2026-12-26 | A mutex moves its value into the guard | replaced by 0035 | Moving cost four times as much at 1 KiB and made futures large. | [details](decisions/0035-mutex-storage.md) |
| 0035 | 2026-12-27 | A mutex keeps its value in a box | adopted | It is as fast as UnsafeCell on the lock paths and needs no unsafe code. | [details](decisions/0035-mutex-storage.md) |
| 0036 | 2026-12-26 | A bounded channel wakes one writer after another | adopted | Waking all writers took a median of 874 ms, the chain 67 ms. | [measurement](primitives.md#channel-contention) |
| 0037 | 2026-12-27 | Probe a channel of capacity one before waiting | adopted | It avoids sleep and wake cycles while the peer is active. | [measurement](primitives.md#capacity-one-retry-cost) |
| 0038 | 2026-12-27 | Longer probes, or none while older waiters exist | rejected | Both made channels with several producers slower or their tails longer. | [result](primitives.md#concrete-send-and-receive-futures) |
| 0039 | 2026-12-27 | Take value and permit of a RwLock together at the end of a drain | rejected | The mean changed by less than 1%, and cancellation became slower. | [measurement](primitives.md#combined-drain-reservation-experiment) |
| 0040 | 2026-12-27 | A RwLock writer checks access before it clones its waker | adopted | It won all 64 paired comparisons, by 3 to 5% of the mean. | [measurement](primitives.md#probe-before-preparing-a-writer-observer) |
| 0041 | 2026-12-27 | Move panic isolation of owned guards out of line | rejected | Mean times rose by 0.15 to 1.22%. | [measurement](primitives.md#rejected-out-of-line-panic-adapter) |
| 0042 | 2026-12-27 | OnceCell keeps the ready check in the outer future | adopted | The other forms made reads of a ready cell 24 to 430% slower. | [measurement](primitives.md#oncecell-cleanup-costs) |
| 0043 | 2026-12-27 | BufReader searches eight bytes at a time | adopted | A plain loop over bytes was slower than before for large records. | [measurement](buffered.md#in-memory-comparison) |
| 0044 | 2026-12-27 | JoinSet has a queue of completed children instead of a scan | adopted | A poll with 1,024 waiting children takes 8.4 ns in place of 9,564. | [measurement](join-set.md#comparison-with-scanning) |
| 0045 | 2026-12-26 | A bound on tasks for each worker | adopted | Accepted work stays limited, and a full worker returns the future. | [details](decisions/0045-bounded-admission.md) |
| 0046 | 2026-12-27 | Move the bound from the worker to a scope | open | A limit per worker does not separate clients. | [details](decisions/0045-bounded-admission.md) |
| 0047 | 2026-12-26 | Dropping a task handle cancels the task | adopted | No forgotten task keeps running and holds resources, and `detach` states the opposite explicitly, while Tokio detaches on drop (stated afterwards, 2026-12-27). | [design](design.md#task-protocol), [task core](task-core.md#interface), [guide](guide.md#dropping-a-handle-cancels-the-task), [plan](plan.md#comparison-with-tokio-and-smol) |
| 0048 | 2026-12-27 | One shared blocking pool that grows on demand | adopted | It needs no setup, and its limits follow Tokio and smol. | [details](decisions/0048-blocking-pool.md) |
| 0049 | 2026-12-27 | Separate blocking threads and queues for files and name resolution | adopted | With one shared thread, a general job that slept for 25 ms delayed a file call as long. | [details](decisions/0048-blocking-pool.md) |
| 0050 | 2026-12-27 | block_in_place | rejected | A started task cannot leave its worker, so its neighbours would still stall. | [reasons](runtime.md#why-there-is-no-block_in_place) |
| 0051 | 2026-12-26 | Share production steps with proofs as macros | replaced by 0052 | Each client matched exact tokens and repeated the contract. | [details](decisions/0052-verus-contracts.md) |
| 0052 | 2026-12-27 | Verus contracts on plain functions | adopted | A pilot kept proofs and controls, needed no dependency and survived harmless edits. | [details](decisions/0052-verus-contracts.md) |
| 0053 | 2026-12-27 | Commit the generated table of proof coverage | replaced by 0054 | Two groups regenerated it all the time, and it conflicted in almost every merge (stated afterwards, 2026-12-27). | [commit](https://github.com/mkusaka/ritsu/commit/5458156d) |
| 0054 | 2026-12-27 | Commit only the list of reviewed proof gaps | adopted | CI prints the table, and a new or closed gap still fails the check. | [coverage](proof-coverage.md) |
| 0055 | 2026-12-26 | Sequentially consistent proofs do not justify weaker atomics | adopted | They say nothing about visibility, so weaker orderings need iRC11 or Loom evidence. | [details](decisions/0055-sc-and-weak-proofs.md) |
| 0056 | 2026-12-27 | Derive all concurrency tests from one specification, ritsu-check | open | A tool that someone has to remember will be forgotten. | [design](checking.md), [first faults](checking.md#does-it-find-faults) |
| 0057 | 2026-12-26 | Own primitives on Linux in place of async-task, event-listener and similar crates | adopted | The core shall not depend on another runtime, and native parts can share code with proofs (partly inferred). | [policy](plan.md#dependency-and-verification-policy) |
| 0058 | 2026-12-27 | The HTTP client repeats a request at most once | adopted | Only an idempotent request on a reused connection that closed without a response byte is safe to repeat. | [client](../crates/ritsu-http/README.md#client) |
| 0059 | 2026-12-27 | No limit for an HTTP request body by default | replaced by 0060 | A handler that forgot the limit left memory open to a client (inferred). | [commit](https://github.com/mkusaka/ritsu/commit/275a0097) |
| 0060 | 2026-12-27 | A limit of 1 MiB for an HTTP request body by default | adopted | It is a safe default for handlers that never set one, and the value was a judgement without a measurement (stated afterwards, 2026-12-27). | [limits](../crates/ritsu-http/README.md#facing-untrusted-clients), [policy](plan.md#security-policy) |
| 0061 | 2026-12-27 | A supervisor gives up on a child only on request | adopted | Giving up stops all siblings, which is wrong for a child such as a periodic cleanup. | [supervision](futures.md#supervision) |
| 0062 | 2026-12-27 | AWS-LC as the default provider of TLS | adopted | It is the default of rustls, although it takes longer to build. | [providers](../crates/ritsu-tls/README.md) |
| 0063 | 2026-12-27 | Zero copy sends, busy polling, EPOLLEXCLUSIVE, arenas and others | rejected | Each has a cost or no use in the present design (stated afterwards, 2026-12-27). | [details](decisions/0063-rejected-optimizations.md) |
| 0064 | 2026-12-27 | Results of the architecture reviews | open | They shaped the task core, whose prototype has to confirm them. | [details](decisions/0064-architecture-review.md) |
| 0065 | 2026-12-27 | A lock-free run queue after the mutex version of the prototype | open | The mutex version comes first, as the reference for it. | [prototype](task-core.md#scheduler-first-version), [earlier attempts](decisions/0028-lock-free-queues.md) |
| 0066 | 2026-12-27 | One driver queue for the runtime instead of one for each worker | open | Tasks that move remove the main reason for separate queues, so both are prototyped. | [candidates](task-core.md#driver-two-candidates), [details](decisions/0010-io-queue-per-worker.md) |
| 0067 | 2026-12-27 | Time limits and unmetered futures are structs that store the operation once, and timeout_at accepts no deadline | adopted | A timeout of a 1 KiB future takes 1.1 in place of 2.1 KiB, so ritsu-ws no longer needs copies of both, while its own futures grow by at most 32 bytes. | [limits](../crates/ritsu/tests/limits.rs) |
| 0068 | 2026-12-27 | One checked read, io::read_some, for the protocol crates | adopted | Three crates repeated interrupted reads and refused impossible counts in their own loops. | [tests](../crates/ritsu/tests/transfer.rs) |
| 0069 | 2026-12-27 | On shutdown an aborted child gets its grace period once more, then it is left behind | replaced by 0070 | A child that blocks its worker made the shutdown endless, but with a grace period of 1 ms the same limit also left children behind that end properly on a slow machine. | [commit](https://github.com/mkusaka/ritsu/commit/cf81165c) |
| 0070 | 2026-12-27 | An aborted child has a limit of its own to end, 5 seconds by default | adopted | The grace period says how long a child may ignore a request, while this limit is only for one that blocks its thread, and Miri with a grace of 1 ms showed that they must differ. | [waits](runtime.md#waits-that-a-blocked-task-makes-endless), [supervision](futures.md#supervision) |
| 0071 | 2026-12-27 | CI refuses new near-verbatim copies of functions, from 10 lines and 95% similarity | adopted | It would have reported 1 pair in 400 commits, while copies found by reading scored only 83 to 89%, less than some unrelated functions, so it cannot replace a reader. | [check](../scripts/similar.py), [accepted pairs](../scripts/similar.txt) |
| 0072 | 2026-12-27 | One parser of HTTP/1.1 heads for ritsu-http and ritsu-ws, in the crate ritsu-http-proto | adopted | A comparison on the same bytes had found that only ritsu-ws upgraded targets such as `admin/x`, and one parser prevents such differences for 2.6% more bytes on Linux in a program with only WebSockets. | [details](decisions/0072-one-head-parser.md) |
| 0073 | 2026-12-27 | Own linearizability checker in place of porcupine-rs, stateright or lincheck | adopted | None of them knows a call that was dropped, a call that has to wait or an order among waiting calls. | [comparison](checking.md#the-checker) |
| 0074 | 2026-12-27 | Compile the sources of ritsu again in one package for each model, in place of a cfg flag with Loom as a dependency of ritsu | adopted | The published manifest names no checker, and one test binary holds all builds without RUSTFLAGS. | [selection](checking.md#how-production-code-takes-part) |
| 0075 | 2026-12-27 | Remove the retry that an overtaken wait in a channel forwards to an earlier one | adopted | A proof for any number of waits shows that no wake is lost without it, and the two tests that asserted it checked the mechanism and not a promise: with and without it a stuck receiver holds back one value, and the oldest wait is never asleep while a unit is free. It could wake a second sender early, which nobody could rely on. Contended channel, 100,000 messages, capacity 4, 32 senders and 32 receivers, with calls that do not wait in between: 296,411 to 286,653 polls and 149,388 to 140,242 wakes. In 18 loads at most 6 more of either. | [proof and model](checking.md#the-fault-that-is-none) |
| 0076 | 2026-12-27 | On macOS, waits with a visible deadline block in a kqueue and not in a condition variable | adopted | Timed waits of the standard library ended up to 160 ms late on macos-15 and those of kevent up to 7 ms, while a shutdown may be 100 ms late. | [waits and budget](driver.md#timed-waits-outside-of-the-driver) |
| 0077 | 2026-12-27 | One atomic word for a task, and the execution right as a value | open | Ownership of the future is then a linear value, which made a proof for any number of threads short, and every change is one operation without a retry. | [prototype](task-core-prototype.md#task-and-its-word) |
| 0078 | 2026-12-27 | A task without unsafe code, or with one unsafe operation | open | One operation costs nothing measurable in the server load, but 14 to 32% for a spawn and join, more than the 10% that were fixed before, and no unsafe code costs a second allocation. | [cost](task-core-report.md#unsafe-code) |
| 0079 | 2026-12-27 | Only SeqCst operations on the word of a task | open | The proof assumes sequential consistency, and weaker orderings have the same code on x86-64 and arm64 except for one load. | [count](task-core-prototype.md#memory-orderings) |
| 0080 | 2026-12-27 | A box for futures above 2,048 bytes | open | A forgotten waker then keeps at most about 2.1 KB, and the limit is a judgement without a time measurement. | [bytes](task-core-prototype.md#stale-wakers) |
| 0081 | 2026-12-27 | A short transfer of a TCP stream means that nothing is left | open | It saves a read before each sleep, but only under five conditions that exclude other descriptors. | [conditions](task-core-prototype.md#driver) |
| 0082 | 2026-12-27 | Functions that take a future by value store it once | adopted | An async function keeps the argument beside the pinned copy, so each level of nesting doubled a task, up to 6 times for select! and shield. | [details](decisions/0082-futures-stored-once.md) |
| 0083 | 2026-12-27 | All fields of an HTTP message in one buffer | adopted | Parsing allocates twice for any number of fields, and a request with 10 fields 5 times in place of 29. | [details](decisions/0083-header-storage.md) |
| 0084 | 2026-12-27 | An enum for known HTTP field names | rejected | Sorting 10 names into it took 94 ns, as long as all 8 lookups of a request without it. | [measurement](decisions/0083-header-storage.md) |
| 0085 | 2026-12-27 | compact_str for the target of an HTTP request | rejected | It saves one allocation and 11 ns for a target up to 24 bytes, which is too little for a dependency in a public field. | [storage](decisions/0083-header-storage.md) |
| 0086 | 2026-12-27 | A connection holds no input buffer while it waits, AsyncRead::read_append | adopted | Sockets read into memory of the thread and copy what arrived, so an idle connection takes 3.2 in place of 15.2 KB together with 0082, for one copy of at most 8 KiB. That memory is cleared after every read, which takes 86 ns for 8 KiB, so nothing of one client can reach another, also plain text of TLS and also after a wrong count, an error or a panic. | [counts](../perf/baseline/limits.csv), [tests](../crates/ritsu/src/io/append.rs) |
| 0087 | 2026-12-27 | The Date of a response is formatted once for each second and thread | adopted | A response formatted date, status line and connection field into 6 new strings, and none of them is needed. | [commit](https://github.com/mkusaka/ritsu/commit/1ea63c1b) |
| 0088 | 2026-12-27 | Debug hides Authorization, Proxy-Authorization, Cookie, Set-Cookie, marked names and queries, and shows the rest | adopted | That is close to other libraries: http hides only marked values, reqwest marks the credentials that it sets, actix-web hides the first three names and http-types nothing. A guess from suspicious names and a list of allowed names were dropped. | [rule](../crates/ritsu-http/README.md#credentials-in-logs) |
| 0089 | 2026-12-27 | One vectored write for the head and a body above 512 bytes of an HTTP response | adopted | Sockets and TLS take both at once, so a large body needs one call less and a body up to 8 KiB no copy. Streams without vectored writes get a copy up to 8 KiB as before. | [tests](../crates/ritsu-http/tests/server.rs) |
| 0090 | 2026-12-27 | WebSocket payloads are masked while they are copied, with extend over flat_map | adopted | For 16 KiB it takes 261 ns, a copy and a second pass 593, blocks of 16 bytes 471, blocks of 256 bytes 721, and zeroed memory first 387 (best of 300 rounds, macOS arm64). It needs no unsafe code, because the iterators have a known length. | [code](../crates/ritsu-ws/src/frame.rs) |
| 0091 | 2026-12-27 | An idle WebSocket keeps at most 1 KiB of input memory | adopted | Its own buffer of 16 KiB was most of the 19.4 KB of an idle connection, which takes 3.0 KB with AsyncRead::read_append. An echo still allocates once, for the message. | [limits](../perf/baseline/limits.csv) |
| 0092 | 2026-12-28 | Every worker looks at the others once in a millisecond | open | A task queued during a long poll told nobody, and two alternatives are compared with it: tell a sleeper about every task, which costs a wake each time, and let the owner tell later, which a stuck owner cannot do. | [options](task-core-prototype.md#who-helps-a-long-poll) |
| 0093 | 2026-12-28 | The bytes of a head line before CR or LF are copied in bulk, found with blocks of 8 comparisons | adopted | Parsing the head of a browser takes 859 in place of 1,374 ns and a whole request in memory about 1.68 in place of 2.18 µs, and Verus checks the loop. A search with 64-bit words took 801 ns but needs bit arguments in the proof, blocks of 16 bytes 937, and memchr would be a new dependency. A head with one field gains 3%. | [code](../crates/ritsu-http-proto/src/plain.rs), [proof](http-framing.md) |
| 0094 | 2026-12-28 | One event queue for each worker in the prototype, with tasks that move | rejected | It needs rules for the events of a stuck worker, and p99 beside a blocked worker is 1,167 µs against 73 with one queue for the runtime. | [numbers](task-core-prototype.md#driver-a-is-dropped) |
| 0095 | 2026-12-28 | Wake a sleeper for every task that is queued during a turn | rejected | A waiting task is served after 28 µs in place of 1.06 ms at p99, but a spawn takes 640 ns in place of 247. | [options](task-core-prototype.md#who-helps-a-long-poll) |
| 0096 | 2026-12-28 | Call a sleeper only for work that is left after one more turn | rejected | It changed nothing with one event queue for the runtime. | [options](task-core-prototype.md#who-helps-a-long-poll) |
| 0097 | 2026-12-28 | The worker that leaves the event queue wakes nobody to wait there | open | CPU at 5,000 requests/s is 11 to 13% above the present core in place of 19 to 23%, and a socket in this gap waits 0.5 ms at p99. | [report](task-core-report.md) |
| 0098 | 2026-12-28 | A surviving mutation fails the night job unless a list gives a reason for it | adopted | A job that is always red says nothing, and a reason shows whether a test is missing. | [mutations](checking.md#mutations-on-a-push) |
| 0099 | 2026-12-28 | ritsu-ws upgrades only requests for a path or for a URI of the host in `Host` | adopted | It used to upgrade `*`, `admin/x` and URIs of other hosts, which a check of the first characters of the path does not see, so a request that worked before may now get 400. | [README](../crates/ritsu-ws/README.md#handshake), [details](decisions/0072-one-head-parser.md) |
| 0100 | 2026-12-28 | A server sees the path as it was sent, without percent decoding and without removal of dot segments or doubled slashes | adopted | Proxies and file systems differ in what they treat as equal, so a guess here could hide a path from a check, and `path()` removes only scheme, host and query. | [README](../crates/ritsu-http/README.md#paths) |
| 0101 | 2026-12-28 | A slot for the latest wake in the prototype, which others can steal | rejected | It gained nothing in the server load and raised p99 with 64 busy connections by 3 to 10%. | [report](task-core-report.md#decisions-for-you) |
| 0102 | 2026-12-28 | Rights to the cells of a task are values, with three unsafe places in the prototype | adopted | Three unsafe places in place of 14, the proof reads the production text, and it passed the limits of 3% and 10%: server load within 1.6%, spawn and join 0.98 and 0.96 of plain cells. | [results](task-core-prototype.md#results) |
| 0103 | 2026-12-28 | A right to a cell of a task holds the guard of a mutex | rejected | One unsafe place, but spawn and join costs 3 and 15% more, over the limit of 10% in one of two runs. | [results](task-core-prototype.md#results) |
| 0104 | 2026-12-28 | A thief in the prototype takes half of a queue without a limit | open | p99 with 1,000 connections is 5% lower with 64 bytes and 3% higher with 16 KiB than with a limit of 32, so the rule fixed before is not met, and hosts disagree. | [results](task-core-prototype.md#results) |
| 0105 | 2026-12-28 | Other sizes for one wait for events in the prototype, 32 and 1,024 in place of 128 | rejected | A wait returns 6 to 9 events, so the size changed nothing. | [cause](task-core-prototype.md#why-the-p99-with-1000-connections-was-high) |
| 0106 | 2026-12-28 | One sleeper in the prototype watches the others until it finds work | open | The wakes to watch fell from 0.18 to 0.001 for each reply at 5,000 requests/s, but the CPU is still 7 and 16% above the present core. | [results](task-core-prototype.md#results) |
| 0107 | 2026-12-28 | A busy worker in the prototype evens out its queue with a longer one | adopted | p99 with 1,000 connections is 5 and 10% lower, over the 3% that the rule asked for. | [results](task-core-prototype.md#results) |
| 0108 | 2026-12-28 | Local tasks in the prototype have a queue without a lock | adopted | Only their worker touches them. Spawn and join is still 58 and 30% above the present core, from 66 and 39% before. | [results](task-core-prototype.md#results) |
| 0109 | 2026-12-28 | Counts and simulation for 4 to 64 workers in place of a measurement of time with eight or more | adopted | No idle machine with that many cores is available, so speed with more than two workers stays unverified. Access to one with eight or more cores would change this. | [conditions](task-core-report.md#conditions-before-the-core-is-replaced) |
| 0110 | 2026-12-28 | A timerfd for the one event queue of the prototype, and no epoll_pwait2 | adopted | Any thread can set an earlier time without waking the one that waits, which a timeout cannot do. | [timers](task-core-prototype.md#timers) |
| 0111 | 2026-12-28 | `close_write` on the stdin of a child closes the descriptor | adopted | Generic code over AsyncWrite expects that the reader sees the end, and it got Unsupported, while later writes now fail with BrokenPipe as after a drop. | [code](../crates/ritsu/src/process.rs) |
| 0112 | 2026-12-28 | The sleep rules of the prototype are functions that take the place of their worker as a value | open | Steps in a wrong order then do not verify, and the older transcript had differed from the code in two places without notice. | [state of the proof](task-core-prototype.md#a-fault-in-the-first-version) |
| 0113 | 2026-12-28 | The ring driver asks for its operations at setup and needs Linux 5.6 | adopted | On 5.1 to 5.5 the setup succeeded and every read and write then failed with EINVAL, without a fallback. | [kernel version](uring.md#kernel-version) |
| 0114 | 2026-12-28 | Policy::Auto uses threads if a ring is refused with ENOMEM | adopted | Until Linux 5.11 that is the memlock limit of the user, which threads do not need, and with too little memory starting threads reports it as well. | [policies](files.md) |
| 0115 | 2026-12-28 | A call in the prototype marks a sleeper as searching before it takes its bit | adopted | In the other order a worker could count as searching while it slept, and then nobody was called any more. | [fault](task-core-prototype.md#a-call-that-muted-all-later-ones) |
| 0116 | 2026-12-28 | Simulated orders that hold up one thread for long, as an option | adopted | They find a fault at seed 35 that 150 seeds of the other orders had missed. | [simulation](checking.md#a-whole-scheduler-from-one-seed) |
| 0117 | 2026-12-28 | Only plain reads and writes of TCP in the prototype treat a short transfer as the end of what is there | adopted | A read of a Unix stream stops at a passed descriptor and an operation of a user can leave anything behind, and no event follows for the rest. | [sockets](task-core-prototype.md#sockets-and-operations-of-a-user) |
| 0118 | 2026-12-28 | TlsStream has the poll traits itself, on the same functions as its async methods | adopted | hyper needs PollRead and PollWrite, and an adapter that stores a boxed future for each read would allocate each time a read waits. | [code](../crates/ritsu-tls/src/stream/poll.rs), [tests](../crates/ritsu-tls/tests/poll.rs) |

## Sources that disagree

Nobody has resolved these. Both sides say so. Remove a row once the pages agree.

| Topic | One source | Another source |
| --- | --- | --- |
| Mutex with 8 bytes, boxed against moved | [in-place](in-place.md#local-timing): the box is faster | [primitives](primitives.md#mutex-value-storage): no difference. Hosts and prototypes differ |
| Ring against blocking threads at depth 32 | [Run at aa9fae14](files.md#fresh-and-pooled-reads-at-depth): the ring is faster with fresh buffers | [Run at d80c1787](files.md#repeat-on-d80c1787): blocking threads are faster |

## No reason recorded

None of these is in the available logs. Remove a line once the reason is known.

- 0003: why a thief takes the newest job.
- 0008: which numbers spoke against priority in the first tick.
- 0009: why there is no shared run queue.
- 0025: whether sockets on io_uring were considered.
- 0048: why 32 threads for files and 8 for name resolution.
