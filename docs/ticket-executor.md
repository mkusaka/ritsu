# Opt-in ticket executor

On targets with 64-bit atomics, `ritsu::ticket_executor::TicketExecutor`
accepts a caller-selected number of local futures. The default constructor
still reserves seven slots. Opt-in ticket, inline and atomic worker pools use this scheduler.

```rust
use ritsu::ticket_executor::TicketExecutor;

let mut executor = TicketExecutor::with_capacity(513);
let (abort, result) = executor.try_spawn_result(async { 42 }).ok().unwrap();
drop(abort);
executor.run();
assert_eq!(ritsu::LocalExecutor::new().run_until(result), Ok(42));
```

`try_spawn` returns the original unpolled future when all slots are
occupied or draining. The returned AbortHandle can cross threads.
Dropping the handle leaves the task running. Calling abort requests
owner-side destruction. A poll already in flight may finish.
`try_tick` consumes one available ticket, including a retired wake.
`run` blocks until every live job finishes or is cancelled. It owns the
thread's park token and must run outside other drivers using that token.

## Capacity, ordering and results

`with_capacity(n)` preallocates exactly n slots and a free index stack.
Zero capacity rejects all admissions. Owner-side slot selection and release
take constant time. `available()` excludes slots awaiting a stale publication.
Each direct admission boxes the future. A slot may reuse its signal. A typed result uses
additional one-shot storage.

`try_spawn_result` returns the original future on saturation. On success
`abort()` requests cancellation and the [one-shot](../crates/ritsu/src/oneshot.rs)
receiver observes a value or closure. Dropping either observer leaves work
running. An abort observed before polling, executor destruction or unwind
drops the sender. Panic still propagates through the owner tick. Sending
the value can wake its recipient before the slot retires. The one-shot is
a result channel, not a retirement barrier.

Each group of seven consecutive slot IDs maps to one independent atomic
FIFO. The last group can be partially populated. Only the local index
enters the FIFO, so global indices larger than a byte remain distinct.
A compile-time check binds the routing width to the ticket capacity.
The sole consumer rotates after every examined shard. This preserves
FIFO order within a shard and gives other shards service even if one
task wakes itself continuously. With S shards a published ticket has at
most six peers ahead and is consumed within 7S shard visits, assuming
the owner continues polling, each operation finishes and no shutdown
occurs. There is no global FIFO order or wall-clock bound. Sparse work
can cost a full scan of S shard headers per tick.

## Publication and reuse

Each task starts with a reset or freshly allocated Arc signal. Only a wake that changes Idle to
Queued publishes a [ticket](queue.md) and unparks the owner. Coalesced
wakes still perform a release operation. After dequeue the owner swaps
Queued back to Idle with acquire semantics before checking cancellation
and polling. A racing wake thus either publishes its prior writes to
this poll or schedules another one.

A guard retires the signal before future destruction, including unwind.
If retirement observes Queued, the owner quarantines the slot until
it consumes the outstanding ticket. This includes a wake that has
claimed publication but has yet to enqueue. Later wakes cannot clear
the retired bit. A stale waker can never target a replacement task.
Each slot has at most one outstanding claim or ticket, so a publisher
has at most six other tickets ahead of it in its shard. Shutdown seals admission
before dropping jobs and permits delayed publishers to observe Closed.

The atomic gate and queue operations require no mutex. A stalled
publisher can delay its own job or keep its slot quarantined. Other
slots remain usable. Parking, unparking, allocation, future execution
and destruction have no lock-free guarantee. Typed result delivery uses
the existing locked one-shot. There is no root future, overflow queue
or work stealing.

## Checks

Run `cargo nextest run --locked -p ritsu --test ticket_executor` and
`bash scripts/memory.sh`. Native cases cover eight concurrent wakers per
slot, saturation, cancellation, reuse and panic. Loom exercises the
same gate source against the queue with six occupied peers and two
racing wakes, plus visibility across coalescing and two identical local bytes in
different shards. Native coverage includes exact capacity through 1,025
slots, unequal shard sizes under sustained requeue, 513 typed results
resumed by remote threads, stale wakers and abort, panic and shutdown.

Run `.tools/verus-x86-linux/verus crates/ritsu/proofs/ticket_route.rs`.
The [routing harness](../crates/ritsu/proofs/ticket_route.rs) checks the
same split, restore and cursor bodies used in Rust. It proves identity
round trips, shard bounds and decreasing cyclic distance to any chosen
shard. It assumes all received bytes came from a valid slot and that the
allocated shards cover capacity. The Verus FIFO proof covers each queue's
transitions. The [E2E witness](e2e.md) now composes gate and free list for one generation. Unrestricted composition with parking
remains open. The inbox benchmark measures queue delivery
only and cannot establish a speedup for this executor.

## Signal storage

Each slot can retain one retired Arc. It can reset that Arc only after
quarantine drains and Arc::get_mut confirms unique ownership. Escaped
wakers and abort handles force a fresh signal. The shard, owner thread
and slot index stay fixed. Reset clears cancellation and restores the gate
to idle. This adds one pointer per slot and retains signal storage up to
the prior occupancy peak. Uniqueness and the absence of outstanding
tickets are distinct obligations. Arc semantics remain trusted.

The release perf binary ticket_reuse drives 32,768 one-poll jobs on one
slot, dropping their abort handles before the poll. On Linux x86_64
EPYC 9V74 with stable 1.101.0 the ten warm batches had a median elapsed
time of [2.486 ms](../perf/ticket-reuse-before.csv) before and
[1.686 ms](../perf/ticket-reuse.csv) after reuse. Allocations fell from
65,536 to 32,768 and bytes from 1,835,008 to 524,288. Cold setup still
needs one signal. Typed results and remote admission have separate costs.

## Shared ticket storage

Eight independent seven-slot FIFO words now share one Arc allocation.
Each signal holds its own block and byte offset. Shutdown closes the words
before destroying jobs. A retained waker can keep its 56-slot block alive
without keeping all the worker's queues alive. The Verus routing check
covers block, word and slot identity. Loom exercises concurrent publication
and close, and Miri checks stale wakers across a block boundary. Arc
lifetime and the Rust memory model remain trusted.

With four atomic workers and 1,024 slots each, median process allocation
counts for construction, one joined child per worker and shutdown fell
from [646](../perf/worker-cold.csv) to [134](../perf/worker-cold-words.csv).
Allocated bytes fell from 526,620 to 509,788. A one-slot worker pays 48
extra bytes for unused words. The [initial](../perf/ticket-packet-before.csv)
and [follow-up](../perf/ticket-packet.csv) sequential reuse runs on a shared
host differed substantially. In [12 alternating pairs](../perf/ticket-word-pairs.csv)
pinned to CPU 3, excluding round zero and taking the median of process
medians, reuse took 58.22 ns before and 58.07 ns after. These measurements
support an allocation reduction. They do not demonstrate a speedup.
