# Time

`ritsu::io` provides `Timer`, `sleep`, `timeout`, `timeout_at` (also exported
as `deadline`) and `Interval`. All deadlines are `std::time::Instant` values.
Compute absolute deadlines from `io::now()` so that the same code works with
the real clock and with a test clock.

## Testing with a stopped clock

Enable the `test-clock` feature for tests:

```toml
[dev-dependencies]
ritsu = { path = "...", features = ["test-clock"] }
```

`TestClock::run_until` replaces `LocalExecutor::run_until`. When neither the
root future nor a local task can run, the clock jumps to the next deadline.

```rust
use ritsu::{io::{now, sleep, TestClock}, LocalExecutor};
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
| `tokio::time::Instant::now()` | `io::now()` |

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
- `Runtime` workers and the ticket and compact executors have no automatic
  advance. Move their time by hand.
- A task that always reschedules itself keeps the executor busy, so the time
  does not move.
- After `resume`, deadlines fire through the process-wide timer thread at
  normal speed.
- `sim::Clock` is separate. It counts abstract ticks and does not affect these
  timers.

Without the feature, a timer has no clock field and `io::now()` is
`Instant::now()`. With it, every timer stores one extra pointer and creating
one reads a thread local.
