# Time

`ritsu::time` provides `Timer`, `sleep`, `timeout`, `timeout_at` and `Interval`. All deadlines are `std::time::Instant` values.
Compute absolute deadlines from `time::now()` so that the same code works with
the real clock and with a test clock.

`timeout` and `timeout_at` let completion win in the poll that observes expiry.
If that poll entered without a cooperative budget, the operation gets one
final turn. A cooperative operation can do at most one budget of work after
expiry; the timeout cannot interrupt an unbounded poll or a descheduled task.
The timer is checked when the operation returns `Pending`, not after every
read. Put one timeout around all the work that shares a deadline, rather than
racing every partial result against a fresh timer. See [HTTP deadlines](http-deadlines.md).

## Who fires a timer

| Polled on | Waits with | Fired by |
| --- | --- | --- |
| A worker or local executor with [IoDriver::Worker](driver.md) | That thread | The thread itself. It sleeps until its next deadline |
| Anything else, such as a plain `LocalExecutor`, `IoDriver::ReactorThread` or a foreign executor | The process | The timer thread |
| Any thread, with a [test clock](#testing-with-a-stopped-clock) | The clock | Whoever moves the clock. Once resumed, the timer thread |

Workers of a `Runtime` use the first row by default on Linux and macOS, see the
[decision](decisions/0017-timers-in-driver.md).

Creating a timer does not register it. Each poll does, and a timer that waited
elsewhere moves. It is added at the new place before it leaves the old one.

| Case | With IoDriver::Worker |
| --- | --- |
| Polled on one worker, then on another | It moves to the second, every time |
| Dropped or reset by another thread | Removed at once. The worker is not woken and may wake up once for nothing. As before, a reset timer must be polled again |
| Busy worker | It checks its deadlines after a turn, at most every 50 µs. A timer is late by less than that plus one turn, and then waits its turn in the run queue |
| Worker blocked in one poll | Its own tasks cannot run. The shared reactor samples active owners every 10 ms and can deliver notifications to other threads; its scheduling and callback delays are not bounded |
| A foreign block_on inside a task | Timer notifications may rely on the same reactor help. Prefer awaiting in the task rather than blocking its worker |
| `LocalExecutor::tick` outside of `run_until` | The timer thread, because nobody sleeps for the executor |
| `run_until` returns, a worker stops, or its task panics | Every timer left is woken. Its next poll registers it at the new place |
| Setup of the driver fails | The timer thread |

These hold in both modes:

- A timer never fires early.
- Timers of one place fire by deadline, then in registration order. Between
  workers there is no order. While the reactor thread helps a worker that just
  became free, two wakers can run at the same time.
- A timer cancelled before its turn does not wake. A wakeup that has already
  been selected can still arrive.
- A panic in a waker is contained.

The `internals` feature exposes `ritsu::internal::shutdown_idle_timer` for tests.
It only concerns the process timer thread; it returns false if no such thread
is running.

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
- After `resume`, deadlines fire through the process-wide timer thread at
  normal speed.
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
- A zero duration completes on the first poll, without a visit to the timer
  thread. `sleep` spends one unit of the cooperative budget, so a loop of zero
  sleeps still lets other tasks run. Awaiting a `Timer` directly does not.
  Such a loop needs its own `coop::checkpoint`.
- Timers with the same deadline and place fire in registration order. The lock
  is free around each wakeup, so timers can be cancelled or added while others
  expire. A timer cancelled before its turn does not wake.
- A panic in a waker is contained and the remaining timers still fire. A waker
  that blocks delays every other timer of the timer thread. On a worker it
  delays the timers of that worker, until the reactor thread takes over.
- If a displaced waker panics when dropped, the panic reaches the code that
  polls the timer. It does not replace a panic that is already unwinding.

### System sleep

`Instant` does not advance while the machine is suspended on either supported
system. The standard library reads `CLOCK_UPTIME_RAW` on macOS and
`CLOCK_MONOTONIC` on Linux, and its timed waits use the same time base. So does
the timerfd of a worker on Linux. After a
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

The [weak occupancy client](../crates/verus-memory/irc11/driver_occupancy.rs)
composes the owner's last count publication with later withdrawals
and expiry under the store mutex. The count tracks a finite set of
deadline and stamp pairs. A retained key implies that the owner cannot
read zero and skip the store. The model takes the lock order, exact
key set at each write, publication timestamp and reader visibility as
premises. The source checks cover count placement, fresh destination
keys and withdrawal through the previous owner. The equal-key test uses
two stores with independent stamps. A watchdog without the owner's
view still relies on a later scan.
