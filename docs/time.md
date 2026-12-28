# Time

`ritsu::io` provides `Timer`, `sleep`, `timeout`, `timeout_at` (also exported
as `deadline`) and `Interval`. All deadlines are `std::time::Instant` values.
Compute absolute deadlines from `time::now()` so that the same code works with
the real clock and with a test clock.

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
| Worker blocked in one poll | Its own tasks cannot run anyway. For a waker of another thread, the reactor thread checks every 10 ms, so it is late by up to about 20 ms |
| A foreign block_on inside a task | The same delay of up to 20 ms, for each timer. Use `Runtime::block_on` or a `LocalExecutor` there, which wait with their own driver or the timer thread |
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

`shutdown_idle_timer` only concerns the timer thread. If all timers wait with
workers, the thread never starts and the function returns false.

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
number. `verus-memory` also has a `TimingWheel`, which `ritsu::io` does not use.
The [comparison](../perf/src/bin/timer_storage.rs) covers both, plus whole
timers including the lock. It spreads deadlines over one minute. The wheel has
65,536 buckets of 1 ms.

Three runs of 20 rounds alternated the variants (Apple M1 Max, stable 1.100.1).
The load average was above 300 on 10 cores, so most samples include preemption
and the medians are unreliable. The table gives the range of the three
per-run minima in ns per timer. The [CSV](../perf/timer-storage.csv) has the
quartiles and maxima.

| Timers | Operation | Map | Wheel | Whole timer |
| --- | --- | --- | --- | --- |
| 1,000 | Register | 78 | 22–25 | 92–94 |
| 1,000 | Reset | 153 | 29–31 | 176–178 |
| 1,000 | Cancel | 69 | 7 | 78 |
| 1,000 | Expire all at once | 29 | 9 | |
| 1,000 | Expire one deadline at a time | 31 | 503–508 | |
| 100,000 | Register | 131–137 | 54–63 | 154–160 |
| 100,000 | Reset | 270–311 | 79–92 | 363–389 |
| 100,000 | Cancel | 120–141 | 16–18 | 133–164 |
| 100,000 | Expire all at once | 35–38 | 19–23 | |
| 100,000 | Expire one deadline at a time | 40–43 | 42–51 | |

The measured wheel was faster to register, reset and cancel, and the map
took most of the time of a whole timer. The measurements predate the
read-only next-deadline query. In that version:

- It could not report its next deadline. The timer thread would have to wake on
  every tick, which is what the one-at-a-time rows measure.
- It rejected deadlines beyond one turn, here 65 seconds.
- It rounds deadlines up to a tick, so timers fire up to 1 ms later.
- It holds 4.3 MB for 1,000 timers, against 59 KB for the map. With 100,000
  timers it holds 18.9 MB against 6.2 MB.

The storage therefore stays a map. Contention on the timer lock and
wakeup latency were not measured.

### Longer deadlines

The new `insert_extended` accepts any strictly future tick. The original
`insert` still returns values beyond the first turn. Overflow is an
ordered map with one linked bucket per distinct far deadline. Advancing
time expires the near range first, then removes due overflow buckets
and moves newly near buckets into the wheel. A move changes neither
links nor arena keys. Cancellation computes the current location from
the stored deadline.

The migration decision and absence of collisions with surviving near
deadlines can be checked with the same Verus arithmetic as the normal
scan. B-tree mutation, links across bucket transfers and the combined
arena invariant remain Rust boundaries. A randomized test interleaves
short and long insertion, cancellation and jumps against an ordered map.
The storage benchmark now jumps between occupied ticks for both engines.
Set `RITSU_TIMER_LONG=1` when building `timer_storage` to compare a
sixteen-minute range against the original one-minute workload.
Its earlier CSV used a tick-by-tick wheel.

### Jump and overflow measurement

[Linux comparison](https://github.com/mkusaka/ritsu/actions/runs/52049916409/job/160938265780)
at d9f3c1ec. [All 1,092 timing rows](../perf/timer-storage-d9f3c1ec.csv)
include round zero. Each cell below is the median ns per timer across
rounds 1–20 with rotating engine order. At 1,000 timers each round
averages 50 batches. At 100,000 it measures one batch. The timer rows
exercise the public API with locking. Only tree and wheel isolate storage.
The latter uses 65,536 buckets at 1 ms. Burst expires all at once and
sweep jumps to each successive deadline.

| Range (s) | Count | Engine | Register | Reset | Cancel | Burst | Sweep |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 60 | 1000 | tree | 82.0 | 161.9 | 75.0 | 35.0 | 37.0 |
| 60 | 1000 | wheel | 29.6 | 53.2 | 17.9 | 11.9 | 46.3 |
| 60 | 1000 | timer | 117.4 | 172.7 | 63.3 | - | - |
| 60 | 100000 | tree | 137.6 | 302.5 | 135.7 | 38.0 | 45.5 |
| 60 | 100000 | wheel | 51.2 | 86.0 | 23.8 | 18.9 | 37.7 |
| 60 | 100000 | timer | 186.1 | 336.0 | 133.5 | - | - |
| 960 | 1000 | tree | 78.4 | 155.3 | 69.5 | 32.0 | 39.3 |
| 960 | 1000 | wheel | 95.2 | 214.9 | 111.8 | 48.2 | 162.3 |
| 960 | 1000 | timer | 115.0 | 169.1 | 62.5 | - | - |
| 960 | 100000 | tree | 139.7 | 300.9 | 134.7 | 38.5 | 41.8 |
| 960 | 100000 | wheel | 156.4 | 398.1 | 198.6 | 111.7 | 194.2 |
| 960 | 100000 | timer | 184.0 | 334.0 | 136.3 | - | - |

| Range (s) | Count | Tree held bytes | Wheel held bytes |
| ---: | ---: | ---: | ---: |
| 60 | 1000 | 59160 | 4317184 |
| 60 | 100000 | 6208920 | 18882560 |
| 960 | 1000 | 62736 | 4417008 |
| 960 | 100000 | 6233160 | 28533936 |

Keep the tree. At 100,000 short timers, registration is 2.7 times
faster on the wheel, but at the long horizon all five phases lose.
The long sweep takes 4.6 times as long and held bytes grow by a similar
factor. Even the short sparse workload uses over 4 MiB on the wheel.
Revisit sparse buckets and migration costs before driver integration.
These are single-host storage measurements. They do not compare Tokio
or establish a wake latency bound.

### Finding the next tick

The occupancy query is amenable to direct checking. A masked word gives
the least set bit in the requested range, and the inverse cursor offset
recovers the scheduled deadline. The two ranges start at the cursor,
then cover lower indices on wrap. The query neither consumes occupancy
nor moves the cursor. Consistency between the occupancy array, the
arena and its linked buckets remains an invariant of the Rust wrapper.
A differential test compares the query after every insertion, cancellation
and clock jump with an ordered map. The worst case scans all bitmap words.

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
