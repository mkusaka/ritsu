# Opt-in ticket executor

On targets with 64-bit atomics, `ritsu::ticket_executor::TicketExecutor`
drives up to seven local futures returning unit. The default runtime
remains unchanged.

```rust
use ritsu::ticket_executor::TicketExecutor;

let mut executor = TicketExecutor::new();
assert!(executor.try_spawn(async { /* local work */ }).is_ok());
executor.run();
```

`try_spawn` returns the original unpolled future when all slots are
occupied or draining. The returned AbortHandle can cross threads.
Dropping the handle leaves the task running. Calling abort requests
owner-side destruction. A poll already in flight may finish.
`try_tick` consumes one available ticket, including a retired wake.
`run` blocks until every live job finishes or is cancelled. It owns the
thread's park token and must run outside other drivers using that token.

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
has at most six other tickets ahead of it. Shutdown seals admission
before dropping jobs and permits delayed publishers to observe Closed.

The atomic gate and queue operations require no mutex. A stalled
publisher can delay its own job or keep its slot quarantined. Other
slots remain usable. Parking, unparking, allocation, future execution
and destruction have no lock-free guarantee. This path has no root
future, join results, overflow queue or work stealing.

## Checks

Run `cargo nextest run --locked -p ritsu --test ticket_executor` and
`bash scripts/memory.sh`. Native cases cover eight concurrent wakers per
slot, saturation, cancellation, reuse and panic. Loom exercises the
same gate source against the queue with six occupied peers and two
racing wakes, plus visibility across coalescing. The Verus FIFO proof
covers the queue transitions. Scheduler composition and parking
remain outside the proof. The inbox benchmark measures queue delivery
only and cannot establish a speedup for this executor.
