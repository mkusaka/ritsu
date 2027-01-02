# Does one event queue per worker pay for itself?

**29 December 2026 · Keep the current runtime.** In the two-worker test,
the candidate improved some response times over the shared prototype but
still used too much CPU under light load. The 8- and 12-worker comparisons
remain open. A [later replay](shard-lookout.md) projects that a join with the
adaptive lookout narrowly misses both p99 ceilings. A free same-depth screen
will test that uncertain projection before considering a paid comparison.

## Motivation

The [queue model](task-core-queues.md) predicted that balancing runnable
work would bring p99 close to current Ritsu. In the [shared-queue trial](task-core-tail.md),
p99 at 1,000 busy connections was still 758 vs 515 µs with eight workers
and 553 vs 347 µs with twelve. We wanted to close that gap while preserving
the ability to help a blocked worker.

## Hypothesis

A connection could resume on a different worker after each event. Equal
queue lengths would then hide the cost of moving its work between cores.
Assigning a socket or timer to one worker at registration might keep events
local. We did not measure cache misses, so the mechanism remains a hypothesis.

## Alternatives

| Design | Event collection | Where work resumes |
| --- | --- | --- |
| Shared prototype | Workers take turns serving a shared queue | The worker delivering the batch can run the task |
| Recall | Keep the shared queue | Prefer the last worker when available |
| Per-worker queues | Assign registrations in rotation | Prefer the registration owner and allow idle workers to steal |

The split design also uses a separate thread, the lookout, to arrange
help for stalled workers. The [blocked-worker requirement](task-core-blocked.md)
rules out simply removing this service to save CPU.

## Evaluation

