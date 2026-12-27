# Worker placement and admission

```rust
use ritsu::{LocalExecutor, Runtime};

let runtime = Runtime::new(2, 64).unwrap();
let mut children = runtime.group();
children.spawn(async { 21 }).unwrap();
children.spawn(async { 34 }).unwrap();
let results = LocalExecutor::new().run_until(children.join_all());
assert_eq!(results, [Ok(21), Ok(34)]);
runtime.shutdown();
```

Each OS thread drives one FIFO local executor. Runtime::new fixes ownership
at admission. [Configuration](#configuration) lists the other options. With either policy, a job claimed by a local executor stays
there through destruction. The runtime leaves CPU affinity to the OS. Cross-thread submission requires a Send + 'static future and output.
Use a standalone LocalExecutor for non-Send work.

## Configuration

```rust
use ritsu::{runtime::Spawner, Runtime};

let runtime = Runtime::builder()
    .workers(2)
    .capacity(64)
    .work_stealing(true)
    .thread_name("app")
    .build()
    .unwrap();
let answer = runtime.block_on(async {
    let parent = Spawner::current().unwrap().spawn(async {
        let child = Spawner::current().unwrap().spawn(async { 40 });
        child.unwrap().await.unwrap() + 2
    });
    parent.unwrap().await.unwrap()
});
assert_eq!(answer, 42);
```

| Option | Default |
| --- | --- |
| workers | available_parallelism, or 1 if unknown |
| capacity | 1024 outstanding tasks per worker |
| work_stealing | off |
| thread_name | "ritsu", followed by the worker index |
| max_embedded_size | 2048 bytes, used only by the embedded backend. Provisional |
| experimental_backend | Mutex, the backend of Runtime::new |
| io_driver | Each worker waits for its own sockets on Linux and macOS, see [worker-driven readiness](driver.md). `IoDriver::ReactorThread` selects one thread for the process |

Runtime::new(workers, capacity) and Runtime::with_work_stealing are
shorthands. The other worker implementations are variants of
ExperimentalBackend. They can change or disappear, and the sections below
describe them. [Linux measurements](defaults.md) compared the defaults with
the candidates and support no change yet.
work_stealing(false) also works with them. It pins every task at admission.

block_on drives its future on the calling thread with a new LocalExecutor.
The future needs no Send bound, uses no worker and takes no capacity. Calling
it on a worker of the same runtime panics, because that worker might own the
awaited task. Blocking on another runtime is allowed and stalls the worker.

Spawner::current finds the runtime of the running task through a thread
local. It also works in task destructors and inside block_on. It returns
NoRuntime on other threads, including blocking pool threads.

## Admission and wakeups

- Runtime::spawn or a cloned Spawner starts at a rotating worker and tries each
  shard once. Spawner::spawn_on targets one worker. A failed submission returns
  a SpawnError. Its kind is Full, Closed or InvalidWorker, and into_inner gives
  back the future, which has never been polled. A Full or invalid submission
  is rejected before allocating. A submission racing shutdown can allocate
  first and still returns the future.
- spawn_wait on Spawner, Runtime, TaskGroup and JoinSet waits for capacity
  on any worker. See [Waiting for capacity](#waiting-for-capacity).
- Each accepted task reserves a slot from enqueue through payload destruction,
  including time waiting for a notification. Completed results retained by
  callers are outside the bound. Dropping or aborting a handle requests cleanup
  and does not synchronously restore capacity.
- The inbox mutex serializes admission, waiter registration and closure. A
  worker admits at most one job per root poll. It re-notifies the root if the
  inbox still contains work. The executor also services a local runnable.
  Existing tasks wake through the executor queue even when all slots are full.
- Polling a child, waking a waiter and dropping a discarded queue happen outside
  the inbox lock. The relaxed cursor chooses a starting index only. Publication
  uses the shared worker and result control lock.

### Waiting for capacity

```rust
use ritsu::{LocalExecutor, Runtime};

let runtime = Runtime::new(2, 1).unwrap();
let sum = LocalExecutor::new().run_until(async {
    let mut children = runtime.join_set();
    for i in 0..8 {
        children.spawn_wait(async move { i }).await.unwrap();
    }
    let mut sum = 0;
    while let Some((_, value)) = children.join_next().await {
        sum += value.unwrap();
    }
    sum
});
assert_eq!(sum, 28);
```

- The only error is Closed, and it returns the future. Dropping the wait
  drops the future unpolled. Nothing was submitted in either case.
- One queue per runtime holds the waiters. Each released slot wakes the
  oldest waiter still asleep. A woken waiter that fails keeps its place, and
  one that is dropped passes the wakeup on. Shutdown wakes everybody.
- A wakeup is not a reservation. Another submission, including the first
  attempt of a new waiter, can take the slot. Waiting time is unbounded while
  others keep submitting.
- spawn_on_wait and spawn_preferred_wait on Spawner wait for one worker, in a
  separate queue per worker. A released slot is offered to the oldest waiter
  of that worker and to the oldest one of spawn_wait. The first to submit
  takes it, and the other keeps its place. A slot elsewhere wakes neither
  form. An unknown index fails at once with InvalidWorker.
- A task occupies its own slot while it waits. If every running task waits
  for capacity, nothing can release any. For the forms bound to one worker
  this takes only the tasks on that worker.
- Dropping a RemoteTask cancels its task, so spawning and awaiting does not
  protect a critical section as it does in Tokio. Spawner::shield runs a
  section that continues if its caller is dropped. It costs a task and waits
  for capacity under the same rule. RemoteTask::detach_on_drop is the same for
  a task that was already admitted.
- outstanding_tasks on Runtime and Spawner counts the tasks that hold a slot,
  and outstanding_on those of one worker. The counts reuse the admission state,
  so they cost nothing until called. They are estimates while tasks move.

A release publishes its slot, fences and checks for waiters. A waiter
registers, fences and scans. The [Loom model](../crates/ritsu/loom/tests/vacancy.rs)
compiles the same queue and checks this handshake, a departing waiter, a
barging waiter and closure. A successful steal on the mutex backends also
notifies, because a scan can find both inboxes full while a slot moves
between them. On the atomic backends a thief briefly claims a destination
seat, and returning that seat notifies as well. When nobody waits, a release
costs one sequentially consistent fence and two loads. The fence covers both
queues, which has its own Loom model. That cost has not been
measured.

## Optional work stealing

```rust
use ritsu::{LocalExecutor, Runtime};

let rt = Runtime::with_work_stealing(2, 64).unwrap();
let s = rt.spawner();
let fixed = s.spawn_on(0, async { 2 }).unwrap();
let movable = s.spawn_preferred(0, async { 3 }).unwrap();
let sum = LocalExecutor::new().run_until(async {
    fixed.await.unwrap() + movable.await.unwrap()
});
assert_eq!(sum, 5);
```

- With stealing enabled, spawn and group children may be stolen.
  spawn_preferred admits only at the named worker and allows the same
  stealing policy. With Runtime::new it behaves like spawn_on. The latter
  always pins a task to its selected worker.
- A worker with an empty inbox and spare capacity checks advertised victims. It takes the newest movable inbox entry, skipping pinned jobs.
  Claiming a job for a local executor ends its eligibility even before
  its first poll. A steal locks both shards in ascending index order,
  checks closure and capacity, then transfers the reservation along with
  the job. Cancellation travels with the job.
- Workers register a waiter before scanning. Publishers notify peers
  after releasing the admission lock. A successful claim schedules a
  rescan so a coalesced wake cannot strand available work. Releasing a
  full worker's slot also wakes that worker. [Targeted notification](fanout.md) recruits at most one peer per movable submission. The indexed admission deque skips pinned entries in constant time. Evaluate contention before enabling this policy.

### Skew probe

```sh
taskset -c 0-2 cargo run --release --locked -p ritsu --example steal
```

Two runtimes of two workers each share the affinity mask with the coordinator.
One runtime at a time receives 256 CPU jobs via spawn_preferred at worker 0.
Each job performs 8,192 arithmetic iterations in one poll. Each interval
covers submission through ordered joining and checksum accumulation. A
discarded warmup pair precedes ten pairs with alternating execution order.
Checksums must match. This intentionally skewed case does not predict
balanced, many-core or I/O workload performance. One shared Linux host
(AMD EPYC 9V74, rustc 1.101.0) produced the following samples.

```csv
sample,fixed_ns,stealing_ns
1,5008696,1922066
2,5046753,1843297
3,4941655,1985361
4,5141146,1847904
5,5023729,1959172
6,4977199,1842386
7,4952030,1985672
8,5022857,1864479
9,5097099,1961416
10,5052672,1855646
```

## Cancellation and shutdown

Dropping a RemoteTask cancels it. Call detach to keep the task running
without an observer. The worker then discards its output or panic payload in
isolation. An abort handle split off earlier can still cancel it, as can
shutdown.

Dropping RemoteTask or calling abort disarms the worker registration. A poll
already underway may complete. With unwinding enabled, a panic in a submitted
future's poll or pinned destructor resolves the join with a
[JoinError](#join-errors) carrying the panic payload. The
separate allocation path uses PinnedDrop for unpolled jobs. Both layouts
use Pin::set to replace the payload with None even if destruction unwinds.
Capacity is returned before publication. The worker isolates the parent
notification and any displaced or withdrawn output drop, each outside
scheduler and result locks. A throwing parent waker can still leave the
parent asleep. Its result remains observable by polling the handle again.

Dropping an unconsumed RemoteTask, TaskGroup or JoinSet also isolates
each abandoned result and each displaced parent registration outside the
result lock. This prevents independent destructor panics from unwinding
through the rest of the collection. A result returned to the caller
passes entirely into caller ownership.

These guards cover separate unwinds in runtime-owned operations. A caught
panic payload belongs to the join result. If nobody observes that result,
dropping the payload runs inside another guard. If that drop unwinds,
the worker intentionally forgets non-string secondary payloads to avoid recursive
destruction. Drops of returned results, process abort, overlapping panics during
unwinding and blocking destructors remain outside the guarantee. The
atomic transfer proof checks the shared result selection for either outcome
of destruction through cancellation and withdrawal. It assumes Rust's
unwind and replacement semantics and does not verify arbitrary destructors.

### Join errors

```rust
use ritsu::{LocalExecutor, Runtime};

let runtime = Runtime::new(1, 4).unwrap();
let task = runtime.spawn(async { panic!("lost") }).unwrap();
let error = LocalExecutor::new().run_until(task).unwrap_err();
assert!(error.is_panic());
assert_eq!(error.into_panic().downcast_ref(), Some(&"lost"));
```

RemoteTask, JoinSet and TaskGroup return a JoinError. is_cancelled covers
abort, withdrawal and shutdown. is_panic covers an unwinding poll and an
unwinding future destructor. When both unwind, the poll is reported and the
second payload is dropped under isolation. A destructor failure replaces a
value or a cancellation. into_panic and try_into_panic return the payload,
for example to pass to std::panic::resume_unwind. The error is Send and Sync,
and allocates only for a panic. The future is destroyed and its capacity
returned before any of these results become visible. After an observer takes
an error, its payload destructor runs wherever that observer drops it.

A local Task differs. LocalExecutor does not catch child panics. They
propagate out of tick or run_until on the owner thread, and the join handle
then reports Cancelled.

TaskGroup owns children with a common result type. Its borrowed join_next
always waits for the oldest uncollected child. Dropping that wait releases
the parent registration without consuming the child, even if publication
raced withdrawal. Use JoinSet for completion order. Use abort_all followed
by join_all to wait for cleanup in submission order. Dropping the group
or the consuming join_all future cancels outstanding children. Each
nonempty ordered join charges the ambient budget before accessing the
result. This is an owned scope and does not permit borrowing stack data.

The [worker counter client](../crates/verus-async/proofs/stealing.rs)
uses the real admission and return operations. It accounts for delayed
returns before admitting a job, and proves that draining the thief's
credits leaves the source's outstanding returns unchanged. It assumes
the locked snapshot, a complete drained batch, and that a transferred
queued job owns a live credit distinct from every pending return.

The [group proof](../crates/verus-async/proofs/group.rs) can verify the
real handle removal because the queue uses the same FIFO operation as a
completion queue. Ghost identities pair each handle with a job, including
results whose reservations may have already been released. The proof
filters out completed releases, splits the oldest handle from the remaining
cancellation requests and accounts for both workers. It assumes unique
identities, faithful job membership and eventual worker cleanup. Removing a
handle by itself does not synchronously release a worker reservation.

The [Verus completion queue harness](../crates/verus-async/proofs/completion_queue.rs)
also checks JoinSet service with a quota and interleaved arrivals.
Each published occurrence has finitely many older probes. A probe that
does not complete installs one callback. Assuming the child finishes,
the same key returns at the tail and can retrieve the physical output
permission exactly once. This argument assumes a continuing parent
with a positive replenished quota. The abstract callback and queue steps
do not verify the arena or arbitrary user code.

The harness checks slot publication before and
after borrowed wait withdrawal. It composes FIFO removal with budget
charges for arbitrary finite sequences, assuming eventual resolution and
service of each repoll. Rust async lowering and the worker service
assumption remain trusted. The [ordered collection benchmark](../perf/task-group.csv)
uses the same LocalExecutor parent and checkpoint per child for all four
variants. For 1,024 completed children, the median of twelve warm runs
was 70.1 µs for TaskGroup, 66.0 µs for raw remote handles, 47.3 µs for
Tokio handles and 23.5 µs for smol handles. Each allocated one result
vector. These figures exclude submission, execution and cancellation.

Shutdown closes each inbox, requests worker exit and joins threads. A worker
invoking shutdown on its own runtime skips its own join and exits after it
returns control. External spawners cannot revive a closed runtime. Shutdown
cannot interrupt a blocking poll. Avoid circular waits and keep runtime
ownership outside its tasks.

### Shutdown with a deadline

```rust
use ritsu::{LocalExecutor, Runtime};
use std::time::Duration;

let runtime = Runtime::new(2, 64).unwrap();
let task = runtime.spawn(async { 42 }).unwrap();
let (grace, limit) = (Duration::from_secs(10), Duration::from_secs(1));
if let Err(error) = runtime.shutdown_graceful(grace, limit) {
    eprintln!("{error}"); // still running after shutdown: worker 1
}
assert_eq!(LocalExecutor::new().run_until(task), Ok(42));
```

| Call | Accepted tasks | Waits for workers |
| --- | --- | --- |
| shutdown, or dropping the runtime | Cancelled | Without limit |
| shutdown_timeout(limit) | Cancelled | At most limit |
| shutdown_background() | Cancelled | No |
| shutdown_graceful(grace, limit) | Run for at most grace, then cancelled | At most limit after that |

All of them close admission first and block the calling thread, except
shutdown_background. A limit too large for the clock means no limit.

A worker inside a poll or destructor cannot be interrupted. If it is still
there at the deadline, the call detaches its thread and returns a
ShutdownTimeout. Its workers() lists each such worker by index. With the
`diagnostics` feature, task_name() gives the innermost future on that worker
wrapped in diagnostics::instrument, or None.

An abandoned worker still owns every task assigned to it, started or not:

- When the blocking call returns, the worker starts no other poll. It drops its
  tasks on its own thread, resolves their handles and exits. The blocked task
  itself can still finish with a value if that poll returns Ready.
- Until then the payloads stay alive and the handles stay pending. Nothing
  resolves a handle early, because a join result promises that the future is
  gone. Race the handle with a timeout if the wait must end. Dropping a handle
  does not block.
- If the process exits first, those destructors never run.

Tasks on workers that stopped in time are destroyed before the call returns.

A graceful shutdown closes admission for tasks as well, so a running task
cannot start a child. It gets the future back in a Closed error. Every
submission accepted before the closure runs, including one racing it, and may
still be stolen. The wait ends when no task holds capacity. On the mutex and
ticket backends that check locks all inboxes at once, so a steal cannot hide a
task. On the atomic backends it claims every seat, so a late submission finds
none. Neither adds a fence to a submission. Waiting reuses the
[capacity queue](#waiting-for-capacity). Calling this on a worker of the same
runtime panics, because its own task would never finish.

The bound has two exceptions. Wakers of tasks parked in spawn_wait run on the
calling thread. A worker that has left its loop is joined, and a thread-local
destructor of user code can block there.

#### Waits that a blocked task makes endless

A program must also reach the bounded call. A task that blocks its worker cannot
be destroyed, so everything that waits for its destruction needs a limit of its
own:

| Wait | Bounded by |
| --- | --- |
| Runtime::shutdown and dropping a runtime | Nothing, by design. Use shutdown_timeout or shutdown_graceful |
| An aborted RemoteTask, TaskGroup::join_all, join_next after abort_all, WaitGroup::wait | The caller, with io::timeout. Dropping the wait or the group leaves the task behind |
| Supervisor and supervise_abortable with ChildSpec::grace | Twice the grace period on shutdown. A group restart waits, so that runs do not overlap. Without a grace period nothing |
| ritsu_http::serve | ServeConfig::grace plus cleanup, if it is not polled on the blocked worker |
| WebSocket close | Config::close_timeout |
| blocking::Pool::shutdown and drain | The caller for drain. Shutdown joins threads without limit |
| The shared blocking pool | Nobody waits for it. Its threads end with the process |
| HyperExecutor | Dropping it does not wait |

User code that runs on the waiting thread itself, such as a waker or a
destructor, is outside of every limit.

Tokio differs in these points:

- shutdown_timeout returns nothing. Ritsu reports the workers left behind.
- In Tokio another worker can drop the tasks of a blocked one. Here only the
  owner may destroy a started task, so its neighbours wait for it.
- Tokio panics when a runtime is dropped in an async context. Here it blocks
  that worker. Use shutdown_background there in both.
- Tokio has no graceful form. Its users combine a TaskTracker and a
  CancellationToken from tokio-util.

## Shared blocking pool

```rust
use ritsu::{blocking, Runtime};

let runtime = Runtime::new(2, 64).unwrap();
let sum = runtime.block_on(blocking::spawn(|| (1..=1000u64).sum::<u64>()));
assert_eq!(sum.unwrap(), 500500);
```

blocking::spawn runs a closure on a pool that belongs to the process. It works
on every executor and starts no thread before its first use.

| Property | Value |
| --- | --- |
| Threads | Started when the waiting jobs outnumber idle threads, up to 512. set_max_threads changes the limit |
| Idle exit | After 10 seconds without work |
| Queue | 1024 jobs. Later submitters wait in arrival order |
| Failure to start a thread | Ignored while another thread exists. Otherwise the call returns JobError::NoThread |
| Panic | JobError::Panicked with the payload |

These limits follow Tokio and smol and have not been tuned here.

- The closure is submitted when the future is polled, not when it is created.
  Dropping the future before the job has a place in the queue drops the closure
  unrun. Later the closure runs to its end and the pool discards the result.
- The threads are detached. When main returns, the process ends without waiting
  for a running closure, and queued ones never start. Await the results that
  matter, or use a private blocking::Pool, which can drain.
- Shutting down a runtime does not wait for this pool. A task waiting for a
  result is cancelled at once. Its closure continues.
- FileSystem::shared has two separate pools. Files have up to 32 threads and
  256 queued jobs. Name resolution, including Stream::connect_host with this
  service, has up to 8 threads and 64 queued jobs. Each pool starts workers on
  demand and retires idle workers after 10 seconds. Neither borrows workers or
  queue places from general closures. The three default ceilings sum to 552
  threads. set_max_threads changes only the general limit.
- Isolation covers queue space and worker capacity. Operating system limits
  and clients within one class remain shared. Use a private FileSystem for a
  separate fixed budget and explicit shutdown.

| | Ritsu | Tokio spawn_blocking | smol blocking |
| --- | --- | --- | --- |
| Owner | Process | Runtime | Process |
| Queue | Bounded, submitters wait | Unbounded | Unbounded |
| Starts | On the first poll | At the call | At the call |
| Thread limit | 512 | 512 | 500 |
| Idle exit | 10 s | 10 s | 500 ms |
| New thread | When waiting jobs outnumber idle threads | When no thread is idle | When waiting jobs exceed five times the idle threads |
| Exit | Does not wait | Dropping the runtime waits for running closures | Does not wait |
| No thread can start | Error | Panic | The job stays queued |
| Panic | Error | Error | Resumes in the caller |

### Why there is no block_in_place

Tokio's block_in_place lets a task block its own thread. The scheduler state of
that worker first moves to another thread, which keeps polling the other tasks.
Ritsu cannot offer this, because a started task never leaves its thread:

- The tasks next to the blocking one are started. Continuing them elsewhere
  would move them, which breaks the affinity that spawn_on promises and that
  destruction on the owner thread relies on.
- The executor is a value on the stack of its thread, borrowed by the poll that
  wants to block. LocalExecutor also holds non-Send tasks and Rc state. Wake
  routes and abort paths store the owner's Thread and unpark that thread only.
- Moving only the tasks that have not started is possible, but adds nothing.
  With work stealing, idle workers already take movable ones from a blocked
  worker. Pinned and started tasks would still stall, so the name would promise
  more than it does.

A version that merely called the closure would hide the stall. Changing this
means letting started tasks migrate, with new wake routes and new proofs.

Use one of these instead:

- blocking::spawn for most calls. The closure must own its data. Move a value in
  and return it with the result where block_in_place would have borrowed it.
- blocking::Pool or a dedicated thread with a channel for long or frequent
  work.
- A second Runtime for tasks that block between awaits. They stall only each
  other there. Await their handles from the first runtime.
- Runtime::block_on for the outermost future. It runs on the calling thread and
  owns no worker, so blocking there stalls no spawned task.

```rust
use ritsu::{blocking, Runtime};

let runtime = Runtime::new(1, 4).unwrap();
let task = runtime.spawn(async {
    let mut rows = vec![3, 1, 2];
    // Lend the vector to the pool and take it back.
    rows = blocking::spawn(move || {
        rows.sort();
        rows
    })
    .await
    .unwrap();
    rows
});
assert_eq!(runtime.block_on(task.unwrap()).unwrap(), [1, 2, 3]);
```

## Evidence and limits

Run `cargo nextest run -p ritsu --test runtime` for admission, cross-thread
notification, owner-thread destruction, cancellation, group and shutdown
tests. These are executable checks. The complete worker protocol, OS
scheduling, destructor behavior and progress remain outside the current
mechanized proofs. The baseline uses mutexes and per-job allocations.

## Local storage and cleanup

The [recycler](recycler.md) accepts consumed handles with exclusive signal
and join ownership. Cached entries contain no user payloads. Remote jobs
already carry a result channel. Worker admission pins their original job box
without creating a second join handle. An observer that detaches or drops a
local task relinquishes its registered waker immediately. This matters when
the waker owns a resource needed by the pending child. Explicit abort leaves
the handle joinable.

See the [reservation model](stealing.md) and [bounded race checks](../crates/ritsu/loom/README.md)
for the exact coverage of transfer and shutdown.

## Ticket workers

[Ticket workers with work stealing](ticket-pool.md) combine the existing
bounded inbox transfer with private, sharded ticket queues. Use
`ExperimentalBackend::Ticket` on targets with 64-bit atomics.

## Shared remote ownership

Each remote admission allocates a pinned job and one [control block](../crates/ritsu/src/runtime/reply.rs)
for both cancellation and result delivery. Both worker backends use this
path. The job arms its worker waker before polling. Abort disarms it under
the same mutex used for completion. The payload is destroyed and the physical
reservation released before publishing the result, even on shutdown before
first poll. Withdrawal disarms the worker and takes any pending registration
or completed value. All wake callbacks, displaced wakers and rejected values
run or drop after unlocking. A weak abort handle does not keep the job or
its output alive, but can retain the control allocation sized for the output
until the last weak reference drops. Consider boxing very large return types.

Run the release perf binary remote with a single ticket worker stalled at a
barrier. Enqueue 256 ready futures and then split one cancellation handle per
job. The worker cannot install any of them during measurement. The program
releases the barrier and validates every result. On shared Linux x86_64
EPYC 9V74 with stable 1.101.0, excluding the first of eleven rounds,
[before](../perf/remote-before.csv) and [after](../perf/remote.csv) gave:

| Phase | Allocations per job | Bytes per job | Median batch time in microseconds |
| --- | --- | --- | --- |
| Submit | 3 to 2 | 184 to 128 | 20.18 to 14.55 |
| Split abort | 1 to 0 | 40 to 0 | 4.97 to 0.98 |

These counts exclude worker installation, result consumption, user allocations
and initial inbox growth. They do not imply one allocation per remote task.
Reproducing the allocator assertions requires a standalone release process.

## Returning admission capacity

Each accepted job owns one reservation. Dropping it publishes one credit
with a release RMW. Ordinary completion therefore avoids acquiring the
inbox lock. The recorded count includes uncollected credits. Under the
inbox lock, the next admission exchanges those credits for zero and
subtracts the batch before testing for Full. A destination collects
before a steal. A source can defer collection because the stolen entry
is still queued and cannot have published its own return.

An idle thief at recorded capacity arms a rescan with an AcqRel swap
before checking for credits. Publication also swaps this flag. If the
publisher wins, the thief acquires the pending increment. Otherwise the
publisher takes the registered waiter under the inbox lock and wakes it
after unlocking, unless another scan already found space. The ticket
driver handles saturation of physical slots separately through its drain
rescan. Paired inbox locks still serialize ownership transfer. This
optimization removes a lock acquisition from the common release path.

The [return proof](../crates/ritsu/proofs/returns.rs) checks the shared
subtraction body and source versus destination credit accounting under
a delayed batch. The [Loom model](../crates/ritsu/loom/tests/remote.rs)
runs the atomic publication and collection code, including the saturation
race and two returns racing admission. It assumes a notified scan will be
serviced. The unit test holds the inbox lock through ordinary return.
General weak-memory refinement and eventual scheduling remain open.

Run the release perf binary retirement. With 128 active jobs, 4,096
rejected submissions allocated zero times before and after. The benchmark
then joins 128 batches of 128 ready jobs on one ticket worker. The
[first](../perf/retirement-before.csv) and [second](../perf/retirement.csv)
uncontrolled processes differed substantially. Repeated runs also produced
the opposite ordering. In [six alternating pairs](../perf/retirement-comparison.csv)
under taskset -c 1,2, the median of process medians excluding warmup was
10.27 ms before and 10.06 ms after. The ranges overlap. This shared
Linux host does not establish a speedup.

## Inline remote tasks

On targets with 64-bit atomics, ExperimentalBackend::Inline uses ticket
workers with the same placement and backpressure policy. One Arc owns the
future, join slot, cancellation state and output storage. The inbox moves
the sole runner and admission credit together. A RemoteTask can access
only the disjoint control field. A weak AbortHandle can keep the allocation
reserved after all fields are destroyed. Consider separate storage for
large futures with long-lived abort handles.

The only unsafe operation in [the runner](../crates/ritsu/src/runtime/reply/inline.rs)
pins the worker-private Option inside the Arc. The Arc is allocated before
the first projection. No method exposes the concrete Arc, unwraps it, or
moves the payload. A private try_lock excludes overlapping access to a
Send-only future. Its guard is unreachable from cancellation and receipt
callbacks. Poll projects with as_pin_mut and terminal cleanup uses Pin::set
to drop in place before returning capacity. A caught poll or payload drop
panic is reported as a JoinError. No scheduler or reply lock spans user polling
or payload destruction.

The release remote binary samples admission of 256 ready jobs behind
a barrier, using preallocated result and handle vectors. Median per task
over ten post-warmup rounds on Linux x86-64, AMD EPYC 9V74, rustc 1.101.0
from [raw measurements](../perf/remote-inline.csv) was 2 allocations,
112 bytes and 62.34 ns for separate storage and 1 allocation, 104 bytes
and 49.84 ns for inline storage. Splitting abort handles allocated zero
times on both paths. The benchmark asserts allocation counts. Timing
is descriptive on a shared host. Worker setup, inbox growth bytes,
cold ticket signals or replacements for retained wakers, polling and
join latency are outside the warm admission claim.

## Atomic admission and steals

[Atomic transfer slots](atomic-slot.md) are available separately through
ExperimentalBackend::AtomicSlots. This opt-in replaces per-seat try_lock with
a single checked CAS, in-place replacement and publication store.

ExperimentalBackend::Atomic uses the inline layout and ticket executor.
Each worker has seven-seat lanes, the final one truncated to
the requested capacity. Lanes are allocated eight at a time when all
earlier seats are taken, and never move. A short lock covers growth, so
closing the inbox cannot miss a new lane. A producer claims a free bit, stores its runner
under an exclusive try_lock and publishes a byte in the lane word. A
successful pop or steal owns the only right to take that runner. Closing
the lane rejects later publications and steals. A rejected publisher
takes its private runner back, while the owner drains published jobs.
No admission operation waits for a mutex. The exclusive slot guard is
released before publication, callbacks, polling or destruction.

Owners rotate across lanes and consume oldest first within each lane.
Thieves rotate across victims, reserve a destination bit, then claim a
movable entry. A priority probe takes the oldest movable job in its
lane. The priority lane changes after each victim circuit. Other probes
try the remaining lanes in ascending order, taking the newest movable
job. Both policies skip pinned work. Only a successful claim replaces
the source credit. Before installation the thief rechecks destination
closure. A closed worker cancels the claimed runner and returns its
destination credit without polling. The source is notified after credit return. A losing
thief returns its temporary reservation. Full includes in-flight
reservations. This backend makes no global FIFO promise across lanes.
A worker continues scanning local admission while draining a backlog.
After a miss, publication provides a hint. A full scan every 32 busy
ticks and before parking ignores this hint. If a busy worker takes a
local job on a periodic scan after one complete cycle, it tries peers
first on the next tick when capacity permits. A failed steal still
allows local admission on that tick. Movable submission can notify the owner
and at most one waiting thief. A saturated worker remains eligible for
owner notifications. Large pools still need measurements of scan costs.

The lease and lane operations use CAS loops. A stalled producer holds one
seat and cannot block consumers of other published seats. Allocation,
control locks, user code, thread parking and destructor behavior remain
outside the lock-free claim. The opt-in backend leaves the default and
the other ticket constructors unchanged.

The same [admission test](../perf/remote-atomic.csv) with all three
constructors measured median 64.88 ns per separate submission, 64.22 ns
per inline submission and 72.32 ns per atomic submission. The atomic path
kept the one-allocation, 104-byte result. This single-producer sample
exercises uncontended admission. It gives no reason to switch defaults.

### Idle registration and worker scaling

The [idle marker](../crates/ritsu/src/runtime/idle.rs) distinguishes active
workers, idle workers with room and idle workers at capacity. A worker
announces its state after a failed tick, fences and scans again before
parking. A producer publishes the job, fences, then tests the marker.
A source credit returned by a thief can arrive just before registration
at capacity. A recheck detects that case and retries registration.
A ticket wake arriving after the failed tick has its own park token.
No user poll runs between the failed tick and park.

A worker does not read every lane or ticket word. [Marks](../crates/ritsu/src/marks.rs)
keep one bit for each, 64 to a word. A producer publishes, sets the bit with a
release operation, then fences or posts the token that wakes the owner. An
owner that saw no bit therefore gets a signal. Only the owner clears a bit,
after finding the queue empty, and then looks at the queue again. If its
clear erased a producer's bit, it also acquired what was published before
that bit, so the second look finds the job and sets the bit again. A thief
can miss the bit in between, so the owner then wakes one. Closing drains
every allocated lane, because a producer may have published but not marked.
With work stealing off, workers never look at peers. The Loom models of
`atomic_pool.rs` and `ticket_words.rs` check each of these steps. They fail
without the second look, with a relaxed clear and without the extra wake.

The [SC proof](../crates/ritsu/proofs/idle.rs) checks the executable
eligibility, refresh and scheduling decisions and gives a conditional
bound of 31 intervening busy ticks until the next peer scan. The
[bounded Loom cases](../crates/ritsu/loom/tests/atomic_pool.rs) exercise
the actual fences and atomics against peer publication, closure and
credit return. Correct OS token semantics and eventual resumption of
the publishing thread remain assumptions.

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin atomic_workers`.
The benchmark submits and validates 64 batches of 128 ready tasks per
round. A hot run targets worker zero and permits stealing. Each process
alternates backend order. The table gives median ns per joined task,
excluding round zero, from the [earlier run](../perf/atomic-workers-before.csv)
and the [selective wake run](../perf/atomic-workers.csv).

| Workers and placement | Earlier atomic | Selective atomic | Inline with inbox locks in the second run |
| --- | ---: | ---: | ---: |
| 1 rotating | 531 | 513 | 574 |
| 2 rotating | 911 | 549 | 1,088 |
| 2 hot | 2,815 | 638 | 1,495 |
| 4 rotating | 6,998 | 5,327 | 8,164 |
| 4 hot | 8,842 | 3,524 | 6,483 |

The shared host exhibited large variation between rounds and the locked
baseline also changed. These samples support continued testing with
isolated CPU placement. They do not establish a scaling guarantee.

### Worker creation and admission storage

The atomic backend keeps all queue words and free masks in one shared
vector per worker. A second flat array stores runners at the absolute
slot index. A lease holds the vector and the index. It never holds the
runner array, so enqueuing a task cannot create an ownership cycle.
Atomic workers no longer allocate a second set of mutex inboxes or the
legacy discovery bitmaps. The [lane proof](../crates/ritsu/proofs/lanes.rs)
checks the shared tail-mask body and the round trip between a valid
reservation bit, its flat index and its release destination. It assumes
the live mask contains no bit beyond configured capacity. Unit tests
exhaust and individually replace every credit for capacities 1 to 23.

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin worker_cold`.
The [baseline](../perf/worker-cold-before.csv) and [flat storage](../perf/worker-cold.csv)
samples count a complete lifecycle from runtime construction through
one submitted and joined job per worker, shutdown and handle drop.
These process-wide counts include thread startup and the local driver.
Each cell shows median allocator calls and bytes over six rounds after
warmup.

| Workers | Capacity each | Earlier atomic | Flat admission |
| ---: | ---: | ---: | ---: |
| 1 | 1 | 24 / 1,139 B | 20 / 851 B |
| 1 | 64 | 51 / 9,563 B | 29 / 8,915 B |
| 1 | 1,024 | 462 / 137,915 B | 166 / 131,787 B |
| 4 | 1 | 69 / 3,548 B | 62 / 2,876 B |
| 4 | 64 | 177 / 37,244 B | 98 / 35,132 B |
| 4 | 1,024 | 1,821 / 550,652 B | 646 / 526,620 B |

At the time of this sample the atomic path preallocated runner storage.
It now allocates it on demand. Four inline workers using locked admission at capacity 1,024
allocated 322,316 bytes in the same sample.

### Releasing consumed receipts

A successful or cancelled join immediately returns its strong receipt.
Keeping the completed handle no longer holds the allocation alive.
A split weak handle can still retain storage and can safely request
cancellation after observation. Polling a completed handle again returns
a cancelled JoinError. A pending handle keeps its withdrawal right. An equal parent
waker remains installed, and a new registration clones outside the lock
before rechecking the slot. This costs a second lock acquisition on
initial registration or a waker change. Completion and repeated polls
with the same waker skip the clone. Verus checks the shared registration
and release steps, including completion during clone. Loom exercises
the receipt count at the corresponding mutex boundaries.

After these changes, [twelve alternating process pairs](../perf/receipt-pairs.csv)
pinned to CPU 3 showed median ordered collection of 1,024 completed
children dropping from 38.93 µs to 34.44 µs. Raw handles moved from
35.78 µs to 30.98 µs. Each process contributed its median over twelve
warm samples. The comparison uses the same task_group binary source
and excludes producer and first-registration latency. Separate unpinned
measurements above are not directly comparable.

### Storage retained by abort handles

The release [weak_release experiment](../perf/weak-release.csv) consumes
256 results, shuts down the worker, then releases stale abort handles
in two batches. With sixteen handles per child, dropping the first
fifteen freed no cells. The last one per child freed exactly 256 cells
with no further allocations. The same count held with one handle.
A 4,096-byte captured array kept 4,200 bytes per child reserved on each
inline backend, versus 72 bytes in the separate layout. No future or
output remained live. For large captures and long-lived cancellation
handles, storing the capture separately can reduce retained bytes.
The [lifetime witness](e2e.md#allocation-retirement-after-a-steal) models
the strong and weak rights at serialized release boundaries.

Use `RemoteTask::compact_abort_handle(&mut self)` or
`JoinSet::compact_abort_handle(&mut self, key)` when the cancellation
right may survive a large future. The first compact split allocates one
small relay. Repeated splits and clones reuse it. The observer owns the
strong relay, which forwards requests to the original control state. A
successful concurrent upgrade can temporarily keep both alive. An issued
direct weak handle still points at its original allocation. Choose compact
on the first split to bound retained storage.

The same weak_release benchmark found 8,192 bytes reserved by 256 final
compact cancellation handles, or 32 bytes per task in all three layouts
and both capture sizes on this machine. Default spawn and direct splits
do not allocate this relay. The [SC control witness](../crates/ritsu/proofs/control.rs)
checks the relay's last successful upgrade, rejection of a stale CAS and
release of the original control before the compact weak rights drain.
The standard Arc implementation and trait-object forwarding are trusted.

### Monotonic timer progress

The clock keeps two instants under the deadline queue lock. The latest
driver observation prevents a delayed registration from adding overdue
work to the prefix the driver is draining. The advertised wake time is
a lower bound on all queued deadlines while the driver sleeps. Inserting
an earlier timer signals the condition variable. Cancellation may leave
an early wake scheduled but cannot delay the next timer. Once awake, the
driver recomputes the bound. Repeated polls with an equivalent observer
leave the existing registration in place.

The [deadline proof](../crates/ritsu/proofs/deadline.rs) checks the
production B-tree update, minimum selection, cancellation and driver
turn with ordered numeric ticks in place of Instant. For an uncancelled
timer whose deadline has been observed, each service turn removes one
member of a finite prefix. Competing admissions cannot increase its size.
A direct repoll that has already elapsed can also complete the timer.
Progress assumes a monotone clock, continued driver turns, returning
callbacks, lock acquisition and OS wake delivery. The ordering of
Instant and the condition variable implementation remain trusted.

The release clock benchmark uses 1,024 unexpired timers sharing a
deadline, a repeated poll with the same no-op observer, then reverse-order
cancellation. Each of [ten alternating pairs](../perf/clock-pairs.csv)
pinned to CPU 3 contributes the median of twelve warm rounds.
[Before](../perf/clock-before.csv) and [after](../perf/clock.csv) samples
are separate single runs. Median process times in microseconds follow.

| Phase | Previous Ritsu | Current Ritsu | smol in current runs |
| --- | ---: | ---: | ---: |
| Registration | 97.69 | 101.78 | 113.90 |
| Refresh | 58.76 | 52.64 | 25.82 |
| Cancellation | 148.29 | 61.58 | 72.56 |

Registration became slightly more expensive. The benchmark excludes
expiration latency and background work deferred by the drivers.

### Closed-lane drain

Both atomic pool variants preserve the owner cursor through shutdown.
A closed lane cannot refill. The owner now makes at most seven passes
with work and one final empty pass, even when the last lane is short.
Cancellation ordering across lanes is unspecified.

The [shutdown benchmark](../perf/src/bin/admission_shutdown.rs) blocks
one worker, fills the other seats, waits for close, and times release
through worker join. All queued handles must report cancellation.
Medians in microseconds, discarding round zero of nine in each single
release run pinned to CPU 3, follow. The [previous](../perf/drain-before.csv)
and [current](../perf/drain-after.csv) runs exclude setup. Small
differences are sensitive to OS scheduling noise.

| Capacity | Mutex slot before | Mutex slot after | Atomic slot before | Atomic slot after |
| ---: | ---: | ---: | ---: | ---: |
| 64 | 15.0 | 14.6 | 14.5 | 15.3 |
| 1,024 | 192.8 | 61.5 | 195.7 | 63.4 |
| 4,096 | 2,587.3 | 221.6 | 2,511.0 | 225.2 |

### Priority probes under sustained arrivals

The [priority test](../crates/ritsu/src/runtime/atomic_pool.rs) keeps
two victims full while the third worker takes one job at a time. The
fifth movable occurrence in the last lane is taken on steal 30 despite
a pinned head and continuous replacement. The [conditional service
argument](e2e.md#priority-lanes) excludes destination saturation.

[Eight alternating pairs](../perf/victim-pairs.csv) use the release
`atomic_workers` workload on CPUs 2–6. Each sample is the median
nanoseconds per task across nine measured rounds. The worker pool
with atomic slots and two workers measured 1018 before and 1023 after
for one hot source, 919 and 965 round-robin. The four-worker results
varied widely on the shared host. These runs are a regression check,
not evidence of a throughput improvement.

## Embedded wake routes

`ExperimentalBackend::Embedded` opts into
atomic slots and one shared allocation for the future, remote result,
control and signal. The final owner binds the route exactly once after
any steal. Only Send submissions can use this layout. A wake reads the
immutable route and gate. It cannot access the private body projection.
No new unsafe operation is required.

A pending child can hold a strong reference to its own allocation
through the registered worker waker. Disarming removes this reference
on cancellation or resolution. The executor retires the gate before
reusing its slot. Stale wakers still retain the empty allocation and
its route, even after the worker has stopped. Large futures or outputs
with long-lived wakers should use separate signals. Compact abort
handles do not reduce storage retained by wakers.

For mixed workloads, `RuntimeBuilder::max_embedded_size` compares the size of the embedded task against a
per-task limit. This includes space for both the future and result plus
inline control and signal fields. Arc metadata, indirect heap allocations
and weak-handle retention are outside the limit. Larger jobs use separate
signals. The chosen layout stays with the job across steals. Zero selects
separate signals and `usize::MAX` permits all sizes.

The [benchmark](../perf/src/bin/embedded_wakes.rs) submits 256 jobs
after one warm-up job. Each returns a cloned waker. Allocation counts
cover submission, installation, polling and join. The controller keeps
all wakers until after shutdown. Escaped bytes count deallocations on
waker release and include shared route metadata. These counts exclude
runtime construction and user allocations. With ordinary jobs and no
escaped wakers the separate layout can recycle a signal.

| Capture | Layout | Allocations | Allocated bytes | Escaped bytes | Batch µs |
| ---: | --- | ---: | ---: | ---: | ---: |
| 0 | Separate | 511 | 36,824 | 10,328 | 83.7 |
| 0 | Embedded | 256 | 34,816 | 34,904 | 80.6 |
| 0 | Bounded at 512 | 256 | 34,816 | 34,904 | 79.9 |
| 4096 | Separate | 511 | 1,085,400 | 10,328 | 700.5 |
| 4096 | Embedded | 256 | 1,083,392 | 1,083,480 | 602.5 |
| 4096 | Bounded at 512 | 512 | 1,085,440 | 10,328 | 680.3 |

The small warm-up task uses an embedded route with the bounded layout.
It leaves no reusable signal for the first large job.

[Raw data](../perf/embedded-wakes.csv) comes from one release process
on CPUs 1 and 2. Times are medians of ten warm rounds and vary on this
host. This comparison does not establish a general speedup.

### Busy worker admission

In the [blocked-source regression](../crates/ritsu/tests/atomic_pool.rs),
one worker holds a running poll and one movable job. Its peer receives
96 pinned ready jobs with room left for a steal. Previously every local
job ran before the peer attempted a steal. The test now requires the
movable task to run after at most 33 local jobs. This limit concerns
the two-worker test with one ready ticket per job. General progress
still requires capacity, returning polls and successful claims.

An earlier trial gave peers priority immediately after every restart.
Four-worker round-robin medians nearly doubled. The current version
requires one complete busy cycle. The release `atomic_workers` comparison
uses eight alternating pairs each on [five CPUs](../perf/priority-pairs.csv)
and [three CPUs](../perf/priority-three.csv). Each process contributes
the median of nine warm rounds. Across all 16 paired ratios, round-robin
medians ranged from 0.67 to 0.94 times the previous cost. Two-worker
single-source medians were 1.04 for mutex slots and 1.17 for atomic
slots. The atomic-slot ratio changed from 1.005 to 1.327 between CPU
sets. Recheck hot-source costs on dedicated hardware before promotion.

### Local join cleanup

Dropping or detaching a local handle replaces its slot with `Taken`.
If the child has already returned, the handle disposes of the abandoned
result. Otherwise publication returns the result to the child for disposal.
An unchanged observer can stay registered across polls. Each replacement
clones outside the borrow and checks the slot again after cloning.

Local child poll panics still propagate. Join notification runs after
the slot borrow ends. Its panic propagates on normal publication and
is isolated during an existing unwind. Displaced observer and abandoned
result destruction have independent unwind guards. A panicking observer may fail to schedule its own
parent. Poll the join manually to inspect its already-published result.
`completion_queue.rs::abandoned_local` checks both withdrawal orders with
distinct live pointer permissions for the observer and output and a repeated
cancellation from sender destruction. This uses the actual slot operations.
It abstracts `Rc`, dynamic borrowing and arbitrary callbacks.

Dropping either single-owner executor drains all unfinished jobs before
resuming the first destructor failure. If already unwinding, cleanup preserves
the caller's original panic. Ticket workers close every shard and retire all
gates before invoking a destructor. The shared `retain_failure` decision is
checked with two independent panic payloads in `proofs/listener.rs`.
Iteration, unwinding and panic hooks remain Rust assumptions. Tests in
`tests/teardown.rs` exercise pending and unpolled jobs and late cancellation.

Local joins and ticket result jobs use a pinned output adapter. A successful
poll retires its future before sending its value. If retirement unwinds, the
adapter drops the value separately and preserves the original panic. A poll
failure similarly guards future destruction. Plain ticket jobs isolate job
destruction during poll unwind after gate retirement and slot accounting.
The first panic still reaches the caller. This cannot catch user code that
double-panics entirely within a single callback or aborts the process.

`proofs/inline.rs::local_output` checks exclusive sender and result ownership
using the same `after_cleanup` and `settle_inline` bodies as the adapter and
remote jobs. Rust pin projection, replacement on unwind, and panic disposal
are exercised under Miri in `tests/poll_cleanup.rs`.

### Delayed cancellation on a replacement seat

The withdrawal cut takes both the worker waker and the old observer
under one lock. `captured_withdrawal_cannot_repoll_a_reused_seat`
pauses immediately after this cut inside the poll of a stolen job.
It forces the abandoned result to be destroyed, reuses a one-seat
executor, and compares the delayed wake with the replacement's own
wake. Only the latter can cause another poll. The check covers both
separate and embedded signals and repeats the stale wake after worker
shutdown. It runs under Miri with strict provenance and Tree Borrows.

The same one-seat test compares weak allocation identities and sends
seven additional old wake clones from another thread while requesting
cancellation on the old handle. The current task's strong count must
stay unchanged. An embedded old wake retains its cleared body through
its last use. With a separate signal, the old task already has zero
strong references. A retained weak handle may still reserve storage.

## Shared blocking worker admission

Each class has a separate queue, semaphore and worker count. The
[production selector](../crates/ritsu/src/blocking/elastic_steps.rs)
returns the requested slot together with its worker and queue limits.
Verus checks this selector, the FIFO operations and the count transitions
directly. [Source checks](../scripts/future-cuts.py) cover their concrete
arguments and the private service bypass. Distinct OnceLock identities,
thread startup, scheduling and the OS resource budget remain assumptions.
See the [pressure comparison](blocking-comparison.md#shared-worker-isolation).

A queue and worker counts live under a single lock. This makes it
possible to check the [admission and dispatch steps](../crates/ritsu/proofs/elastic.rs)
with owned pairs of jobs and permits. A failed launch rejects a job only
when no worker exists. The diagnostic thread-name sequence wraps at
platform width so incrementing it cannot panic after the OS starts a
worker. Live and idle counts are tracked separately. A worker rechecks the queue when an idle wait
expires. It may not exit with pending work. The [temporal client](../crates/verus-async/temporal/blocking.rs)
relates each FIFO removal to the number of jobs ahead of a target.
A [Loom model](../crates/ritsu/loom/tests/elastic.rs) races the last
worker's timeout with submission, including a refused replacement thread.

The proof assumes a permit before admission, mutex serialization, and
that the OS either starts a requested worker or returns an error. Eventual
service also requires the process to remain alive, workers to be scheduled,
and running closures and callback cleanup to finish.
