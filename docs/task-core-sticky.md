# Does moving a connection explain the ARM64 burst miss?

## Before the control

At `744885b6` the shared candidate still calls immediately. In the
[earlier attribution](https://github.com/mkusaka/ritsu/blob/0b61fab5/docs/task-core-arm-burst.md)
the median paired excess was 3,071 cycles/reply on ARM64, despite fewer
instructions. A steal and a different worker at the next poll are different
observations (about 0.38 and 0.50/reply). Removing the haul allocation or
capping one steal did not materially reduce either CPU or migrations.

Run the free Prototype workflow on this branch with `groups=[]`, `checks=false`,
`replacement_pilot=sticky-cost`. Keep the six environment receipts, placements,
raw `perf stat` logs and `samples.csv` files. Three Linux runners per ISA,
official Rust 1.101.0. The two server CPUs share no physical core with the
client. Report SMT siblings separately from distinct physical cores.

1. [Impose placement](../perf/sticky_replay.rs) without changing the work.
   Five 64-byte TCP requests each millisecond on 64 persistent connections,
   in connection order. After the writes, send one start byte to each pinned
   worker. Each poll must read one frame, write one reply and see WouldBlock;
   check every echo and the previous poll worker. Each worker polls 25,000
   times per process. Alternate the worker for every repeat poll (49,936
   changes) versus never (zero). Same task, buffer and socket lifetime, same
   work split in total. No executor, epoll or thief. Compare whole server
   processes including setup and control sockets, not the Python client.
   This is a controlled replica, not a replacement score. Keep at least four
   of five rotated common rounds per host with launch p99 ≤100 µs.
2. [Measure the real cell](../perf/sticky_home.py) with present, Tokio and
   unchanged candidate, three rotated 10 s timing rounds after 500 ms warmup.
   Use `small_load_ok`, 50,000 checked replies, at least 75% close sends and
   launch p99 ≤100 µs. Count separately, without warmup for whole-process
   PMU, and with snapshots for scheduler counts. Use only fully scheduled
   counters. Arm PMUv3 [events 0x03 and 0x17](https://github.com/torvalds/linux/blob/v6.12/include/linux/perf/arm_pmuv3.h)
   are L1D and L2D refills, not evidence of a particular interconnect path.
   Do not treat absent events as zeros or use instrumented times to rank products.

Take medians over common rounds within each host, pair there, then report
median and range across hosts. Predict positive ARM64 cycle and refill deltas
for alternating placement. Require a consistent cost direction on all three
hosts and at least 1,536 extra cycles per change at the median to pursue it
as material (a quarter of 3,071 at 0.5 changes/reply). About 4,200 would be
needed to erase a 2,100-cycle overrun by placement alone. These are scale
checks, not a linear model of the scheduler. Without cycles, compare CPU at
0.46 and 1.26 µs/change respectively using the earlier 0.922 µs gap and
roughly 10 µs baseline. Disagreement or insufficient pairs leaves attribution
open. The real intervention still has to recover its own cost.

## What to borrow

- [Go 1.24.3](https://github.com/golang/go/blob/go1.24.3/src/runtime/proc.go#L6934-L6969)
  can delay stealing `runnext` from a running P by 3 µs when the queue is
  empty. [Tokio 1.55.0](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/worker.rs.html)
  keeps the latest local wake out of the stealable queue, displaces its
  predecessor, and limits consecutive LIFO use. Its [steal](https://docs.rs/tokio/1.55.0/src/tokio/runtime/scheduler/multi_thread/queue.rs.html)
  takes about half. Neither private storage across arbitrary Rust callbacks
  nor sleep with the victim lock is acceptable here.
- [OpenCilk 2.1](https://github.com/OpenCilk/cheetah/blob/opencilk/v2.1/runtime/scheduler.c)
  makes the parent available to a thief while executing the child (work
  first); exposing the child and continuing the parent (help first) would
  put dispatch work on the spawning path. Socket readiness is not a fork/join
  tree. Charging every single wake for sharing is a measurable risk.
- [Folly v2025.06.16.00](https://github.com/facebook/folly/blob/v2025.06.16.00/folly/executors/CPUThreadPoolExecutor.cpp)
  can use a LIFO semaphore on a common task queue; choosing a recent sleeper
  is not choosing the previous poll worker. [Seastar 25.05](https://github.com/scylladb/seastar/blob/seastar-25.05.0/include/seastar/core/smp.hh#L358)
  uses explicit cross-shard submission and [local task queues](https://github.com/scylladb/seastar/blob/seastar-25.05.0/src/core/reactor.cc#L2612).
  That preserves locality but would give up automatic help. [Linux v6.12](https://github.com/torvalds/linux/blob/v6.12/kernel/sched/fair.c#L7345-L7448)
  compares waking and previous CPUs using idle and load signals. Our workers
  are not CPUs, and a short queue says nothing about the current poll's end.

Keep the [publication, patrol and rescue cuts](core-park-proof.md) and the
observation premises (`proof/link-premises`, `aade39b8`, `docs/observation-assumptions.md`)
separate. In particular, the adaptive build has no limited worker watcher.
[0438](task-core-prototype.md#the-look-before-a-sleep) lost immediate help
and reached 7.1–7.4 ms; 0439 repaired a deadline moved by naps. A locality
hint must not certify emptiness, suppress the last offer or move that deadline.
