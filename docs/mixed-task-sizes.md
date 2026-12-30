# Short replies behind long polls

**Keep FIFO by default. Only test one deferral for a task that was slow
last time.** With eight workers and repeatable costs, short p99 fell from
1,985 to 835 µs in a ready-burst model. Shuffle the costs and it rose from
1,925 to 1,940. On one worker, a bad prediction put a 5 µs reply behind
20 ms of work. No scheduling hint makes an arbitrary Rust poll interruptible.

## What gets the next small reply through?

Read the three waits as **100 µs / 10 ms / endless**, starting just as the
long turn starts, excluding the reply itself. `full` = **100 µs / 10 ms /
never**. `peer` = a free eligible worker can start it in all three cases;
without one, full. `cut` = earlier of return and next effective yield or
preemption, including for an endless loop only if that mechanism works.
These are inferences about one blocker, not measured limits. Links pin
source unless marked † (paper, authors' account).

| Mechanism | Who | Needs | Small reply pays | Wait for that blocker | New core? |
| --- | --- | --- | --- | --- | --- |
| Publish and steal | [smol][smol], [Rayon][rayon], [Cilk†][cilk], [Taskflow][tf], [OpenMP][omp] | Independent jobs | Queue, possible migration | peer | Yes, movable only |
| Latest wake; lend core before blocking | [Tokio][lend] [LIFO][slot] | `block_in_place` for handoff | Slot check; thread on block | Private: full; marked: peer | No private slot by default |
| Charge operations or VM reductions | [Tokio][coop], [BEAM][beam] | Participating calls or VM | Budget check | cut; foreign code full | 64 [operations](task-core-prototype.md#budget) |
| Split pipelines into pieces | [HyPer†][hyper], [Umbra†][umbra], [DuckDB][duck] partial mode | Resumable pipeline | Dispatch per piece | cut at piece boundary | No automatic split |
| Group shares, priority, quota | [Scylla][scylla]/[Seastar][sea], [FoundationDB][fdb], [TBB arenas][tbb], [Chromium sequences][seq] | Group or priority, return/yield | Queue choice, accounting | full within a turn | No classes |
| Move slow repeats down | [TiKV unified reads][tikv] / [YATP][yatp] | Task history, no size label | Clock, level lookup | Can pass queued work; full once running | Trial only |
| Reserve capacity by size or type | [SITA-E†][sita], [Perséphone†][pers] | Known size or classifier | Routing, idle capacity | peer if separated; miss: full | No |
| Offload or isolate | [libuv][uv], [Node][node], [Deno][deno], [BEAM dirty NIFs][dirty], [workerd][workerd] | Recognized job or separate worker/isolate | Handoff, message or lock | peer; same serial isolate: full | Explicit blocking jobs only |
| Limit query width | [ClickHouse][click], [PostgreSQL][pg] | Parallel plan | Slot or worker admission | peer if capacity left | Scope limits, not CPU slots |
| Replace blocked capacity | [Kotlin IO][io] [permits][kt], [Chromium groups][groups] [MAY_BLOCK][may], [GCD][gcd] QoS/overcommit | Dispatcher, blocking scope or queue policy | Permits, possible extra threads | peer after compensation; serial queue full | No automatic replacement |
| Adapt worker count | [.NET hill climbing][hill] and [starvation gate][gate], [Shenango†][shen] | Backlog/progress; host allocator for Shenango | Samples, contention | full until a peer appears | Lookout serves events, not polls |
| Preempt managed code | [Go sysmon][go] and [safe points][safe] | Runtime/compiler support | Monitor and interruption | Usually full / near slice / cut if safe | No |
| Microsecond interruption | [Shinjuku†][shin], [Concord†][con], [LibPreemptible†][libp] | Interruptible contexts or compiler checks | Checks, interrupts, saved state | cut if supported | No |

**Source distinctions.** Tokio's slot is local; on the multi-thread path
it evacuates the slot before lending the core. Kotlin's elastic IO views
share the scheduler; a blocking task releases a CPU permit. Chromium's
[task trait][trait] is not the [blocking observation][obs]; its shared
worker groups can raise capacity, whereas a sequence manager chooses a
queue on one thread. QoS is not another thread on a serial queue. libuv
caps its internal slow-I/O class, not arbitrary callbacks. Node [recommends
pooling][nodepool] CPU workers; Deno can start a thread; workerd's isolate
lock serializes entry, not a promise of a thread per request. .NET measures
completions for throughput, checks dequeue progress separately and also has
[explicit blocking notification][notify]. Go's 10 ms is a preemption request
threshold, not a deadline; it can also reclaim a processor in a syscall.

**Reported, not reproduced.** HyPer dispatches morsels; Umbra can bundle
morsels and tune task size. SITA-E equalizes expected work across intervals;
Perséphone's DARC can leave workers idle rather than admit another long
request. Shinjuku interrupts; Concord inserts cooperative checks;
LibPreemptible uses user interrupts. Shenango's 5 µs is a core allocation
interval, not a request quantum ([congestion test][cores]). None supplies a
safe suspension point inside an ordinary Rust future holding a lock.

**Reproduced as behaviour, not speed.** `cargo +stable test --locked
--manifest-path perf/baseline/Cargo.toml -p baseline --test mixed_tasks --
--nocapture` runs [three checks](../perf/baseline/tests/mixed_tasks.rs).
Tokio 1.55.0 returned Pending after 128 receives with 256 messages buffered;
on a one-worker runtime a child ran on another thread inside the parent's
`block_in_place`. With smol 2.0.2 / async-executor 1.14.1, a second ticker
ran a published child while the first was stopped. This is why a budget
helps cooperating loops and why queued work must remain visible; none of
these tests shows rescue of an unmarked running poll.

## Why not repeat the previous experiments?

Use the [shared prototype](../crates/ritsu-core-proto/src/runtime.rs) at
`e20b0e64`, not today's shipping runtime or the sharded branch. Its [lookout](task-core-blocked.md)
can deliver events with all workers blocked but cannot poll a neighbour.
Pinned tasks depend on their owner. Help for movable work aims at about
1 ms with a free sleeper, not a bound with busy workers or stuck callbacks.

- [Equal depths](task-core-tail.md) still left 758/553 µs p99 vs 515/347
  at 8/12 workers. [Fixed homes](task-core-queues.md), [sticky event
  ownership](task-core-balance.md) and [shards](task-core-shards.md) did
  not solve both tail and CPU. Instead vary service order *within* one lock.
- [Offer during search](https://github.com/mkusaka/ritsu/blob/2b4d9fb1/docs/offer-wake.md)
  could double calls on pairs; [bit first](https://github.com/mkusaka/ritsu/blob/650e209f/docs/light-load-round-3.md)
  saved a post-wait check, not a running turn. No private staging (0164,
  0231), extra call per publication (0095), LIFO shortcut (0101) or longer
  patrol. The [price sweep](https://github.com/mkusaka/ritsu/blob/1d907354/docs/price-of-help.md)
  predates a [socket fix](https://github.com/mkusaka/ritsu/blob/9e8e53df/docs/price-of-help.md).
- **Recomputed from archived CSVs**, not new timings: pair `blocked-worker`
  `p99_us` by host and round, median of ratios per host then median of three.
  [Direct handoff repeat](https://github.com/mkusaka/ritsu/actions/runs/52659064092)
  `lookout.csv`, tip / `+d65a1fdb`: 1.116× x64. [10 ms lookout](https://github.com/mkusaka/ritsu/blob/f2f178de/docs/lookout-watch.md)
  `any.csv`, watch / lazy: [62.647× x64](https://github.com/mkusaka/ritsu/actions/runs/52724243859),
  [13.735× ARM](https://github.com/mkusaka/ritsu/actions/runs/52724250076).
  See [validity limits](research-light-load.md). Do not trade slower help
  for fewer clock reads. Neither adaptive intervals nor replacement gates
  are arms here.

## Replay rules fixed before running

Test two replacements for local movable FIFO behaviour, not a change to the
[replacement conditions](task-core.md#conditions-for-replacing-the-present-core).
Keep the independent patrol: neither hint can catch a first or endless poll.

- **Pass**: a movable head whose previous poll took at least 100 µs goes to
  the tail once if its next neighbour is unmarked. Take that neighbour now.
  Clear the mark on deferral, not on transfer. This makes a temporary slow
  lane in the same queue, with no new queue to drain or search.
- **Give**: before such a head runs, send the oldest half of those behind
  it (round up, cap 32) to the shortest other live queue, ties by index.
  This shifts work before the stall rather than waiting for an idle thief.
- Use 20 seeded simultaneous bursts of 1,000 movable tasks, round-robin
  outside placement, 8 and 12 workers. Also stress 8,000 on eight workers.
  Exact mix each time: 950/49/1 per thousand at 5/200/20,000 µs. Compare
  repeatable previous polls with shuffled lengths on the same task IDs,
  no history, and equal 5 and 200 µs turns. No input from the next poll.
  Compare short completion p99, other-class p99, last finish, moves and
  deferrals against the current new core and an ideal lower bound. No host
  timings. Also charge a hypothetical 100 ns per trial poll as sensitivity.
- Predict pass helps more than give when lengths repeat; demand ≥10% lower
  short p99 on both 1,000-task widths to support the prediction. Reject a
  general win if any class p99 or drain grows >3% in any control or stress
  case. Lost, repeated or impossible completions invalidate the replay.
  No inference of CPU or adoption from model time.

## What the replay shows

`python3 perf/mixed_tasks.py` ([source](../perf/mixed_tasks.py), seed 17).
All queues ready before turn one, no new arrivals. Pop FIFO, search peers
cyclically and [take the oldest half](../crates/ritsu-core-proto/src/runtime/queue.rs)
rounded up to 32 at most. Every 32 turns check the 1 ms patrol, take from
unchanged peers and level the first progressing one above twice own depth
plus 16. Time ties by worker index. Empty workers search instantly, with
perfect publication and no cost for locks, transfer, events or wakeup.
No sockets, pinned tasks, cancellations, cache effects or host delays.
A model of the ready path, not a simulator of the full runtime. The previous
sample is supplied separately, never learned from the turn being selected.

Nearest-rank p99 from ready to completion in µs pooled across bursts, no
tax. Ideal for the short class alone: if `k = ceil(.99 × short count)` in
one burst, no schedule finishes k before `5 × ceil(k / workers)`. Serving
shortest first attains it; not a simultaneous bound on the other classes.

| Workers × tasks, history | Ideal short | FIFO | Pass | Give |
| --- | ---: | ---: | ---: | ---: |
| 8 × 1,000 repeat | 590 | 1,985 | 835 | 1,970 |
| 12 × 1,000 repeat | 395 | 1,230 | 600 | 1,235 |
| 8 × 1,000 changing | 590 | 1,925 | 1,940 | 1,950 |
| 12 × 1,000 changing | 395 | 1,210 | 1,220 | 1,225 |
| 8 × 1,000 cold | 590 | 1,985 | 1,985 | 1,985 |
| 8 × 1,000 inverted labels | 590 | 1,985 | 1,995 | 1,965 |
| 8 × 8,000 repeat | 4,705 | 31,015 | 21,650 | 32,095 |
| 1 × 1,000 repeat | 4,705 | 34,470 | 24,600 | 34,470 |
| 8 × 1,000 all short | 620 | 620 | 620 | 620 |

With repeatable costs pass saved 58% / 51% at 8 / 12, not just a change
in who paid for the last turn: at eight the 200 µs p99 was 2,140 → 2,005
and 20 ms p99 21,745 → 21,775 (only 20 samples, effectively max). Moves
fell from 5,407 to 324 across 20 bursts; give made 25,738. At 8,000 pass
raised p99 drain from 49,855 to 51,180; give missed the 3% short guard.
All 200 µs: 24,800 at eight for all arms but give made 485,100 transfers
vs none. Charge 100 ns and both candidates' all-short p99 becomes 632.4
(+2%); pass still gives 843.9 on the repeat mix. This is a sensitivity,
not a clock-cost measurement.

**Strongest refutation:** `previous=[200,5]`, next `[5,20000]`, one
worker. Pass makes the first short finish at 20,005 instead of 5. Replace
that second poll with an endless one and it never runs. One deferral is
not a time bound. Even correct predictions can delay a long task by every
queued neighbour. The rarest 0.1% consumes 20,000 of 34,550 µs per
thousand (58%); looking only at overall p99 can hide starvation.

## What ran in the core

`cargo +stable test --locked -p ritsu-core-proto --features lazy-role,short-pass
--lib short_pass -- --nocapture` runs the real worker and poll path with
only the [hint clock](../crates/ritsu-core-proto/src/runtime/short_pass.rs)
scripted. Four tests on one worker, stable 1.101.0, no speed measurement:

- Two instances of one future type, 200 and 5 µs, both self-waking: poll
  order starts `0 1 1 0`. Change lengths from 100/99 to 5/20,000: order
  `0 1 1 0 0 1`. The bad prediction really inverted service; the next
  sample reversed the decision. This is the counterexample above, not
  evidence that the production clock predicts correctly.
- One long against 15 short self-waking streams, then the reverse: all 16
  got 65 turns, successive positions at most 32 apart. Finite tests, not
  starvation freedom. On a fixed FIFO new arrivals cannot repeatedly
  bypass the same head: a deferral consumes its mark until another poll.
  Migration can change positions, and a blocked turn need never return.
- Ten equal streams at 5 and again at 200 µs kept FIFO. Counted **2,010
  hint clock reads** for 1,000 Pending plus ten Ready polls in each run.
  Source cost per movable Pending: two reads, one relaxed flag store;
  Ready needs only the first read. A lone runnable has no flag lookup;
  a contended short head needs one relaxed load, a slow one two. One
  `AtomicBool` per header, no new queue lock, allocation or timer. No CPU
  estimate from the count. Off by default, no new public method.

**Safety and proof boundary.** [Pending](../crates/ritsu-core-proto/src/task.rs)
records a hint before releasing the right. A stale or adversarial sample
may affect order only. No type map, cross-client training, change of scope,
charge, admission, pinning, Begin or cancellation. An attacker can still
alternate costs or use fresh tasks; this is not tenant isolation. Under the
same worker lock, only an actual movable FIFO pop can exchange its result
for the next entry; the vacated space pays for the append. No extra user
callback, destruction or private staging. The lookout, sleep recheck,
patrol and pinned alternation stay. A queued cancellation can be delayed.
The [coverage ledger](proof-gaps.txt) names both new unproved operations:
`pending` updates the hint and `select` must preserve the multiset of the
queue plus the selected right. Require a production proof of that permutation
and a progress argument across steals before promotion. Existing proofs and
a frozen model clock do not prove either. Any FIFO contract regression,
lost wake, unbounded bypass or isolation failure stops the trial.

## Ranked choices and what would change them

1. **Keep FIFO; screen one pass only for repeatable work.** It needs no
   annotation. A first long poll still wins the worker and wall time can
   include descheduling. Reject even this use if the busy-worker screen
   below misses its prediction or fails a guard. Never replace FIFO based
   on the favourable replay; require the same result on changing traces.
2. **Give neighbours first: drop.** It moved work to short queues, not
   necessarily to fast workers. Reopen if traces of a free, non-searching
   peer at predicted stalls show ≥10% lower short p99 with no more transfers
   than FIFO. No extra wake for every enqueue.
3. **Class by future type: drop.** One echo loop can serve both costs.
   Reopen only if held-out per-scope type histories beat the per-instance
   trial by ≥10% short p99 including cold starts, with bounded memory and
   no cross-tenant influence. A trusted application tag is a different API.
4. **Own workers for long tasks: keep explicit offload only.** One reserved
   worker out of eight cannot absorb 58% of the work near saturation. Reopen
   if a fixed total pool improves short p99 ≥10% without growing the long
   backlog, losing >3% equal-work throughput or stranding a mislabeled task.
5. **Extra threads: not for poll variance.** No clock distinguishes compute
   from blocking. Reopen for all-blocked progress only if a bounded spare
   passes the [50 ms stall and compute controls](task-core-blocked.md#part-2-spare-workers-for-tasks)
   (other p99 ≤25 ms, throughput loss ≤3%), with a limit, safe retirement
   and no work escaping its scope. Hostile endless code needs a process.

## Free screen fixed before CI

Use a pushed trial ref, never main. This is a falsification screen, not
permission to replace the [core](task-core.md#conditions-for-replacing-the-present-core).

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref research/mixed-task-sizes \
    -f runner="$runner" -f groups='["any"]' -f hosts='[1,2,3]' \
    -f runtimes=ritsu,tokio,proto-lazy,proto-lazy@w2,proto-lazy-pass,proto-lazy-pass@l0 \
    -f only='closed-64-64|closed-1000-64|paced-64|even-paced|single-5000(-64)?|busy-worker|blocked-worker|one-long-in-2000?' \
    -f workers=2 -f rounds=5 -f window=10000 -f checks=true
done
```

Stable 1.101.0. Use `baseline-any-N/any.csv`, paired by scenario, round
and host. `@w2` duplicates lazy; `@l0` removes busy levelling to see if the
new rule can retire one. Check both trials against lazy independently.
Three hosts per architecture, median of paired ratios within host then
median across hosts, architectures separate. Reject failed or incomplete
runs, fixed-rate pairs >1% apart, singles launch lag p99 >100 µs or closed
client CPU ≥1.8 of two. Fewer than three valid rounds per host or duplicate
outside 0.97–1.03 on any host for the metric makes it inconclusive.

- Prediction: ≥10% lower **reply p99 beside the repeating 100 µs job**
  (`busy-worker`) on both architectures. Spikes are irregular, not the
  replay mix. A worker can steal the job or the poll may be shorter than
  the threshold; neither excuses a miss. The screen cannot establish job
  progress from echo rates alone; require matched background completions
  in a follow-up before crediting a win.
- No p99 regression (3% equivalence), including blocked and both spike
  cells. Require CPU/reply ≤1.03×, closed replies/s ≥0.97×, no settled
  idle wakes, rescue p99 about 1 ms (≤1.1 ms and ≤1.03× control), all-blocked
  socket/timer tests within 20 ms and all checks passing. The counts job
  runs on x64; do not infer ARM rescue from it. A clean screen still needs
  the better-reference targets, 8/12-worker evidence, security review,
  proof and soak. No paid dispatch now.

[smol]: https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L352-L360
[rayon]: https://github.com/rayon-rs/rayon/blob/v1.10.0/rayon-core/src/registry.rs#L827-L890
[cilk]: https://doi.org/10.1006/jpdc.1996.0107
[tf]: https://github.com/taskflow/taskflow/blob/v3.8.0/taskflow/core/executor.hpp#L1253
[omp]: https://github.com/llvm/llvm-project/blob/llvmorg-19.1.7/openmp/runtime/src/kmp_tasking.cpp#L3228
[lend]: https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L481-L509
[slot]: https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L1374-L1405
[coop]: https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/task/coop/mod.rs#L115-L117
[beam]: https://github.com/erlang/otp/blob/OTP-27.3/erts/emulator/beam/erl_process.c#L57
[hyper]: https://doi.org/10.1145/2588555.2610507
[umbra]: https://doi.org/10.1145/3448016.3457260
[duck]: https://github.com/duckdb/duckdb/blob/v1.2.1/src/parallel/pipeline.cpp#L39-L51
[scylla]: https://github.com/scylladb/scylladb/blob/scylla-6.2.0/main.cc#L827-L835
[sea]: https://github.com/scylladb/seastar/blob/ec5da7a606ddf9f561996f3e8b7f64a72dbc883b/src/core/reactor.cc#L1004-L1034
[fdb]: https://github.com/apple/foundationdb/blob/7.3.63/flow/Net2.actor.cpp#L1734-L1775
[tbb]: https://github.com/uxlfoundation/oneTBB/blob/v2022.0.0/include/oneapi/tbb/task_arena.h#L113-L146
[seq]: https://github.com/chromium/chromium/blob/134.0.6998.35/base/task/sequence_manager/task_queue_selector.cc#L65
[tikv]: https://github.com/tikv/tikv/blob/v8.5.0/src/read_pool.rs#L172
[yatp]: https://github.com/tikv/yatp/blob/793be4d789d4bd15292fe4d06e38063b4ec9d48e/src/queue/multilevel.rs#L1-L10
[sita]: https://www.cs.cmu.edu/~harchol/Papers/tools.pdf#page=6
[pers]: https://www.cis.upenn.edu/~linhphan/papers/sosp21-persephone.pdf
[uv]: https://github.com/libuv/libuv/blob/v1.50.0/src/threadpool.c#L43-L108
[node]: https://github.com/nodejs/node/blob/v22.14.0/lib/internal/worker.js#L215
[nodepool]: https://github.com/nodejs/node/blob/v22.14.0/doc/api/worker_threads.md#L16-L55
[deno]: https://github.com/denoland/deno/blob/v2.2.0/runtime/ops/worker_host.rs#L192-L204
[dirty]: https://github.com/erlang/otp/blob/OTP-27.3/erts/doc/references/erl_nif.md#L429-L444
[workerd]: https://github.com/cloudflare/workerd/blob/v1.20250214.0/src/workerd/io/worker.c++#L2284-L2319
[click]: https://github.com/ClickHouse/ClickHouse/blob/v25.3.1.2703-lts/src/Common/ConcurrencyControl.cpp#L179-L195
[pg]: https://github.com/postgres/postgres/blob/REL_17_3/src/backend/access/transam/parallel.c#L569-L642
[io]: https://github.com/Kotlin/kotlinx.coroutines/blob/1.10.2/kotlinx-coroutines-core/jvm/src/Dispatchers.kt#L32-L49
[kt]: https://github.com/Kotlin/kotlinx.coroutines/blob/1.10.2/kotlinx-coroutines-core/jvm/src/scheduling/CoroutineScheduler.kt#L74-L89
[groups]: https://github.com/chromium/chromium/blob/134.0.6998.35/base/task/thread_pool/thread_pool_impl.cc#L86-L102
[may]: https://github.com/chromium/chromium/blob/134.0.6998.35/base/task/thread_pool/thread_group.cc#L32-L49
[trait]: https://github.com/chromium/chromium/blob/134.0.6998.35/base/task/task_traits.h#L164
[obs]: https://github.com/chromium/chromium/blob/134.0.6998.35/base/task/thread_pool/thread_group_impl.cc#L78-L88
[gcd]: https://github.com/swiftlang/swift-corelibs-libdispatch/blob/swift-6.0-RELEASE/src/queue.c#L2666-L2700
[hill]: https://github.com/dotnet/runtime/blob/v9.0.0/src/libraries/System.Private.CoreLib/src/System/Threading/PortableThreadPool.HillClimbing.cs#L171
[gate]: https://github.com/dotnet/runtime/blob/v9.0.0/src/libraries/System.Private.CoreLib/src/System/Threading/PortableThreadPool.GateThread.cs#L108-L131
[notify]: https://github.com/dotnet/runtime/blob/v9.0.0/src/libraries/System.Private.CoreLib/src/System/Threading/PortableThreadPool.Blocking.cs#L32
[shen]: https://www.usenix.org/system/files/nsdi19-ousterhout.pdf
[cores]: https://github.com/shenango/shenango/blob/09cdab31ef0f755799c1461c2adb4aa9d20d6a00/iokernel/cores.c#L687-L733
[go]: https://github.com/golang/go/blob/go1.24.0/src/runtime/proc.go#L6089-L6310
[safe]: https://github.com/golang/go/blob/go1.24.0/src/runtime/preempt.go#L7-L32
[shin]: https://www.cs.columbia.edu/~kkaffes/papers/shinjuku-nsdi19.pdf
[con]: https://dslab.epfl.ch/pubs/concord.pdf
[libp]: https://www.cs.columbia.edu/~kkaffes/papers/libpreemptible-hpca24.pdf
