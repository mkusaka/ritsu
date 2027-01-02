# Measuring with many workers

GitHub's runners have two physical cores with two threads each. The
[baseline](baseline.md) therefore says nothing about more than two workers, and
its two workers share one core. This harness compares Ritsu, the new
[task core](task-core.md), Tokio and Go with 1 to 16 workers.

## What more workers gain

[Run 52300935664](https://github.com/mkusaka/ritsu/actions/runs/52300935664) on
2026-12-28 with 08ebfa2d, which has rule 1 and no cooperative budget. Three jobs,
all on Neoverse-V3 (m9g.8xlarge, 32 cores), ten rounds each. Every worker is busy.
The numbers are the speed against one worker, one for each job.

| Cell | Workers | New core | Tokio | Ritsu | By the rule, against Tokio |
| --- | ---: | ---: | ---: | ---: | --- |
| 1,000 busy connections | 8 | 7.3, 7.3, 7.7 | 7.5, 7.5, 7.5 | 8.3, 8.2, 8.7 | as Tokio |
| | 12 | 10.8, 10.8, 11.4 | 9.4, 9.6, 9.6 | 12.4, 12.3, 13.1 | as Tokio, by 1.12 to 1.18 |
| | 16 | client too weak | 9.0, 9.2, 9.1 | client too weak | no verdict |
| Spawn and join on every worker | 8 | 0.9, 0.8, 0.9 | 0.6, 0.7, 0.6 | 1.0, 0.9, 1.0 | as Tokio |
| | 16 | 0.5, 0.5, 0.5 | 0.3, 0.3, 0.3 | 1.3, 1.4, 1.2 | as Tokio |
| Ping-pong, a pair for each worker | 8 | 1.8, 1.7, 2.1 | 5.5, 4.9, 6.7 | 0.6, 0.6, 0.7 | no verdict, differs from itself |
| | 16 | 1.9, 2.4, 2.5 | 1.9, 1.9, 1.9 | 1.3, 1.2, 1.3 | no verdict, differs from itself |
| Channel, 8 to 8 | 8 | 0.1 | 0.2 | 0.1 | less, 0.51 to 0.52 |
| | 16 | 0.1 | 0.2 | 0.1 | less, 0.44 to 0.46 |

- **No lock is the limit where counters exist.** With 8 and 12 workers at most
  0.8% of the replies found a queue held and 0.01% the table of sources, and a
  worker waited 0.15% of its time for the event queue. The rule asks for 5%.
- The channel is Ritsu's for the new core and for Ritsu, and async-channel for
  Tokio. Both of ours lose the same, so the channel is the likely reason, not
  the core. This cell has no counters, so the rule names no lock.
- With 16 workers the client was the limit for the new core and Ritsu. The new
  core sent 3.8 million replies a second then, Tokio 2.5 million.
- Every core gets slower in spawn and join when all workers do it. 16 workers of the new
  core finish half as many as one alone. The locks do not explain it.
- **The list of workers explains a part of that.** `Spawner::current` counted a reference to one list that all workers
  share, for each spawn. On free runners, spawn and join with a task on each worker, 11 rounds on each host, as the
  ratio of the speed with a list for each worker to the speed before:

  | | 2 workers | 4 workers |
  | --- | ---: | ---: |
  | Neoverse-N2, four whole cores, four hosts | 1.57, 1.72, 1.64, 1.55 | **1.64, 1.57, 1.65, 1.55** |
  | AMD EPYC, two cores with two threads, four hosts | 1.40, 1.19, 1.30, 0.93 | 1.15, 1.24, 1.11, 1.17 |

  Four whole cores together had 0.85 to 1.03 of the speed of one before, and 1.52 to 1.79 with it. The limit of 15% in 9 of 11 rounds,
  fixed before, is met on all four hosts with whole cores and on two of the others. So most of the way to 4 is still unexplained. It is
  not the allocator, which reaches 3.97, and not that the counters of two workers share a cache line: to separate
  them gave 0.89, 1.19, 1.03 and 1.01.
- **Larger queue buffers were tried and dropped.** The buffers of all workers start small and side by side. With room for 256 tasks two workers
  spawned 1.60, 1.37 and 1.63 times as much on three hosts with whole cores, but only 8 of 11 rounds agreed on one of them, and one host
  was 8% slower with four workers. The limits, fixed before, were 9 rounds and 3%. With 512 bytes for each buffer all three hosts were 23% to 34% slower with four workers, and
  the queue on cache lines of its own gained nothing. An idle runtime of four workers would hold 47 KB in place of 14, or 18 with the small ones.
  A build has fast and slow states that depend on where its memory lies, so a gain in one build does not promise one in the next.
- Not the reason either: a wake that counts a reference to the home of its task (0.98, 1.54 and 0.81 without it), and lists of workers that share
  cache lines (1.08, 1.04 and 0.97 apart), each with four workers.
- Against Tokio the new core needs 5% to 7% more CPU for a reply with 8 and 12
  workers, and its p99 is 1.7 to 1.9 times as long.
- **The shared word of offers is written too often** by the rule: for 1.7% to 4.0% of the
  replies with 8 and 12 workers, although no worker slept. For half of the
  replies or more a task moved to another worker.
- The builds with counters write shared counters themselves. That slows all
  workers down and can hide some waiting for locks.

## What a second worker costs

[Run 52279105580](https://github.com/mkusaka/ritsu/actions/runs/52279105580) on
2026-12-28, 1,000 connections, ten rounds. The table has the CPU for each reply
at 5,000 requests/s as a ratio within the rounds, one for each job. Without
rule 1 is 6fa2a78d, with it 969bbd0e.

| | Xeon 6975P-C | Neoverse-N1 | Neoverse-V3 |
| --- | ---: | ---: | ---: |
| Without rule 1, two cores against one worker | 1.09, 1.14 | 1.30, 1.21 | 1.17 |
| The same, two threads of one core | 1.14, 1.14 | | |
| Tokio, two cores against one worker | 0.99, 1.02 | 1.00, 1.04 | 1.00 |
| With rule 1 against without it, two cores | 1.00, 1.04 | 1.06, 1.17 | 1.04 |
| The same, two threads of one core | 1.04, 1.02 | | |
| Without rule 1 against Tokio, two cores | 1.12, 1.14 | 1.40, 1.22 | 1.17 |
| The same core against itself, one worker | 0.97, 1.03 | 0.99, 0.97 | 1.01 |

- With single requests the second worker costs the new core CPU on whole cores
  too, and on the Xeon as much as on two threads of one core. Tokio does not pay
  it.
- Rule 1 saved nothing here, on one core or on two.
- **This does not explain the result on GitHub's runners.** The client here sends
  every request when it is due, so single requests arrive. The client of
  perf/baseline sleeps with a timer of 1 ms, so about 20 arrive at once at 20,000
  requests/s. Then a second worker takes a part of the burst, which rule 1 is
  aimed at. The two measurements differ in the load and in the cores. Bursts on
  whole cores were not measured.
- p50 on both Neoverse-N1 jobs is 1.42 with rule 1 and 1.12 and 1.07 without, against one
  worker. Rule 1 has it in every round. The cause is not known.
- At 20,000 requests/s the second worker is clearly dearer only on Neoverse-N1,
  with 1.42 and 1.27. Tokio has 1.18 and 1.10 there.
- The planned three jobs for each processor were not reached, because the
  labels gave three kinds and one refused machine. The rows against Tokio and
  with against without rule 1 were computed afterwards, by the same method.
- The context switches and other events in the report of this run come from the
  first second of the load, which was still the warm-up. The table above does not
  use them.
- p99 on Neoverse-N1 cannot be judged. The same core differs from itself by 7%
  and 15% there at 20,000 requests/s.

## The rule

[measure.py](../perf/multicore/measure.py) holds the rule and the list of
cells, and prints both before a paid machine starts:

```sh
python3 perf/multicore/measure.py plan
```

They are on main before the first set starts, and a set names its commit. A
change of the rule needs a new set.

## Use

```sh
gh workflow run multicore.yml                 # rehearse on free runners after every change
gh workflow run multicore.yml -f work=probe -f arm_mode=pilot  # ARM64 topology probe
gh workflow run multicore.yml -f work=test -f machines=x64    # one x64 round, says nothing about the runtimes
gh workflow run multicore.yml -f work=second -f machines=x64  # what a second worker costs, see second.py
gh workflow run multicore.yml -f work=spread -f arm_mode=pilot -f commit=HASH   # 8/12-worker ARM64 pilot
gh workflow run multicore.yml -f work=early -f arm_mode=pilot                  # 1, 8 and 16 workers on ARM64
gh workflow run multicore.yml -f work=set -f machines=x64                      # three x64 jobs
```

The script also runs on any idle machine with Ubuntu 24.04:

```sh
perf/multicore/setup.sh
python3 perf/multicore/measure.py run --out results/one --commit "$(git rev-parse HEAD)"
python3 perf/multicore/measure.py report results/*
```

Setup changes limits of the network stack and stops automatic updates, so use a
machine that you can throw away. W workers need W cores for the server, one for
the system and about 1.1 W for the client in closed loops.

## Machines

The workflow asks Ubicloud for 30 virtual CPUs. The first probe found:

| | arm64 | x64 |
| --- | --- | --- |
| Machine | Neoverse-N1 | Amazon m8i.8xlarge, Xeon 6975P-C |
| Cores | 30 with one thread | 16 with two threads |
| A fixed loop on each CPU alone, slowest to fastest | 1.004 | 1.17 |
| Two loops at once show hidden shared cores | none beside CPU 0 | only the sibling that lscpu names |
| Stolen time under full load | 0, but the kernel may not see it | 0 |
| perf counters | cycles, instructions and cache misses | not known yet |
| bpftrace | works | works |

Ubicloud's documentation promises an AMD EPYC with 15 cores for x64. The test
got a third machine, a Ryzen 9 7950X3D under Cloud Hypervisor, for the same
label. There 3.75% of the time was stolen under full load, and CPU 0 shared a
core with CPU 20 instead of CPU 1 as the kernel says. Cores cannot be chosen on
such a machine.

On arm64 the test showed no stolen time, but a loop on all CPUs was up to 1.28
times slower than alone. With 16 workers and 5,000 requests/s every runtime had
a p99 of milliseconds, and threads of the client woke up 0.5 ms late. So the
kernel does not see everything that the host takes. Since then a machine is
judged by its own loops before a set starts, and paced clients never sleep.

With the premium processors turned off, both labels gave Amazon machines that
passed: m8i.8xlarge again for x64, and m9g.8xlarge with 32 cores of Neoverse-V3
for arm64. A loop on all CPUs lost 0.01% of the time on the median CPU.

The report keeps processors apart. x64 stops at 8
workers. With 16 workers on arm64 the client has 13 cores, which is enough for
paced loads and small tests only.

## What each run decides

A paid run starts only with a question here, and with what each answer changes.

**Second worker** (`second`). On GitHub's runners a second worker makes a small
load more expensive, and both workers share one core there.

| Two whole cores against one worker | Then |
| --- | --- |
| Clearly more CPU | Rule 1 of the [balance page](task-core-balance.md), which keeps a small load together, pays on real cores and stays |
| About the same CPU | Most of its gain comes from hardware threads. Its target of 0.90 of Tokio has to change, and p99 decides whether it stays |

Rule 1 landed before this could run. So a commit that only takes it back
(6fa2a78d) answers the question, and the commit below that one (969bbd0e) shows
in the same rounds what the rule saves.
x64 also has the arm with two threads of one core, which shows how much of the
old result it explains. The rule saved nothing on whole cores and was taken back
later (e42d27fe).

**Early set** (`early`, arm64). It asks whether the new core gains from 8 and 16
workers as Tokio does. Only cells in which every worker is busy take part, so
the answer does not depend on the open rules for workers that run dry.

| Answer | Then |
| --- | --- |
| It gains as Tokio does | No lock is split before stage 2 |
| It gains less, and one of the locks is the limit: the queues of tasks, the table of sources or the event queue | Splitting that one goes into the design before stage 2 |
| It gains less, and none of the three is the limit | Nothing is split, and a profile has to find the reason |
| The word of offers is written for 1% of the replies or more | Its rule changes, because its author expects almost no writes |
| No verdict with 16 workers | 12 workers answer for the closed loop, and 16 need a larger machine |

**Spreading** (`spread`, arm64). It answers the first condition for the new
core: p99 and replies/s with 8 and 12 busy workers as good as those of the
better one of the present core and Tokio. The arms and the
rules are in [spread.py](../perf/multicore/spread.py) and on the
[page of the queues](task-core-queues.md). In the early set the busiest CPU of
the client was at most 0.67 busy with 12 workers, so the client is not the limit.

| Answer | Then |
| --- | --- |
| The shortest queue or the surplus replaces today's way | It becomes the default of the new core |
| None does | Today's way stays, and the first condition is not met |
| The cell with a blocked worker has no verdict | The usual cell still answers the condition, but nothing replaces today's way yet |

The server mode `one` keeps all connections on one worker with the present core
only. For Tokio and the new core it is the usual cell, because one accept task
starts all their connections. So it is shown and not judged.

See [the remaining p99 and CPU cost](task-core-tail.md) for the results of the spreading run and the split between kernel and other CPU time.

The complete set waits until the new rules are in the core.

## Spreading work on 32 cores

Run 52362616596 (`dad096e5`, Neoverse-V3), 1,000 busy connections of 64 bytes. All 780 samples counted (three jobs, ten rounds each). Client at most 0.67, equal arms 1.00–1.01. Pairs show 8 / 12 workers. The present core sets p99 (515 / 347 µs), Tokio then the present core set throughput (2.09 / 3.06 million replies/s).

| Arm | p99 µs | p99 / measure ≤1.03 | Replies/s / measure ≥0.97 | CPU / present |
| --- | ---: | ---: | ---: | ---: |
| `proto-lazy` | 1,761 / 1,397 | 3.4 / 4.0 | 0.93 / 0.94 | 1.04 / 1.06 |
| Shortest | 758 / 553 | 1.5 / 1.6 | 0.89 / 0.91 | 1.09 / 1.09 |
| Surplus | 868 / 639 | 1.7 / 1.8 | 0.92 / 0.94 | 1.06 / 1.06 |

**No arm of the new core meets the owner's conditions.** All also miss Tokio's throughput with all starts on one worker at eight workers (0.89–0.93).

Against `proto-lazy`, surplus cut p99 to 0.49 / 0.46 even beside a blocked worker. It kept 0.98 / 1.00 of throughput (0.985, 0.982, 0.985 at eight), while shortest lost 3–4%. Surplus [missed with two workers](task-core-queues.md#harm-with-two-workers). One event queue per worker will replace the shared queue and all its spreading rules; the default is unchanged.

## Runs and cost

### Paid replacement qualification

| Decision | Status | Scope and limit |
| --- | --- | --- |
| [0678](decisions.md#decisions), 2027-01-03 | Approved, conditional | One shared reservation for ARM64 spread and set at 8/12 workers and the protocol capacity cells on x64 and ARM64; **$2.10–$5.70 estimated together**, only after all free measurements pass on the exact candidate. Pilots still give no qualifying votes. |

| Paid jobs | Work in each reservation | Nominal minutes per job | Hard minutes per job | Nominal / ceiling at reference rates |
| --- | --- | ---: | ---: | ---: |
| ARM64 slots 1–3 | Spread and set at 8 and 12 workers, then capacity: H1 upload and fresh HTTPS | 59 | 60 | $3.32 / $3.38 |
| x64 slots 1–3 | Capacity: small H2, H1 upload, WSS download and fresh HTTPS | 24 | 25 | $1.35 / $2.25 (premium ceiling) |
| **Combined** | **Six jobs; no replacement host or rerun** | **249 machine-minutes** | **255 machine-minutes** | **about $4.67 / $5.63** |

[Decision 0685](decisions.md#decisions) keeps ARM64 H2 and WSS capacity
on free hosts. `python3 perf/replacement_judge.py paid-plan` prices the
remaining jobs. The earlier 111-minute estimate is superseded, not the
approval cap. Each capacity cell takes up to 70 starts: ten rounds of
three controls, then ten of four arms only if calibration passes. Allow
five minutes per job for setup/builds and teardown. For ARM64 add 19
minutes for spread (historical 55 across three hosts), 20 for set and
15 for capacity. The latter uses the [repair](trials/protocol-control-headroom.md#round-3-2027-01-04)
windows: twice the three arms' elapsed totals plus present once as a proxy
for candidate gives 8.7–15.1 minutes per host for upload and fresh combined.
For x64 allow 19 minutes for 280 starts at an assumed four seconds each,
not a measured bound. Only one nominal minute of slack remains per job.
Different CPUs, a slower candidate or setup can exhaust it; no top-ups.

**New fixed-load scope, not authorized or in the paid matrix:**

| Proposed addition to each reservation | Extra minutes/job | Extra machine-minutes | Standard / premium x64 cost |
| --- | ---: | ---: | ---: |
| ARM64 slots 1–3: fixed H2 small | 10 | 30 | $0.56 / $0.56 |
| x64 slots 1–3: fixed H2 small and H1 upload | 20 | 60 | $1.13 / $1.80 |
| **Increment only** | | **90** | **$1.69 / $2.36** |

Assume the same reservations and builds, eight seconds × 70 starts plus
40 seconds per cell for the separate stall control and overhead. If approved,
that would be 339 nominal machine-minutes ($6.36 standard) with proposed
70/45-minute job ceilings (345 total, up to $7.99 with premium x64). It
requires new approval and harness changes. Neither unused minutes nor the
original price range authorizes the addition. Do not start a partial gate.

The free plan job prints the list and estimate before releasing the paid
matrix. The ceilings include setup, builds and artifact upload. They use
$0.01875/minute on ARM64 and up to $0.03/minute on x64; confirm the rates
before dispatch. A timed-out or refused host leaves the gate open. Reuse
its reservation for all assigned workloads, not separate `spread`, `set`
and capacity dispatches. See the [receipt checklist](task-core-swap-checks.md#paid-qualification-after-the-free-stages).

The price is $0.01875 a minute for both machines, and $0.03 if an x64 job gets
the premium processor. The jobs on GitHub's runners are free.

| Run | Work | Paid minutes | Cost, about |
| --- | --- | ---: | ---: |
| [52258792791](https://github.com/mkusaka/ritsu/actions/runs/52258792791) | Probe of both machines | 4 | $0.08 |
| [52260088285](https://github.com/mkusaka/ritsu/actions/runs/52260088285) | Test, one round | 20 | $0.49 |
| [52272060247](https://github.com/mkusaka/ritsu/actions/runs/52272060247) | Probe of both machines, premium off | 4 | $0.08 |
| [52279105580](https://github.com/mkusaka/ritsu/actions/runs/52279105580) | Second worker, five jobs and a refused Ryzen | 92 | $1.75 |
| [52300935664](https://github.com/mkusaka/ritsu/actions/runs/52300935664) | Early set, three jobs | 51 | $0.96 |
| [52362616596](https://github.com/mkusaka/ritsu/actions/runs/52362616596) | Spreading work, three jobs | 55 | $1.07 |
