# Default I/O driver and worker backend

This records the fixed-core defaults and their measurements. On the [switch rehearsal](task-core-stage2.md), worker placement and `IoDriver` no longer select a backend.

## Runtime

[RuntimeBuilder](../crates/ritsu/src/runtime/builder.rs) selects
`IoDriver::Worker` by default. On Linux and macOS each worker tries to
open its own queue. A setup failure falls back to the reactor thread for
that worker. Other targets do not use worker polling. Check
`Runtime::polling_workers()` instead of assuming that every worker got a
queue. [Runtime::block_on](../crates/ritsu/src/runtime.rs) applies the
same selection to a local executor on the caller; it does not take a
worker place.

To select the process-wide reactor and separate timer thread explicitly:

```rust
use ritsu::{io::IoDriver, Runtime};

let runtime = Runtime::builder()
    .io_driver(IoDriver::ReactorThread)
    .build()?;
runtime.shutdown();
# Ok::<(), std::io::Error>(())
```

The earlier recommendation to keep the reactor thread for `Runtime` was
superseded. See the [decision](decisions/0012-worker-driver.md) and
[driver contract](driver.md). Worker polling does not guarantee lower
latency for every workload or percentile.

## LocalExecutor

[LocalExecutor::new](../crates/ritsu/src/executor.rs) uses the reactor
thread, **not** `IoDriver::default()`. To ask `run_until` to drive I/O,
use `LocalExecutor::with_io_driver(IoDriver::Worker)` and check `polls_io()`.
Calling `tick` alone does not provide that service. See the
[local executor comparison](record/defaults.md#localexecutor).

## Worker backend

[Runtime](../crates/ritsu/src/runtime.rs) uses a mutex-protected inbox per
worker. Stealing is off by default. Enabling it changes which worker can
claim an unstarted job, not the inbox implementation. Embedded and atomic
slots are [past comparisons](decisions/0005-worker-backends.md), not
builder options.

## Evidence

[Full results and method](record/defaults.md), including the limits used
at the time and runs that failed them:

### Limits

[Selection criteria](record/defaults.md#limits)

### Limits applied

[Results against those criteria](record/defaults.md#limits-applied)

### Second run of the worker driver

[Timer regression and replay](record/defaults.md#second-run-of-the-worker-driver)

### Two runs after skipping unneeded looks

[Cost of checking idle queues](record/defaults.md#two-runs-after-skipping-unneeded-looks)

### Workers that fire their own timers

[Timer ownership comparison](record/defaults.md#workers-that-fire-their-own-timers)

### Two runs with timers owned by the worker

[Submission and timer results](record/defaults.md#two-runs-with-timers-owned-by-the-worker)

### What a submission from outside costs

[External spawn measurements](record/defaults.md#what-a-submission-from-outside-costs)

### Two runs with plain sleeps for workers without sockets

[Runs behind the change of default](record/defaults.md#two-runs-with-plain-sleeps-for-workers-without-sockets)

### Atomic slots against the mutex inbox

[Backend comparison](record/defaults.md#atomic-slots-against-the-mutex-inbox)

### Skew

[Results with uneven load](record/defaults.md#skew)

### Memory

[Storage measurements](record/defaults.md#memory)
