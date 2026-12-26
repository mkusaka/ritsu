# Opt-in ticket executor

On targets with 64-bit atomics, `ritsu::ticket_executor::TicketExecutor`
accepts a caller-selected number of local futures. The default constructor
still reserves seven slots. The main Ritsu runtime is unchanged.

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
A task's box and signal are allocated at admission. A typed result uses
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

Each task has a fresh Arc signal. Only a wake that changes Idle to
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
