# Can the last worker keep its own deadline?

## Floor and pilot rules, before measurement

One **isolated, serial, actually blocking** 1 ms sleep in a live Linux reactor
needs one entry to relinquish the CPU with a finite timeout, one expiry that
makes the same thread runnable, and two scheduling boundaries (out and back,
possibly via idle). That is one voluntary switch charged to the sleeper, not
two. No peer wake, self-notification or separate timer arm is necessary. A
shared queue still needs a persistent interrupt for a racing publication, not
a write when nothing arrives. This is not a lower bound per timer in a batch,
for a busy runtime, or for spinning. It assumes a vDSO monotonic clock, no
signals and prompt kernel service. [The probe](../perf/sleep_floor.c) measures
the cost of that path, not a universal minimum CPU time. It does no scheduling
or rescue. No thread CPU attribution here; that is a separate experiment.

## What the other schedulers wait for

- [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/time/mod.rs)
  and [Mio 1.2.6](https://docs.rs/crate/mio/1.2.6/source/src/sys/unix/selector/epoll.rs)
  are the baseline lock. Compared with checkout `a5f315c9` (1.55.1), the
  multi-thread worker, parker, time driver and time source match; I/O driver
  changes include ring setup, not used by this probe. One worker wins the
  driver lock; losers sleep on condition variables. A new earliest wheel
  entry can write eventfd even on that worker. A notification return, then a
  timed epoll wait, then wheel expiry and a local runnable need no peer.
  Ceiling the deadline to a tick, then rounding the remaining wait up to
  whole milliseconds, coalesces deadlines but can turn 1 ms into about 2 ms.
- [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/runtime/time.go)
  parks the goroutine **before** resetting its reusable timer. A P checks
  its heap; thieves can check other heaps. One M without a P wins `lastpoll`
  and [blocks to the earliest known time](https://github.com/golang/go/blob/go1.27.3/src/runtime/proc.go).
  An earlier deadline can break that wait via coalesced eventfd or wake an
  idle P. [Linux netpoll](https://github.com/golang/go/blob/go1.27.3/src/runtime/netpoll_epoll.go)
  uses integer ms, truncating longer waits but giving a positive fraction at
  least 1 ms. The heap rechecks time, runs due callbacks and readies Gs; a
  different M can run them. Neither a second wake every time nor a 3 ms
  cooperative-poll rescue guarantee follows. This is source evidence only.
- [Present Ritsu](../crates/ritsu/src/io/worker.rs) has one owner per queue:
  arm timerfd, epoll, expire the ordered due prefix and repoll there. Its
  relief thread cannot move started futures. The [moving base](task-core-idle.md#one-task-and-one-deadline)
  instead covers registration while user code can still block. The timerfd
  is independently advanceable and avoids epoll timeout slack. A direct
  `epoll_pwait2` folds the arm into the wait but permits kernel slack; keep
  timerfd for racing advances and longer waits. Neither fires tasks early:
  check full instants and collect due entries together. Do not round up a
  1 ms request to buy CPU or change the host slack.

## Two rules and their breaking schedules

1. **Defer every worker registration to park** (as in the counts-only
   `ea294dd9` direction). A polls with a foreign waker, then waits for that
   very wake. A 10 ms patrol is nearly 9 ms late. Reject even if counts win.
2. **Only defer the running task's own waker.** Publish the store and hasten
   any incumbent as usual. `will_wake` must identify the actual worker poll;
   A cannot legally repoll itself until it yields. This is the part of Go's
   order that carries over. A foreign registration (even behind an earlier
   self deadline) or renewal needs independent cover. On return try the
   normal queue/offer/token-checked park before running anything else. If
   work, a token, a private bell or a self-wake prevents that, transfer to
   the existing gate first. Commit under that gate before scanning, and
   collect and restore coverage on **every** exit before callbacks. Never
   confuse a transient role with a committed wait. Cancellation can leave
   a harmless extra return.

   A can also enqueue a child and then block, even just after a quiet sample.
   Offer a single movable spawn or wake from the running poll immediately;
   do not solicit B for the single expiry delivered outside a poll. A sleeper
   publishes its bit and rechecks offers; a searcher must finish its search.
   B must expose any remaining movable work before its own potentially
   blocking poll and repeat the rule for a late publication. A busy peer in
   100 µs turns normally needs at most two 1 ms patrols plus turn boundaries,
   not two 10 ms observations. There must be a free worker; if all polls
   block, the lookout can rescue events, not execute a task. OS dispatch,
   visibility, lock progress, callback return and adequate CPU are premises,
   not a wall-time theorem. The [boundary model](../scripts/models/self_wait.py)
   is a schedule check, not a refinement proof.

## Screen

Use `8e048a96` as moving control, present and pinned Tokio, two workers,
three free Ubuntu 24.04 hosts per architecture, stable Rust 1.101.0. Rotate
arms within host, compare matched rounds there before taking architecture
medians. Report missing or invalid comparisons as partial, no outlier cuts.
Predict about 1.1 calls (one wait plus adaptive checks), CPU between the
probe and Tokio and no new per-frame call. Judge separately: ≤2.7 calls
and ≤Tokio CPU per sleep, ≤6.8 calls per HTTP/1.1 request, no worse echo
calls, CPU or p99 versus base, no lost help and every adjusted held p99
≤3 ms. Report lateness after 1 ms at p99 **and maximum** against 100 µs,
including concurrent overload. No freeze, adoption or change of gate.

Dispatch `prototype.yml`, `replacement_pilot=alarm-screen`, `groups=[]`,
`checks=false`. Keep `samples.csv`, placement, environment and raw holds.
Three rounds: 100 warmup and 3,000 measured probe waits, process CPU;
serial untraced child user + system CPU slope 500→3,000, calls separately
with `strace -f -c` 500→1,000. Same counts and CPU method for the pinned
`43cf6c08` HTTP rehearsal with the wait and offer changes ported, not a
public switch. Registration-only is an extra count control. Time a separate
1,000-resume series and populations of 100 and 10,000 tasks released together
(50→500 and 10→60 sleeps/task for CPU, 50→100 and 3→6 for calls; lateness
from the long untraced run). A population is not a promise that 10,000
registrations fit in 1 ms. Include timestamp and sample handling there.
Report nonpositive slopes as unresolved. Five rotated untraced 10 s rounds
per echo cell after 500 ms warmup, 5k single and burst at 64 and 1,000
connections with disjoint load generation and existing `small_load_ok`.
Use all five common rounds or label partial. Three separate moving-pair
counts. For each of two assigned logical CPUs, one CPU and half quota:
200 blocks each for the short child, foreign timer and socket under 100 µs
compute, subtract observed throttling only, require throttle evidence at
half. Reject any lost sample. These are observations, not a proof.
