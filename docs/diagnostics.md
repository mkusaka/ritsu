# Task diagnostics

Enable the optional `diagnostics` feature for process counters and named
future hooks. With the feature disabled, Rust removes the diagnostics
module and every instrumentation site at compile time. The hooks use the
existing pin projection dependency. There is no global hook registry.

```rust
use ritsu::{diagnostics::{instrument, snapshot}, LocalExecutor};

let before = snapshot();
let job = instrument("lookup", async { 7 }, |name, event| {
    eprintln!("{name} {event:?}");
});
assert_eq!(LocalExecutor::new().run_until(job), 7);
let polls = snapshot().polls.wrapping_sub(before.polls);
assert!(polls >= 1);
```

## Choosing a measurement

| Counter | Interpretation |
| --- | --- |
| `polls` | Cooperative poll entries across executors, including driver and root polls |
| `budget_yields` | Checkpoints that exhausted a poll budget |
| `explicit_yields` | First polls of `yield_now` |
| `ticket_posts` | Successful ticket publications, including initial schedules |
| `signal_reuses` | Retired separate ticket signals reused with exclusive access |
| `ticket_retirements` | Dispatched ticket jobs retired by completion, cancellation or unwind |

The last three require 64-bit atomic support. Retirement excludes idle
jobs discarded by teardown. Counters use relaxed atomics, wrap at
`usize::MAX` and can reflect different instants. Use wrapping differences
and join workers before comparing final totals. Concurrent unrelated work
also counts. Enabled builds pay the cost of shared increments.

Use `instrument` for individual jobs. Each poll calls the hook first with
`Poll`, then `Pending` or `Ready` if the poll returns. Dropping before
Ready normally sends `Abandoned`, including a never-polled future.
Abandonment is skipped during unwinding. These events describe the
wrapped future. They cannot distinguish rejection from cancellation,
or tell whether its destructor subsequently panics. A hook that unwinds
is disconnected. A separate guard isolates its destructor. A blocking
hook can stall the worker and an abort cannot be caught.

## Checks

The isolated counter test drives a root through a budget yield and an
explicit yield, then reuses a ticket slot. Before wiring the recording
sites it observed zero poll entries where three were required. The hook
tests first observed empty traces. They now cover both local and remote
futures, abandonment and independent callback and destructor failures.

```sh
cargo +stable nextest run --locked -p ritsu --features diagnostics --test diagnostics --test diagnostics_hooks
cargo +stable test --locked -p ritsu --features diagnostics --doc diagnostics
MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --features diagnostics --test diagnostics --test diagnostics_hooks
```

A stable release LLVM IR check on Linux found diagnostics symbols only in
the enabled build. This checks code exclusion, without drawing conclusions
about the throughput of enabled counters on other machines.
