# Queues of equal length

With 8 and 12 busy workers the [prototype](task-core-prototype.md) has 1.7 to 1.9 times the p99 of Tokio and 3.4 to 4 times that of the present
core, see [the measurement](multicore.md). This page looks for the cause and compares designs. The proposal is built as a variant, `Builder::spread`, and the default is as before.

The [paid result and remaining tail](task-core-tail.md) show where the model below was wrong. Its split between kernel and queue time is a prediction, not a measurement.

## The cause

A [model](../perf/queue_model.py) of the rules, not of the hardware: turns of 3.9 µs, events from one queue in batches of up to 128, stealing of half
a queue and at most 32, evening out with one neighbor in a millisecond. Its times for a turn and a wake were set before it was
compared with the measurement, and it was not fitted afterwards.

| 1,000 busy connections | p50 | Mean | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: |
| 8 workers, measured | 385 to 398 µs | 513 to 517 | 1,753 to 1,790 | 2,187 to 2,253 |
| 8 workers, model | 353 | 468 | 1,680 | 2,094 |
| 12 workers, measured | 216 to 252 | 347 to 349 | 1,368 to 1,413 | |
| 12 workers, model | 181 | 305 | 1,365 | 1,796 |

- **Requests wait in the queues of the workers, not in the kernel.** With 8 workers, p99 is 19 µs until the event is taken and 1,670 µs from then
  to the turn.
- **The queues are far apart.** On average the shortest holds 10 tasks and the longest 378. Whoever takes a batch puts all of it into its own queue.
  Others help only when they run dry, and take at most 32.
