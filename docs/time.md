# Time

`ritsu::io` provides `Timer`, `sleep`, `timeout`, `timeout_at` (also exported
as `deadline`) and `Interval`. All deadlines are `std::time::Instant` values.
Compute absolute deadlines from `time::now()` so that the same code works with
the real clock and with a test clock.

## Who fires a timer

A timer registers on poll. Runtime tasks use the runtime's shared event queue;
a move between workers does not give the task a private timer thread. A local
executor drives its queue on the caller. A timer polled elsewhere can move on
repoll. Foreign waits use a process queue. `IoDriver` does not select a timer
backend. See [local waits](local-executor-new-core.md) and [service during a
blocked poll](task-core-blocked.md). The [single blocked worker case](runtime.md#blocking-a-worker) fails on this build.

## Testing with a stopped clock

Enable the `test-clock` feature for tests:

```toml
[dev-dependencies]
ritsu = { path = "...", features = ["test-clock"] }
```

`TestClock::run_until` replaces `LocalExecutor::run_until`. When neither the
root future nor a local task can run, the clock jumps to the next deadline.

When joining remote tasks that use `clock.scope`, keep driving the clock
until every join has completed. A worker can register a relative timer
after the last manual advance. That deadline is relative to the new
virtual time. Waiting on a join with the ordinary executor alone can
then wait forever. A worker's sleep outside the scope still uses real
time. See the [late registration test](../crates/ritsu/tests/test_clock.rs).

```rust
use ritsu::{time::{now, sleep, TestClock}, LocalExecutor};
use std::time::Duration;

let hour = Duration::from_secs(3600);
let slept = TestClock::new().run_until(&LocalExecutor::new(), async {
    let start = now();
    sleep(hour).await;
    now() - start
});
assert_eq!(slept, hour);
```

| Tokio | Ritsu |
| --- | --- |
| `start_paused = true` | `TestClock::new()` starts stopped |
| `time::pause()`, `time::resume()` | `clock.pause()`, `clock.resume()` |
| `time::advance(d).await` | `clock.advance(d)`, which does not yield |
| Automatic advance when idle | `clock.run_until(&executor, future)` |
| Paused without automatic advance | `clock.enter(\|\| executor.run_until(future))` and `clock.advance(d)` |
| `spawn_blocking` holds the time back | `clock.hold_auto_advance()` |
| `tokio::time::Instant::now()` | `time::now()` |

### Scope

A process-wide pause would stop the timers of every other test in the same
binary. A `TestClock` is therefore a value, and it applies only to code that
runs under it:

- `run_until` and `enter` make it the current clock of the calling thread for
  the duration of the call. This covers all local tasks polled in that call.
- `scope(future)` makes it current during each poll of one future, on any
  thread. Use it for tasks spawned on `Runtime` workers. A worker does not
  inherit the clock of the thread that spawned the task.

A `Timer` or `Interval` keeps the clock that was current when it was created.
Polling it on a worker thread, or resetting it there, does not change that. An
async function such as `sleep` creates its timer on its first poll.

### Order and limits

- `advance` jumps once. It wakes all due timers in deadline order, then in
  registration order. It runs their wakers on the calling thread and returns
  before the woken tasks run. An `Interval` sees the jump as late ticks. Use
  automatic advance to visit every deadline separately.
- Automatic advance watches one `LocalExecutor`. It cannot see threads,
  blocking jobs, file operations or sockets, so waiting for those looks idle.
  A `timeout` around such an operation then expires at once. Take a hold until
  the operation finishes. The clock does not take one by itself, unlike Tokio
  for `spawn_blocking`.
- Work that finishes before a hold is released runs before the time moves.
- `Runtime` workers have no automatic advance. Move their time by hand.
- A task that always reschedules itself keeps the executor busy, so the time
  does not move.
- After `resume`, deadlines advance at normal speed.
- `sim::Clock` is separate. It counts abstract ticks and does not affect these
  timers.

Without the feature, a timer has no clock field and `time::now()` is
`Instant::now()`. With it, every timer stores one extra pointer and creating
one reads a thread local.

## Storage

Pending timers live in a `BTreeMap` ordered by deadline and registration
number. See [decision 0018](decisions/0018-timing-wheel.md) for the comparison.

## Boundary cases

- A relative deadline too large to represent never fires. This includes
  `timeout(Duration::MAX, ..)`. The last representable `Instant` is accepted
  and does not delay other timers.
- A zero duration completes on the first poll, without parking. `sleep` spends one unit of the cooperative budget, so a loop of zero
  sleeps still lets other tasks run. Awaiting a `Timer` directly does not.
  Such a loop needs its own `coop::checkpoint`.
- Cancellation removes a pending alarm. A wake already selected can still
  arrive. A waker runs outside the timer lock. A panic in it does not stop
  later deliveries; a blocking callback can delay them.
- If a displaced waker panics when dropped, the panic reaches the code that
  polls the timer. It does not replace a panic that is already unwinding.

### System sleep

`Instant` does not advance while the machine is suspended on either supported
system. The standard library reads `CLOCK_UPTIME_RAW` on macOS and
`CLOCK_MONOTONIC` on Linux, and its timed waits use the same time base. So does
the runtime timerfd on Linux. After a
resume, a timer still waits for the rest of its duration. A one-hour timer that
sees thirty minutes of suspension fires ninety minutes later by the wall clock.
The standard library does not promise this choice of clocks. For deadlines in
wall-clock time, compare `SystemTime` after each wakeup and use short timers.
This follows from the sources of Rust 1.100.1. It was not tested by suspending
a machine.

## Rate limiter admission

Verus can check the serialized arithmetic in the limiter directly. The checked
steps receive whole periods and an optional deadline. The conversion of
`Duration` to periods, and the checked multiplication and addition remain
Rust library or wiring assumptions. A call reads the clock before it takes
the lock. `acting_times` proves that it acts neither before its own reading
nor before an earlier holder of the lock, and never at a time that nobody
has read. That each call passes its reading through this step is checked by
the [source check](../scripts/future-cuts.py) and by tests, not by the proof. The proof does not assume that every deadline is representable
or that every waiting task gets polled again.

For a request within capacity, the fast path requires an empty waiting
queue. Refill is capped before converting the period count to `u32`. A
successful immediate charge conserves tokens exactly. A deficit leaves the
refilled balance intact until a representable deadline is reached. A deadline
beyond `Duration::MAX` never matures. The nonblocking operation reports a
saturated retry delay in that case. A waiting request can still be cancelled
to release its turn. Tests use both the last representable instant and a
deadline one nanosecond beyond it.

## Virtual clock registration

The simulation clock has the same ordered keys as the deadline proof,
including its concrete `u64` tick type. The real map operations therefore
admit direct checking. `deadline.rs` checks fresh registration and
cancellation in addition to first-due removal. The simulation uses the
timer stamp and unregister bodies checked by `file_cursor.rs`. Rust lock
exclusion, the one-shot transport across unlock and the conversion of
`Duration` to nanoseconds are separate boundaries.

The raw tick API saturates relative delays. In contrast, the `time::Clock`
adapter treats unrepresentable absolute deadlines as never ready, as the
trait requires. A dormant sleep stores no receiver and reserves no key.
Cancelling before selection retires its receiver before releasing the
sender, so the receiver's old waker is not invoked by cancellation. A
notification selected by a concurrent advance can still arrive.

### Timer occupancy after cancellation

The fixed driver's weak occupancy proof no longer applies. The
[timer proof](../crates/ritsu-core-proto/proofs/timers.rs) checks the shared
store. It does not establish a wall-clock bound or verify kernel delivery.
