# Busy workers: what interrupts a queue?

**Keep the current runtime. Do not build another Rust variant or book a paid run.**
In a closed-loop replay, starting the next 50 µs interval **after** delivery
brought p99 down to 597 / 430 µs. Limiting a fetch to 32 gave 672 at eight
and failed the busy-worker check at twelve. Neither clears both **531 / 358 µs** ceilings. Pairs here are 8 / 12 workers,
1,000 connections, 64 bytes. These are predictions, not new timings.

The replay can produce the missing spread even with exact shortest-queue
placement: **in the model, an enqueued request pays for other batches its
worker serves before it gets to the front**. Equal queue lengths don't give workers equal
time to drain them. The archive identifies the size of the spread, not its
unique cause. Get request-linked timestamps before acting on this explanation.

## Measured, re-read from the artifacts

[Run 52362616596](https://github.com/mkusaka/ritsu/actions/runs/52362616596),
Linux arm64, three jobs, ten rounds each. Reproduce from the repository root:

```sh
gh run download 52362616596 -D spread
python3 -B perf/busy_tail.py spread
```

[Script](../perf/busy_tail.py), standard library only. Without `spread` it
uses the archived p99 pair and skips the raw-data checks. Select the usual
closed cell, not injected blocking. Check `counts` and the duplicate own
arm, take medians within jobs then across jobs, choose the lower reference
p99 [before judging shortest](task-core.md#conditions-for-replacing-the-present-core).
The duplicate does not test shortest itself.

| µs unless noted | 8 | 12 |
| --- | ---: | ---: |
| Present / Tokio p99 | 515.1 / 940.0 | 347.1 / 798.75 |
| Shortest `@s1` mean / p90 / p99 | 535.55 / 612.4 / 757.75 | 358.45 / 425.0 / 552.95 |
| Present × 1.03 | 530.55 | 357.51 |
| Shortest minus present mean, paired | 42.1 | 30.95 |
| Excess spread, paired: difference of (p99 − mean) | **204.45** | **170.5** |
| Maximum busiest client fraction, shortest | .588 | .639 |

Pair within round first for the last two differences. Job medians of excess
spread range 196.6–205.05 / 167.5–178.9. This is the same gap as the
[200 / 175 from rounded summaries](task-core-tail.md), not a sum of phase
percentiles. One outstanding request per connection gives a mean near
1,000 / (million replies/s). The server already spends 4.28 / 4.30 CPU µs
per reply. Even the **mean** is just above the p99 target; that is pressure,
not a mathematical lower bound on p99.

**Separate counter windows.** 19.47 / 28.76 replies per delivery, .315 / .318
foreign group pushes per reply and .943 / .970 tasks pushed, despite 0 / .001
steal/level moves per reply. No count of cache misses, socket ownership changes
or events per wait. Mean queue extrema before delivery were 117–124 / 73–89,
not ranks seen by slow requests. `looks` is a [1 ms patrol](https://github.com/mkusaka/ritsu/blob/dad096e5/crates/ritsu-core-proto/src/runtime.rs#L969-L993),
not epoll. If patrols were punctual, 1,000 × `looks` / `batches` gives
86 / 132 worker-µs per delivery. That is longer than a nominal 50 µs attempt
interval. It cannot distinguish missed roles, long turns, or empty fetches.
[CPU accounting](task-core-tail.md#what-the-artifacts-actually-distinguish)
puts 230–282 / 244–275 **ns per reply**, not µs of tail, outside the kernel
in excess of present. Cache traffic could be part of either CPU component.

A scale check, not a substitute for this run: in the six `help.csv` files
from [52438932340](https://github.com/mkusaka/ritsu/actions/runs/52438932340)
and [52453911151](https://github.com/mkusaka/ritsu/actions/runs/52453911151),
`closed-1000-64` had .997–.999 polls/reply and zero full fetches. These are
**two-worker shards**, not shared `@s1`; sampled poll time was off. In the
[early split trial](https://github.com/mkusaka/ritsu/actions/runs/52393059726)
every host's maximum `client_busiest` for `@a4` exceeded .94. Do not transfer
those attractive tails to this cell or rule out client jitter from utilization.

## Source and the old prediction

Read at `dad096e5`: [one accept task](https://github.com/mkusaka/ritsu/blob/dad096e5/perf/baseline/src/bin/server.rs#L281-L300)
already starts every movable connection. The [client](https://github.com/mkusaka/ritsu/blob/dad096e5/perf/multicore/client.rs#L337-L364)
times completion to completion including its own loop. A busy worker
[resets at attempt](https://github.com/mkusaka/ritsu/blob/dad096e5/crates/ritsu-core-proto/src/runtime.rs#L1032-L1062)
after 64 turns or 50 µs, **even on failure**. The winner [releases the role](https://github.com/mkusaka/ritsu/blob/dad096e5/crates/ritsu-core-proto/src/driver.rs#L246-L255)
before callbacks. It [publishes locally, then redistributes](https://github.com/mkusaka/ritsu/blob/dad096e5/crates/ritsu-core-proto/src/runtime.rs#L713-L786).
A worker spending 45 µs on that path can be eligible again after just a few
polls; several winners can be delivering at once. Placement need not follow
fetch order. The [current loop](https://github.com/mkusaka/ritsu/blob/e20b0e64/crates/ritsu-core-proto/src/runtime.rs#L1026-L1062)
retains the clock rule; the measured revision is not today's driver.

**Rerun, not the same arm:**

```sh
(cd perf && python3 -B - <<'PY'
from statistics import mean, median
import queue_model as first, queue_model_loads as loads
for w in (8, 12):
    for opts in (dict(spread='short'), dict(home=True)):
        print(w, opts, mean(first.run(W=w, seed=s, **opts)['p99'] for s in range(1, 4)))
    for place in ('short', 'home'):
        print(w, place, median(loads.run(W=w, seed=s, place=place)['p99'] for s in range(1, 13)))
PY
)
```

The script blobs still match `a688db0d` and `48cb7e45`, respectively.
[First model](../perf/queue_model.py) shortest 480.5 / 314.0, home 483.3 /
317.7. [More loads](../perf/queue_model_loads.py) shortest **483.2 / 316.5**,
home 485.6 / 320.0. **322 did not reproduce.** The [old text](task-core-queues.md#the-cause)
calls 483 / 322 *present*, not shortest. Neither script implements present's
independent drivers. Even `first.run(W=1, conns=n)` at 125, 83 and 84 gave
483.5, 315.6 and 320.0 (same three seeds). No undocumented knob assumed.
The 25 µs client delay is outside `lat`; 3.9 µs turns have independent ±20%
jitter. Placement is instantaneous and the second model charges only .6 µs
plus .05 per foreign group. This makes turns nearly interchangeable.

## Replay: a sufficient explanation, not a trace

Use the same 1,000 circulating requests and 128 limit. Give each worker an
initial random clock phase, retain ±20% poll jitter, and release the shared
role before publishing. One event and one poll per reply; no paid trace
confirms that mapping. Model a 7 µs return trip outside the server, uniform
±50%, inside the measured interval. For scale the [12 / 17 client threads](https://github.com/mkusaka/ritsu/blob/dad096e5/perf/multicore/measure.py#L192-L201)
spend several CPU µs per reply collectively. That does not measure propagation.

Calibrate a **single** budget of 4.29 µs per reply, not two p99 offsets.
Charge .6 per successful look, .18 per event inside the role and .24 after
it, then .4 per foreign destination. Subtract these at the observed rates
from poll cost. The .4 × .316 ≈ .13 approximates shortest's CPU increment
over own. The split is a scenario chosen exploring delivery costs, not a
profile: .18 occupies roughly one third to half of shared-role capacity at
1.87 / 2.79 million/s. Misses reset the clock but cost no extra CPU. Exact
lengths, simultaneous publication at the end of collection, no stale hints,
no cache model, no competing locks, no OS or panic paths. Group time stalls
the winner, not the recipients. The winner reserves its next poll at placement;
64 turns cannot fit in 50 µs at these costs. Results are **in-sample**. Three seeds,
10 ms warmup, 50 ms virtual window. No machine timing.

| Control check | 8 | 12 |
| --- | ---: | ---: |
| p99, median (range), error vs paid | 754 (716–799), −0.5% | 536 (526–580), −3.0% |
| p50 / p90 / p99.9 | 522 / 616 / 895 | 345 / 427 / 669 |
| Events/fetch / missed attempt fraction | 19.8 / .39 | 26.2 / .54 |
| Foreign tasks / groups per reply | .942 / .329 | .968 / .392 |

Both p99 errors pass the 10% screen. **A miss elsewhere:** group frequency
is 23% high at twelve; p99.9 is low against 942 / 709. Miss fractions are
predictions, not recovered counters. Do not extrapolate to CPU improvements.

For the same requests in the **98.9–99.1 percentile band** compare mean
phase durations with all requests, not phase p99s. Median of seed means
per column, µs, so rounded rows need not sum. The script checks the sum
on every exchange. The two queue columns together are runnable wait.

| Workers / sample | Client | Ready to look | Fetch | Return to placement | Other batches while queued | Remaining queue wait | Own poll |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 all | 7.0 | 6.8 | 5.3 | 6.2 | 69.3 | 438.4 | 3.7 |
| 8 near p99 | 7.1 | 6.8 | 6.1 | 7.4 | **283.8** | 441.1 | 3.7 |
| 12 all | 7.0 | 5.6 | 6.2 | 7.5 | 46.5 | 283.6 | 3.7 |
| 12 near p99 | 7.0 | 4.7 | 6.2 | 7.4 | **220.5** | 284.8 | 3.7 |

**In the model, not identified in the run:** concentrating work on fetch winners adds about **215 / 174 µs**
in queue on these paths. Redistribute the entire budget uniformly to polls
(`flat`, still 4.29) and p99 is **550 / 369**, down 204 / 167. A 25 µs
client trip instead yields 723 / 542; reducing the serialized part to .11
at fixed total gives 784 at eight and goes dry at twelve (45 empty turns in
one seed). Neither isolates a physical cost. Correlated
slow polls, host pauses or client delays can replace some of this modeled
wait without contradicting the archive. For example shifting time from
other batches to polls ahead leaves both the completion and the number of
tasks ahead unchanged. Only a joined trace can settle that split.

## How other systems limit the interruption

**Read in source.** These mechanisms inform the test, not a ranking of runtimes.

| Mechanism | What keeps waits short, and the price |
| --- | --- |
| [Tokio](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L767-L848) | Bound consecutive local handoffs and return to the driver on ticks. A local slot improves locality but a stopped worker can hide its contents. Keep Ritsu's public queue and release before callbacks. |
| [smol's executor](https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L990-L1052) | Refill local queues from shared work or steal. Amortizes synchronization, but a refill transfers a group and the shared queue is common traffic. |
| [Go](https://github.com/golang/go/blob/64a77d9b6a53d426970e6464bff714a3fa65ab1b/src/runtime/proc.go#L3553-L3630) | Periodic global fairness and opportunistic nonblocking netpoll before stealing. [sysmon](https://github.com/golang/go/blob/64a77d9b6a53d426970e6464bff714a3fa65ab1b/src/runtime/proc.go#L6728-L6750) can cover a neglected poller, not for free or at our help deadline. |
| [Glommio](https://github.com/DataDog/glommio/blob/8434815962ce0bc161ace1967137213dc2334e4b/glommio/src/executor/mod.rs#L1499-L1532), [Seastar](https://github.com/scylladb/seastar/blob/b17bdd5c0e7f9be0915478e68e3033b2790387c2/src/core/reactor.cc#L2803-L2836) | Local I/O before task queues and cooperative preemption checks, respectively. Pinning keeps a circuit warm, but skew or a blocking handler needs explicit help or partitioning. [Earlier shards](task-core-shards.md) failed light CPU; don't assume locality pays for rescue. |
| Java [ForkJoinPool](https://github.com/openjdk/jdk/blob/7d437136770aeda17c502e32d96f7343755fbc2b/src/java.base/share/classes/java/util/concurrent/ForkJoinPool.java#L202-L227) and [virtual threads](https://github.com/openjdk/jdk/blob/7d437136770aeda17c502e32d96f7343755fbc2b/src/java.base/share/classes/java/lang/VirtualThread.java#L1358-L1386) | Randomized FIFO steals; virtual threads select local FIFO too. Resubmission of continuations permits movement but depends on a suspension boundary and available carriers. |
| [.NET](https://github.com/dotnet/runtime/blob/9835d335c987e335f31e3c6f12a4be79781b64c7/src/libraries/System.Private.CoreLib/src/System/Threading/ThreadPoolWorkQueue.cs#L741-L824) | Local pop, priority/shared work, then steal. Keeps the common path cheap but a busy worker need not search for an older peer task. |
| [Folly](https://github.com/facebook/folly/blob/8d2404d2def7cdaf8d708df40d60dba65b0c50e2/folly/executors/IOThreadPoolExecutor.cpp#L154-L195) and [eRPC](https://github.com/erpc-io/eRPC/blob/de83dab3eab4a0fb19bfc4881c11d4a6b89ff17d/src/rpc_impl/rpc_ev_loop.cc#L6-L34) | Prefer the current EventBase or rotate threads; eRPC checks RX, credits and TX bursts each loop. Locality needs short callbacks; frequent polling consumes CPU. |
| [nginx](https://github.com/nginx/nginx/blob/bf52e2adfa3120b2fcc7dea2fdddd851103249f1/src/event/ngx_event_accept.c#L432-L474), Linux [SO_REUSEPORT](https://github.com/torvalds/linux/blob/f69035c81d74357401522b7e4275fa6d7f482a85/net/core/sock_reuseport.c#L541-L622) and [EPOLLEXCLUSIVE](https://github.com/torvalds/linux/blob/f69035c81d74357401522b7e4275fa6d7f482a85/fs/eventpoll.c#L1558-L1595) | Reordering exclusive accept registrations fights first-waiter bias at the cost of re-registration. Hash selection distributes new flows, exclusive wake reduces herds. Neither redistributes established requests in this closed loop. |

**Reported by the authors, not run here:** [Shenango §4](https://www.usenix.org/system/files/nsdi19-ousterhout.pdf)
checks persistent backlog every 5 µs on an IOKernel core; [Caladan §3](https://www.usenix.org/conference/osdi20/presentation/fried)
reassigns cores using interference signals and specialized kernel support.
[Shinjuku §3](https://www.cs.columbia.edu/~kkaffes/papers/shinjuku-nsdi19.pdf)
uses centralized dispatch and fast interrupt preemption; [Concord §3](https://marioskogias.github.io/docs/concord.pdf)
uses compiler-inserted checks to reduce that cost. [ZygOS §4](https://marioskogias.github.io/docs/zygos.pdf)
keeps flow ownership but exposes events to idle thieves, paying for cross-core
handoff and sometimes interrupts. No idle thieves in the target case, no
reserved scheduler CPU, and arbitrary Rust polls cannot be interrupted safely.

**Prior experiments checked.** [Help cost](https://github.com/mkusaka/ritsu/blob/1d907354/docs/price-of-help.md)
and [direct handoff](https://github.com/mkusaka/ritsu/blob/9e8e53df/docs/direct-handoff.md)
concern small loads; [one clock](https://github.com/mkusaka/ritsu/blob/f2f178de/docs/lookout-watch.md)
hurt blocked-worker p99 in the [repeat](research-light-load.md#one-lookout-clock-for-sleeping-workers).
[Calling a second helper](https://github.com/mkusaka/ritsu/blob/2b4d9fb1/docs/offer-wake.md)
and [checking the sleep bit first](https://github.com/mkusaka/ritsu/blob/650e209f/docs/light-load-round-3.md)
need sleepers. There were none in the usual shortest counter cells. Leave
those rules, [rescue](task-core-blocked.md), and the [publication boundary](research-scheduler.md)
alone. Unlike [rule 4](task-core-balance.md#run-2-the-result), do not remove
the elapsed-time trigger or introduce a private batch (decision 0164).

## Two executable alternatives, ranked by valid coverage then p99

1. **Reset on delivery end** (`end`). Replace the winner's start-based clock,
   not the 64-turn guard or failed-attempt reset. Predicted 597 / 430,
   **67 / 73 µs over** parity. One clock read per win; no new task state.
   Sleeping waits and patrol remain independent. No expected singleton CPU
   saving; a burst or timer just behind a long delivery can wait longer.
   Recheck clock progress, watchdog independence, timer service and the
   leave-before-callback path; no new poll right. **Cheapest rejection:**
   drive one runnable worker with fixed 4 µs turns, another blocked. After
   44 µs delivery and readiness at 45, the old worker looks at 52, the new
   at 96. That extra 44 µs can defeat a short-load win. Reject the proposed
   mechanism if matched-depth near-tail waits do not spend at least half
   their excess in other batches. Do not lengthen rescue to pay for it.
2. **One haul per fetch** (`cap32`, already runnable as `@s1:b32`). Replace
   the independent 128-event allowance by the 32-task haul size, not a new
   dynamic threshold. At eight, 672 is **142 µs over**. At twelve the raw
   473 is **not admissible**: seed 2 entered the dry path 7,155 times. Even
   the other seeds gave 473 and 469. Doubling to 64 still went dry at eight
   (57 times, seed 3). Report the worst dry count, not the median zero.
   Revisit decision 0105 only because those waits returned 6–9, not 19–29.
   In replay 12% / 52% of fetches now fill. The invalid twelve-worker case
   illustrates the risk: mean ready-to-look rises from 5.6 to 44.3 µs.
   Little effect on singles; more syscalls for bursts.
   No queue proof change; check eventual redelivery of undispatched edges,
   timers and all-blocked rescue with a small buffer. **Cheapest rejection:**
   compare `@s1:b32` to `@s1` on free runners. A burst of 33 distinct ready
   sockets already needs a second fetch. No tail saving with frequent full
   buffers or any confirmed guardrail loss rejects it. Few full buffers on
   two workers say nothing about twelve.

### Attempts to break them

Model p99 µs (start → end / cap32 **within each cell**). The script's `dry`
counts turns that need an approximate empty-queue path. Do not judge those
cells. No stuck-peer exclusion, patrol help or sleeping in this stress model:
these are exposure tests, **not measurements or guarantees of rescue**.

| Attack | 8 | 12 |
| --- | --- | --- |
| Cut .35 µs off every poll, nearly the entire CPU gap | 708 → 555 / 618 | 555 → 408 / dry |
| All 1,000 initially queued at worker zero, then ordinary stealing on empty | 731 → 596 / 678 | 531 → dry / dry |
| Extra 1–5 ms in one poll per 2,000 on average | 4,800 → 4,806 / 4,761 | 4,241 → 4,264 / 4,267 |
| Worker zero stops for 2 ms every 10 ms | 776 → 606 / 685 | 555 → 433 / 475 |
| Two workers each get half a CPU | 1,319 → 1,264 / 1,319 | dry → dry / dry |

The strongest counterexample is **unequal polls**: the end reset no longer
helps either cell and eight-worker p99.9 goes from 5,662 to 6,610 µs. The
most favorable attack on the rejection, giving back .35 µs for free, still
misses both ceilings for the leader. One accept task is already the measured
case, distinct from forcing initial queue skew. The half-CPU model dilates
service, not wall deadlines; it does not simulate arbitrary descheduling.

### What would change the decision

First use free Linux hosts, three each x64 and arm64, architectures separate,
rotating five rounds, two workers, same references and duplicate `@s1:h32`.
Require successful checks, all replies, ≥3 valid common pairs/host, stable
rate, ≤100 µs single-launch p99, duplicate within 3% on **each** host per
metric. Pair before taking host medians. Missing client peak or >90% busy
makes a closed result diagnostic only. Reject CPU or p99 >1.03× control,
throughput <.98×, any safety/isolation failure, lone-child p99 >1 ms or
all-blocked socket/timer maximum >20 ms. Don't use a passing average to
excuse a failing load. No change to [replacement gates](task-core.md#conditions-for-replacing-the-present-core).

For attribution, join by connection and ordinal, including immediate reads:
client completion, next send, fetch start/return and batch position, first
publication and final placement, Begin, write, client receive. Record last,
delivering and next worker, missed roles, full returns and on/off-CPU time
inside that queue wait. Measure counter overhead against a plain duplicate.
Reject the explanation if slow requests spend the excess before publication
or after write, or equally deep queues do not show extra driver time. Existing
[histograms](task-core-metrics.md) cannot do this join. Do not infer speed
from a local model or a saturated client.