- **Why the p99 of the present core is its mean:** there each source has a worker, so each queue holds the same connections all the time. One
  round takes as long as the one before. The original estimate for that was 483 and 322 µs, and 519 and 353 were measured. The [rerun](busy-tail.md#source-and-the-old-prediction) could not reproduce 322: neither script implements independent drivers. The shortest-queue arm is separate.

## Designs in the model

p99 in µs. Tokio measured 946 with 8 workers and 795 with 12.

| Design | 8 workers | 12 | 2 | Tasks that move, 8 workers |
| --- | ---: | ---: | ---: | ---: |
| As it is | 1,680 | 1,365 | 3,374 | 0.34 for each reply |
| Rule 4, look for events after 64 turns | 1,687 | 1,305 | 3,482 | 0.46 |
| **a. A batch goes to the shortest queues** | **481** | **314** | **1,972** | None, but see below |
| a. A batch is dealt out in turn | 709 | 569 | 2,048 | None |
| b. Smaller batches, one part for each worker | 1,277 | 928 | 3,563 | 0.04 |
| b. Batches of 16 | 1,385 | 1,135 | 3,584 | 0.10 |
| **c. Each source has a home worker** | **483** | **318** | **1,974** | None |
| Even out with the longest queue at each look | 882 | 590 | 3,482 | 0.21 |
| Even out with a neighbor each 100 µs | 1,454 | 1,134 | 3,482 | 0.39 |
| Steal half without a limit | 1,636 | 1,296 | 3,358 | 0.32 |

- **It helps to decide where a task goes when its event arrives,** and hardly to repair it afterwards. Replies/s are equal within 1% in all of them.
- **Rule 4 neither helps nor harms p99 here.** Its larger batches are taken five times less often.
- Smaller batches (b) stay above Tokio.

## More loads

A [second model](../perf/queue_model_loads.py) adds homes, loads that leave workers idle, a blocked worker and rare long requests. Medians of 12 runs, 6 for
the last design. The designs:

- **As it is:** a batch goes to the worker that took it.
- **a. Shortest queue:** each task goes to the shortest queue of a worker that is awake and not in a turn of more than 50 µs. The own queue wins a tie.
- **c. Home:** each task goes to its home worker, always.
- **c with a:** to its home, unless that sleeps, is in a long turn, or has a queue longer than 1.5 times the shortest and 8 more. Then as in (a).
- **Moving home:** the same, but the home is wherever the task ran last.

p99 in µs, p99.9 behind it:

| Load | As it is | a. Shortest | c. Home | c with a | Moving home |
| --- | ---: | ---: | ---: | ---: | ---: |
| Busy, 8 workers | 1,698 / 2,120 | 483 / 487 | 486 / 490 | 486 / 490 | 500 / 506 |
| Busy, 12 workers | 1,344 / 1,773 | 317 / 320 | 320 / 324 | 320 / 324 | |
| Busy, all homes on one of 8 | 1,698 / 2,120 | **483 / 487** | 540 / 584 | 698 / 705 | 664 / 672 |
| Busy, one of 8 blocked for 50 ms | 1,820 / 2,261 | **553 / 560** | 1,662 / 3,987 | 557 / 605 | 761 / 772 |
| Busy, 8, one in 2,000 takes 1 to 5 ms | 3,845 / 5,605 | 4,094 / 5,513 | 4,327 / 5,404 | 4,278 / 5,484 | |
| 20,000/s in bursts, 2 workers | 32 / 33 | 31 / 33 | 32 / 33 | 32 / 33 | 32 / 34 |
| The same, all homes on one | 32 / 33 | 31 / 33 | 36 / 38 | 34 / 36 | 32 / 35 |
| 20,000/s in bursts, 8 workers | 14 / 14 | 13 / 14 | 9 / 11 | 15 / 17 | 14 / 16 |
| 5,000/s in bursts, 2 workers | 14 / 14 | 14 / 14 | 12 / 13 | 13 / 13 | |
| 5,000/s in bursts, one of 2 blocked | 21 / 22 | 21 / 22 | 22 / 23 | 21 / 22 | |
| Single requests, 5,000 and 20,000/s | 7 / 7 | 7 / 7 | 7 / 7 | 7 / 7 | 7 / 7 |
| 20,000/s, one in 200 is long, 2 workers | 1,589 / 2,882 | 1,731 / 2,926 | 1,732 / 2,909 | 1,647 / 2,926 | |
| 20,000/s, one in 2,000 is long, 2 workers | 47 / 67 | 47 / 67 | 50 / 70 | 47 / 67 | |

With rare long requests the runs of one design differ by more than the designs do, so those rows decide nothing. With one in 2,000 at two workers, p99.9 lies
between 61 and 938 µs in 12 runs of the same design. So a real measurement of that load needs more runs than the others as well.

**What it costs,** for each reply. A lock of a queue of another worker is the price that the model can count but not give in time:

| Load | | As it is | a | c | c with a |
| --- | --- | ---: | ---: | ---: | ---: |
| Busy, 8 workers | Foreign locks | 0.02 | 0.42 | 0.39 | 0.39 |
| Busy, 12 workers | Foreign locks | 0.03 | 0.56 | 0.50 | 0.50 |
| 20,000/s in bursts, 2 workers | Foreign locks | 0.11 | 0.11 | 0.25 | 0.22 |
| 20,000/s in bursts, 8 workers | Foreign locks | 0.37 | 0.43 | 1.68 | 0.57 |
| | Wakes | 0.33 | 0.30 | 0.35 | 0.30 |
| 5,000/s in bursts, 2 workers | Foreign locks | 0.01 | 0.01 | 0.50 | 0.40 |
| Single requests, 20,000/s, 2 workers | Foreign locks | 0 | 0 | **2.00** | 0 |
| | Wakes | 0.05 | 0.05 | **1.00** | 0.05 |
| Busy, 8 workers | Tasks away from their home | 88% | 88% | 0 | 0 |

- **The shortest queue is enough for p99.** Wherever queues form, it is as good as a home or better. It has no limits to tune except for the long
  turn, and it needs no home.
- **A home for each source alone is out.** It wakes a worker for each single request, and waits behind a blocked worker.
- **The fallback works.** (c with a) leaves home for none of the tasks under an even busy load, 7% with a blocked worker and 7% with bursts at two
  workers. Its limits matter only if the homes are uneven: 698 µs with 1.5 times and 8, 1,272 with 2 times and 16, 1,617 with 4 times and 32.
- **A moving home does not repair that,** because it settles into any difference that the limits allow. Dropped.
- **All that a home can win is locality,** and the model gives that no value. Today 88% of the tasks run elsewhere as well.

**What gets worse:** p50 with 8 busy workers rises from 365 to 471 µs, because nobody is served early any more. The measured p50 is about 7% above the model, so
about 505 µs are to be expected, near the mean. Tokio has 437 to 441. That is the price of equal queues, and the present core pays it too, with a p50 near its p99.

## What the model does not know

| Question | Why it matters |
| --- | --- |
| The time for a foreign lock, and whether workers wait for each other there | About 0.4 for each reply when all are busy, in place of 0.02 |
| Locality | The one reason for a home |
| Two workers that deliver at the same time | Both see the same shortest queue and both fill it. The model places a batch in one instant |
| Pinned tasks | The length has to include them, or a queue full of them looks short |
| Two workers | **It overstates the effect there.** Measured with 1,000 busy connections on two workers, p99 is mostly 1.3 to 1.4 times p50, in the model 1.9 times. Against Tokio p99 was 0.83 to 1.28 |

Two points from the code:

- **Nobody can see how long a turn of another worker lasts.** There is only its number, and a time for each turn would cost every turn. Whoever delivers can
  compare the number with that at its own delivery before, if 50 µs or more lie between. That adds no write.
- **A task is listed at the worker that spawned it.** An accept loop would thus make one worker the home of most connections, the uneven case above. A
  home has to come from elsewhere, for example from the number of the source.

## Proposal

1. **Build (a), with the choice of the queue as a pure function with a proof.** The home is an argument of the same function, so (c with a) is a second arm of one
   comparison and not a second design. It uses 1.5 times and 8, and homes by the number of the source. It stays only if CPU for each reply is at least 3% lower
   than with (a) in a busy cell and nothing else is worse by more than 3%.
2. **Count in the prototype:** length of the shortest and the longest queue, time from event to turn, foreign locks and how many of them had to wait, and
   writes of the word of offers.
3. **Free cells first.** On the arm64 runners with four whole cores, three workers and one processor for the client. The model gives p99 1,314 in place of 2,581 µs
   there. Whether one processor is enough for the client has to be checked first. The two-worker cells only show that nothing gets worse.
4. **One paid run at the end** with 8 and 12 workers, only if the free cells show the gain.

**Limits, fixed on 2026-12-28 before anything was built:**

| Load | Limit |
| --- | --- |
| 8 and 12 busy workers | p99 below Tokio's. Replies/s at least 0.98 of the version before |
| The same, p50 | It may be above Tokio's, but not above its own mean. In a closed loop the mean follows from the throughput, so a p50 near the mean is fairness and not lost time |
| Paced loads, bursts and single requests | CPU, p50, p99 and p99.9 at most 1.03 of the version before. Nobody waits in a queue there, so p50 has no reason to rise |
| Busy, two workers, and the skewed load | CPU and p99 at most 1.03 of the version before, replies/s at least 0.98. p50 as with 8 workers |

**p50 stays something to improve.** The expected 505 µs with 8 busy workers are accepted for now. In a closed loop the mean is the number of connections divided by the
throughput. So once the queues are equal, the way to a lower p50 is less CPU for each reply.

Mean, p50, p90, p99 and p99.9 are reported together, for the prototype before and after, Tokio and the present core. The second arm is decided before the
paid run if the free cells allow it. The word of offers stays for now and is measured again with this design.

## How it is built

A waker is code of the program and can block. So a task must not wait in a place that nobody else sees until all wakers of a look have been called.

1. **Each woken task goes into the queue of the worker that delivers,** as before. Others can take it from there.
2. **After the last waker** the worker takes these tasks back under one lock, keeps its share, and hands each other group to its worker, one lock and one wake each. No code of the
   program runs in this step.
3. If all others sleep, step 2 does nothing. So a small load costs one more read of a shared word.

A first draft collected the tasks apart, which saved a lock for each task. **It was dropped,** because a waker that blocked for 50 ms hid them for that time. To call wakers
of tasks first and all others later was the second idea. They cannot be told apart without unsafe code or one bit beside each waker that is stored, and this way needs neither.
What was not called yet when a waker blocks waits for it, as before.

**Checked:** the choice of the queue is [proved](../crates/ritsu-core-proto/proofs/place.rs), for one batch and the lengths it is given. That no task is lost on the way is tested, not proved:
a waker that blocks in the middle of a batch, with real threads, and a batch for a worker that has ended, in the simulation. Both tests fail if the code is changed to hide or to drop
those tasks.

## The free measurement

**Fixed on 2026-12-28 before it started.** Arms in each round: ritsu, tokio, the prototype as it is, the same once more (`@h32`, which repeats a default), `@s1` with the
shortest queue, `@s2` with a home and the fallback, `@s4` with the surplus only, and `@s3`, which takes the tasks back and sorts them but leaves all with the worker that delivers. All arms of the prototype are one commit that has passed Checks. Five rounds, windows of 10 s for fixed rates.

| Run | Machines | Cells |
| --- | --- | --- |
| Three workers | Six arm64 runners with four whole cores, one of them for the client | Busy: 64, 1,000 and 5,000 connections with 64 bytes, 1,000 with 16 KiB |
| Two workers | Six x64 runners | All echo, skew and balance cells |
| Two workers | Three arm64 runners | Single requests, and 20,000/s in bursts |

How it is read, medians of the ratios within a round, then of the hosts:

- **The shortest queue goes on to the paid run** if with three workers and 1,000 connections of 64 bytes p99 is at most 0.85 of the prototype as it is, replies/s are at least 0.98
  of it, and no cell breaks a limit above. The model expects 0.51 there, but it overstates the effect with two workers.
- **The home stays** only if its CPU for each reply is at most 0.97 of the shortest queue in one of the busy cells, and no value of any cell is above 1.03 of it.
- **`@s3` against the prototype as it is gives the price** of taking the tasks back, `@s1` against `@s3` the gain of better places. Both are reported and have no limit of their own.
- If the two equal arms differ by more than 3% in a cell, that value cannot judge a limit of 1.03. It is reported as undecided.
- If the client uses more than 0.95 of its processor, the replies/s of that cell say nothing about the server. Its latencies then contain waits in the client.
- Counters come from separate runs: length of the shortest and longest queue at each delivery, pushes and how many had to wait, moves, wakes, and writes of the word of offers.
- **Rare long requests** (one in 200, one in 2,000): their p99.9 is reported with the lowest and highest host, and decides nothing unless all hosts agree.

## Variant A: hand over only the surplus

From a review. The worker that took a batch keeps it, unless its queue is much longer than that of others. Then it looks at two others, chosen at random, and gives the one with less to do half of the
difference in one piece, if that is more than 4 tasks. It is `Spread::Surplus`, `@s4`. Medians of 8 runs of the [model](../perf/queue_model_loads.py), p99 in µs and locks of a foreign queue for each reply:

| Load | As it is | Shortest queue | Surplus, more than 4 |
| --- | ---: | ---: | ---: |
| Busy, 8 workers | 1,662 / 0.02 | 483 / 0.42 | 538 / **0.05** |
| Busy, 12 workers | 1,344 / 0.03 | 317 / 0.56 | 381 / 0.05 |
| Busy, one of 8 blocked | 1,838 / 0.02 | 553 / 0.40 | 596 / 0.05 |
| 20,000/s in bursts, 8 workers | 14 / 0.37 | 13 / 0.43 | 14 / 0.36 |
| 20,000/s in bursts, 2 workers | 32 / 0.11 | 31 / 0.11 | 32 / 0.11 |

It is there for its few locks. The same model gives 483 and 322 for the present core, so by the model it misses the [condition of the owner](task-core.md) and the shortest queue meets it.

## The free run with three workers decided nothing

[Run 52326692837](https://github.com/mkusaka/ritsu/actions/runs/52326692837), six hosts with four whole cores. The client used its whole processor in every cell, so the workers were never the limit. All
arms of the prototype are equal within 2%, and by the rule above the replies/s say nothing. What it shows: taking the tasks back (`@s3`) costs 1% of the CPU or less, inside the noise.

## Harm with two workers

[52362093599](https://github.com/mkusaka/ritsu/actions/runs/52362093599) and `checks` passed on x64 (six hosts, five rounds). [52366479165](https://github.com/mkusaka/ritsu/actions/runs/52366479165) succeeded on arm64 at the same `3950aa20`, but skipped `checks` by request. No arm64 verdict.

First, `@h32` against `proto-lazy`. These ratios fall outside 0.97–1.03, so the corresponding comparisons are **undecided**:

| Load | Value | Equal arms |
| --- | --- | --- |
| Singles, 5,000 then 20,000/s, each at 64 then 1,000 connections | p99.9 | 0.959, 1.058; 0.956, 1.040 |
| Bursts, 20,000/s, 64 then 5,000 connections | p99.9 | 1.058, 0.967 |
| Bursts, 20,000/s, 5,000 connections | p99 | 0.960 |
| Even, busy worker, blocked worker, one long in 2,000 | p99.9 | 0.960, 0.841, 1.036, 1.038 |

Also noisy but not limits: p90 at `paced-1000` (1.041) and closed p99.9 at 1,000 and 5,000 connections of 64 bytes and skew (0.955, 1.049, 0.960). Closed clients used about 1.99 of two CPUs. Replies/s cannot judge the server and latency includes client waits. Closed p50 stayed below each arm's mean.

**All three miss** against `proto-lazy` (limit 1.03, before rounding). Fixed rates include the paced skew case.

| Arm | Load | Miss |
| --- | --- | --- |
| Shortest `@s1` | Jumping load | p99.9 1.125 |
| Shortest | Bursts, all starts on one worker | p50 1.037, p99.9 1.063 |
| Home `@s2` | Bursts, 64 then 1,000 connections | CPU 1.03008; p99.9 1.036 |
| Surplus `@s4` | Singles, 20,000/s, 1,000 connections | p99 1.073 (equal arms 1.02961) |

Home also saved too little CPU against shortest: best busy ratio 0.993, needed 0.97. With one long request in 200, p99.9 ranged across hosts from 1.01–1.02, 1.01–1.02 and 0.98–1.01 for `@s1`, `@s2`, `@s4`; in 2,000, 0.92–1.10, 0.96–1.08 and 0.93–1.11. No unanimous miss. See [CPU under a small load](task-core-balance.md#two-workers-under-a-small-load).

## The paid run

**Fixed on 2026-12-29 before it started.** It answers two of the owner's [conditions](task-core.md#conditions-for-replacing-the-present-core) with 8 and 12 busy workers: p99 at most that of the better one of
the present core and Tokio, and at least its throughput.

| | |
| --- | --- |
| Arms | The present core, Tokio, the new core as it is (`proto-lazy`), the same once more (`@h32`), `@s1` with the shortest queue, `@s4` with the surplus. All of the new core are one commit without rule 1 that has passed Checks |
| Cells | 1,000 busy connections of 64 bytes, as usual and with one worker blocked again and again. 8 and 12 workers |
| Shown, not judged | The present core with all connections on one worker. In the new core and in Tokio one task accepts all connections anyway, so there the usual cell is that load already |
| Size | Three jobs on a machine with whole cores, ten rounds each, all arms in each round, started in turn |
| Reported | Mean, p50, p90, p99, p99.9, replies/s, CPU for each reply, the share of the processors that the client uses, and from separate runs the counters |

How it is read, medians of the ratios within a round, for each job:

- **First the measure is chosen from the present core and Tokio alone,** for p99 and for replies/s, each with 8 and with 12 workers: medians of the rounds in each job, then the median of the jobs.
  Only then the other arms are read.
- **An arm meets the conditions** if in the usual cell p99 is at most 1.03 of its measure and replies/s are at least 0.97 of theirs, with 8 and with 12 workers in all three jobs.
- **All connections started on one worker** is the same load for Tokio and the new core. There the measure is Tokio, so replies/s of the usual cell have to be at least 0.97 of Tokio's as well.
- **It replaces today's way** if p99 is at most 0.85 of it with 8 and 12 workers in all jobs, replies/s are at least 0.98 of it, and p99 with one blocked worker is at most
  1.03 of it.
- If both arms do that, the shortest queue is taken if it meets the conditions and `@s4` does not. If both or none do, the one with less CPU for each reply, and if they differ by less than 3%, `@s4`,
  because it takes fewer locks and needs no search.
- p50 may be above Tokio's, but not above the own mean. CPU for each reply is reported against all, and the condition for it belongs to small loads.
- If the two equal arms differ by more than 3% in a cell, that value decides nothing. If the busiest thread of the client uses more than 0.90 of its processor, the
  sample does not count. It was 0.67 at most with these cells before.
- Samples that do not count are left out of the choice of the measure as well. With fewer than three good rounds of the present core or of Tokio in a job there is no verdict.
- Changes of the list of workers for a spawn are in all arms of the new core or in none.

### Result with 8 and 12 workers

[52362616596](https://github.com/mkusaka/ritsu/actions/runs/52362616596): **No arm of the new core meets the owner's conditions.** Pairs show 8 / 12 workers. The present core sets p99 (515 / 347 µs), Tokio then the present core set throughput (2.09 / 3.06 million replies/s).

| Arm | p99 µs | p99 / measure ≤1.03 | Replies/s / measure ≥0.97 | CPU / present |
| --- | ---: | ---: | ---: | ---: |
| `proto-lazy` | 1,761 / 1,397 | 3.4 / 4.0 | 0.93 / 0.94 | 1.04 / 1.06 |
| Shortest | 758 / 553 | 1.5 / 1.6 | 0.89 / 0.91 | 1.09 / 1.09 |
| Surplus | 868 / 639 | 1.7 / 1.8 | 0.92 / 0.94 | 1.06 / 1.06 |

Only surplus cleared the separate [comparison with `proto-lazy`](multicore.md#spreading-work-on-32-cores), but it missed p99 with two workers. One event queue per worker will replace the shared queue and all its spreading rules; the default is unchanged.
