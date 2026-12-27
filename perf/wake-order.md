# Bounded wake order experiment

## Invariant before implementation

One owner polls every future. The accepted notification for a task owns
one ready entry, either in a FIFO or in one preferred slot. Duplicate
notifications leave the entry in its original position. A dequeue clears
membership before polling, so a wake during the poll can queue the task
again. A task never moves to another owner. Only a wake of another task
from the currently executing owner poll may take the preferred slot.
Self-wakes and external arrivals go to the tail. A displaced preferred
entry also joins the tail with its original enqueue timestamp.

Let K bound consecutive preferred dispatches and N bound live tasks.
If a FIFO head exists, it is dispatched within K+1 polls. Later arrivals
cannot pass it in the FIFO. A preferred task either runs, moves to the
FIFO tail at the next replacement, or waits for at most one required
FIFO dispatch before preferred dispatch resumes. After displacement it
has at most N-1 predecessors. Hence (K+1)N+1 dispatches bound the wait
for any accepted notification, counting its own dispatch. The bound
requires returning polls and continuous owner service. It makes no
wall-clock guarantee.

The experiment measures queue policy only. There is no change to the
production scheduler, admission path or reactor.

## Method and decision

Keep FIFO for general workloads. The slot is a second variant of the task core
prototype, see the [decision](../docs/decisions/0007-wake-order.md). A preferred slot substantially reduces
the latency of a single active handoff chain, but changes its share of
dispatches. With 32 background tasks and a limit of three the pair takes
75% of all polls. Its share under FIFO is about 3%. Even a limit of one
gives it half of all polls. Background p99 increases in both cases.

The [harness](src/bin/wake_order.rs) uses the same owner, mutex, wake
implementation, coalescing, futures and clocks for every limit. A pair
of Ritsu Notify futures repeatedly wakes its peer. Background futures
wake themselves once per poll. No socket operations or thread migration
occur. Times start at accepted enqueue and end at dequeue. Each trial
warms up for 4,096 polls before measuring 524,288 polls. The policy order
rotates over nine rounds pinned to CPU 2 on a shared Linux host.

[Results](wake-order.csv) below give median per-round percentiles in
nanoseconds and maximum observed dispatch distance for background tasks.
Wall-clock tails include OS preemption. Delay in dispatches isolates the
queue effect. Poll counts are fixed, but the fraction of more expensive
Notify calls changes, so elapsed times are not equal-work throughput.

| Background tasks | Limit | Pair p99 | Background p99 | Background p99.9 | Max dispatches |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 0 | 61 | — | — | — |
| 0 | 1 | 61 | — | — | — |
| 0 | 3 | 61 | — | — | — |
| 4 | 0 | 380 | 420 | 852 | 5 |
| 4 | 1 | 160 | 1,102 | 17,376 | 8 |
| 4 | 3 | 140 | 2,253 | 21,142 | 16 |
| 32 | 0 | 2,794 | 2,874 | 27,331 | 33 |
| 32 | 1 | 150 | 17,075 | 50,246 | 64 |
| 32 | 3 | 140 | 37,106 | 127,542 | 128 |

```sh
cargo +stable test --release --locked --manifest-path perf/Cargo.toml --bin wake_order
cargo +stable build --release --locked --manifest-path perf/Cargo.toml --bin wake_order
taskset -c 2 perf/target/release/wake_order
```

The two queue regressions cover displacement, duplicate notifications,
external arrivals and a continuously active pair. All measured dequeues
check the dispatch bound. This policy comparison is independent of
the production TCP results and does not establish a latency bound on
a worker running arbitrary futures.