Compare the candidate with the shared prototype to isolate progress on the
design. For [replacement](task-core.md#conditions-for-replacing-the-present-core),
compare each metric with the better of current Ritsu and Tokio, with 3%
tolerance. The special one-worker start uses Tokio. Keep the early trials
separate from the later controlled runs.

Linux, Rust 1.101.0, three hosts per architecture, five paired 10-second
rounds per host. Reject closed samples above 90% client saturation. Require
at least three valid pairs per host and two identical control configurations
within 3% on every host. Take the median of the three within-host median
ratios. A reference can still lack valid pairs after the control check.

| Series | Run | Revision | Scenario/metric pairs passing controls |
| --- | --- | --- | ---: |
| x64 | [52438932340](https://github.com/mkusaka/ritsu/actions/runs/52438932340) | `474d7581` | 28/77 |
| arm | [52453911151](https://github.com/mkusaka/ritsu/actions/runs/52453911151) | `52e5f180` | 33/77 |
| abl-x64 | [52470164738](https://github.com/mkusaka/ritsu/actions/runs/52470164738) | `f42ba488` | 8/29 |
| abl-arm | [52480928237](https://github.com/mkusaka/ritsu/actions/runs/52480928237) | `f42ba488` | 6/29 |

## Results

### Early trials

In the [first trial](https://github.com/mkusaka/ritsu/actions/runs/52387598188)
we tried keeping shared event collection and waking tasks on their previous
worker when possible. At 1,000 busy connections with 64-byte messages,
p99 was 1.35–1.96 times the better reference across four hosts. Splitting
event collection itself brought the ratio to 0.90–0.98.

The [second trial](https://github.com/mkusaka/ritsu/actions/runs/52393059726)
used two workers on six hosts. For the same workload the shared prototype
(`a0`) ranged from 1.53 to 1.74 and the split version with a modified
lookout (`a4`) from 0.90 to 1.07. These are ranges of per-host ratios.
They motivated the implementation below. The later screen could not
confirm this particular p99 result after excluding saturated clients.
Neither trial measured the 8- or 12-worker target.

### Controlled comparison with two workers

Each number is the candidate divided by the column reference **in the same
run**. Lower is better for CPU time per reply and p99. Higher is better
for replies/s. A dash means the data did not support a comparison.

| Workload | Metric | Shared prototype | Current Ritsu | Tokio |
| --- | --- | ---: | ---: | ---: |
| x64, 5,000/s, 64 connections | CPU/reply | 0.982 | 1.249 | 1.316 |
| arm64, 20,000/s in bursts, 64 connections | CPU/reply | 0.984 | 1.255 | 1.070 |
| x64, 20,000/s, 1,000 connections | CPU/reply | 0.998 | 1.076 | 1.114 |
| Same workload | p99 | 0.942 | 1.052 | 0.979 |
| x64, 5,000 busy connections, 64 B | p99, report only | 0.770 | 0.958 | — |
| Same workload | Replies/s | 1.026 | 1.065 | — |

On Linux the time to help a worker was 834 µs at p99 over 500 starts.
With 1, 2 or 8 blocked workers the worst socket notification took 779 µs
and the worst timer was 80 µs late. These are observed callback times.
They give no bound on when a task resumes polling.

### Reproducing the comparisons

The [comparison CSV](../perf/task-core-shards.csv) retains all 810 comparisons,
including per-host ratios and pair counts. The first two series compare
`proto-lazy` with the shared prototype (`+9969686a`), Ritsu and Tokio.
The last two vary one rule against the unchanged candidate and Ritsu.
The [experiment report](https://github.com/mkusaka/ritsu/blob/82ee2b5d/docs/task-core-shards.md)
maps revision IDs to rules and records the predeclared checks. The CSV's
`gate` uses the experiment's stricter 0.98 throughput floor. Ignore ratios
marked `?` when deciding. The 5,000-connection p99 is marked `report`.

To reproduce, download each run with `gh run download RUN -D SERIES` using
the series names above. Run the [analysis script](https://github.com/mkusaka/ritsu/blob/7fb5d78e/perf/judge-shard-screen.py)
with `python3 judge-shard-screen.py SERIES`. The x64 summary importer
mistook counters for timing samples. The script reads them separately.
All four regenerated judge.csv files matched the archived originals.

## Interpretation

At 20,000 single requests/s on x64, p99 fell 5.8% relative to the shared
prototype but remained 5.2% above current Ritsu. At 5,000/s on 64 connections,
CPU/reply was close to the shared prototype and 24.9% above current Ritsu.
The split therefore did little to close the CPU gap in that workload.

The 5,000-connection result cannot settle the 1,000-connection gate.
With 1,000 connections and 16 KiB on x64, client saturation left 5, 0 and
0 valid duplicate rounds across the three hosts. Throughput is undecided.

Removing the lookout and delivery threads together cut x64 CPU/reply by
18.3% at 5,000/s with 1,000 connections relative to the unchanged candidate.
The matching arm64 result failed the duplicate check. We cannot assign the
saving to the lookout alone. Neither disabling ordinary steals nor checking
local events first demonstrated a repeatable fix.

## Decision

[Defer replacement](decisions.md#decisions). The small-load CPU condition
failed. Keep the prototype separate and defer the paid run. Shutdown proof
and a long soak on the eventual candidate are still required.

## Client qualification before another throughput comparison

Judge x64 and arm64 separately. On three free Linux hosts each, run five
rotating rounds with Ritsu, Tokio, `proto-lazy` and an identical
`proto-lazy@w2` control. Use two server workers on two logical CPUs,
two client threads on two other CPUs, 1,000 closed connections, 16 KiB,
1.5 s warm-up and 10 s windows. Compare new scenarios `capacity-private`
(one frame per peer) and `capacity-reuse` (reuse a hot frame within a
client thread). Neither extends the published series.

- Require successful checks and complete exchanges. In each counted sample
  every connection must progress, the busiest client thread must use at
  most 90% of the window and the server process at least 1.8 CPU equivalents
  (evidence of server pressure, not proof of the bottleneck). Keep the
  [multicore](multicore.md) drift and stolen-time checks.
- Qualify each scenario independently only with at least three of five
  common valid rounds across all four arms **on each host** and a median
  paired control / candidate replies/s ratio in [0.97, 1.03] on each host.
  Missing hosts or failed controls mean no verdict. Prefer private frames
  if both qualify. No server ranking from this screen.

The [baseline client](../perf/src/bin/defaults_client.rs) and the
[poll client](../perf/multicore/client.rs) at `09c6cba2` already request
all remaining bytes and check an eight-byte sequence, not every byte.
The latter measures thread CPU directly. Both move at least 32 KiB per
exchange across a 15.625 MiB set of frames. Reuse may reduce cache churn,
not socket copies. If busiest-thread use does not fall at comparable
reply rates, this explanation lacks support. The archived pair counts
alone cannot identify a CPU cost.

Use `prototype.yml`, group `capacity` alone, on `ubuntu-24.04` and
`ubuntu-24.04-arm` separately. Set `runtimes` to
`ritsu,tokio,proto-lazy,proto-lazy@w2`, `only` to `capacity-.*`,
`hosts` to `[1,2,3]`, `workers` to `2`, `rounds` to `5` and `checks` to
`true`. The group fixes its own window. Inspect each `capacity.csv` for
`client_busiest`, `busy_workers`, `drift`, `steal` and `counts`; the
workflow summary uses the unrounded per-sample decision. Both modes check
every sequence and the zero-filled body on the first and every 256th
exchange thereafter. A partial transfer retains its own frame.

Functional check, without a measurement window:

```sh
cargo +stable build --locked --manifest-path perf/baseline/Cargo.toml -p baseline --bin multicore_client
python3 perf/multicore/test_capacity.py -v
```

### Client screen result

**Only x64 reuse passes the numerical screen. Qualification is pending checks;
no server ranking.** At `b9475bd4` (stable 1.101.0), all six measurement jobs
completed. [x64](https://github.com/mkusaka/ritsu/actions/runs/52554814218)
failed the required checks job (`bpftrace ended before it counted`);
[ARM64](https://github.com/mkusaka/ritsu/actions/runs/52554821395) skipped it.
Repeat with successful checks before using the client for a comparison.

| Client | Common rounds out of five, hosts 1/2/3 | Median control / candidate on those rounds |
| --- | --- | --- |
| x64 private | 0 / 3 / 3 | — / 0.953 / 1.023 |
| x64 reuse | 4 / 4 / 5 | 0.997 / 0.979 / 0.991 |
| ARM64 private | 0 / 0 / 0 | — / — / — |
| ARM64 reuse | 0 / 5 / 0 | — / 0.993 / — |

Run `python3 perf/baseline.py compare DIR` on each run's three artifact
folders together. Using all five rounds instead gives 0.987 / 0.983 / 0.991
for x64 reuse, including invalid samples. With private frames on x64 host 1,
the busiest client thread against Tokio used 92.5–93.0% every round; host 2
also missed the control band. On ARM64 the same thread limit excluded every
round against Tokio except on host 2 with reuse. Try three client threads
on three separate CPUs with two more for the server and requalify from scratch.

## Next experiments

1. Reduce periodic checks during light traffic. Compare single requests and
   bursts on both architectures with the unchanged candidate. Keep help
   within about 1 ms and reject CPU savings that worsen p99.
2. Confirm x64 reuse with checks, then [diagnose 16 KiB replies](bulk-replies.md).
3. Once the CPU gap has a credible remedy, repeat the 1,000-connection
   comparison with 8 and 12 workers against both references. Report any
   remaining gaps to the owner before switching the default.
