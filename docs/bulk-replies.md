# What costs CPU for a 16 KiB reply?

Start with kernel work, not the size of the application buffer. Across all
20 x64 reuse samples per host at `b9475bd4`, median kernel shares of server
CPU (`cpu_kernel_us / cpu_us`) were 93%, 92% and 93%; servers used 1.98–2.00
CPUs. This includes invalid rounds: a clue, not a comparison. The [client
screen](task-core-shards.md#client-screen-result) cannot rank servers or settle
[condition 3](task-core.md#conditions-for-replacing-the-present-core) at 8 and 12 workers.

## What the servers do

In [server.rs](../perf/baseline/src/bin/server.rs) each connection keeps one
zero-initialized 16,384-byte vector for its lifetime (15.625 MiB across 1,000).
All three ask for the entire remaining suffix, change byte zero and echo the
same storage. One full receive and one full send suffice. A short transfer
advances the cursor; a blocked write waits, retaining the unsent suffix. No
next request is read until the write completes. The send can reuse cache lines
just filled by the receive; suspension, migration and intervening peers can
cool those lines. Client reuse does not shrink this server working set.

Expected Linux steady path after a full frame, next request not yet ready:

| Server | Empty receives before sleeping | Max events/wait; busy I/O check | Cooperative budget |
| --- | --- | --- | --- |
| Ritsu, round-robin owners | 2: miss, subscribe, retry | 256 per owner; 255 turns or 50 µs | 64 checkpoints per poll |
| `proto-lazy`, movable tasks | 1: clear readiness and wait | 128; 64 turns or 50 µs | 64 units, charge completed I/O |
| Tokio 1.55.0, shared driver | 1: clear readiness and wait | 1,024; 61 ticks | 128 units per budget |

These are limits, not counts of distinct connections served. See Ritsu
`io/{worker,readiness,transfer}.rs`, prototype `runtime.rs`, `source.rs` and
`split.rs`, Tokio `runtime/builder.rs`, `task/coop` and `io/poll_evented.rs`.
The latter two servers can clear readiness on eligible short TCP transfers.
Back-to-back requests may avoid misses; two full operations rarely exhaust a budget.
`32bb759c` saves redundant native `PollRead` repoll misses, not this Ritsu
`read_exact` → `Transfer` → async `read_with` subscription retry.

[Existing counts](https://github.com/mkusaka/ritsu/actions/runs/52554814218)
from `prototype-counts` before the later tracing failure: idle 64-byte echo
medians in table order were 2.95 / 1.97 / 1.97 `recvfrom` and 1.00 `sendto`
each. They support the miss model, not a measurement at 16 KiB.

## Ranked predictions, not results

1. **Batching and wakeups.** Both cores take smaller batches than Tokio.
   Predict ≥20% fewer events per nonempty wait, more waits per reply and
   ≥10% more event plus sleep/wake CPU per reply. Similar costs weaken this.
2. **TCP copy locality.** With similar successful call counts, predict ≥10%
   more network CPU and cache misses per reply on both cores, with copy
   functions prominent. Equal copy costs argue against cold buffers; generic
   cache misses alone cannot locate them.
3. **Extra calls.** Expect about one more receive EAGAIN per Ritsu reply,
   not per prototype reply. That alone cannot explain a shared gap. If either
   direction exceeds 1.10 calls minus EAGAIN per reply, suspect fragmentation;
   extra send EAGAIN suggests backpressure instead. Check syscall entry CPU.

After a checked x64 reuse pass, run `dissect.yml` groups `threads` and `profile`
at one revision, same load, three hosts per group, six rounds, all four arms.
Sum thread counts per reply; weight batch sizes by nonempty waits. Take round
medians per host for counts; profiles pool three recordings and three stat
windows per arm. Require each signature on ≥2/3 hosts in each relevant group,
with duplicate prototype costs within 10% there. Missing traces, unsupported
counters, conflicting signals or failed controls leave attribution open.
Short tracing windows assume steady rates. Never use traced rates for ranking.
