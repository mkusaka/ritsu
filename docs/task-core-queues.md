# Queues of equal length

With 8 and 12 busy workers the [prototype](task-core-prototype.md) has 1.7 to 1.9 times the p99 of Tokio and 3.4 to 4 times that of the present
core, see [the measurement](multicore.md). This page looks for the cause and compares designs. **Nothing here is built.**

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
  round takes as long as the one before. The model gives 483 and 322 µs for that, and 519 and 353 were measured.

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

## What the model does not know

| Question | Why it matters |
| --- | --- |
| The price of putting a task into the queue of somebody else | A lock and its cache line for each worker that gets a part of the batch, in place of one lock now |
| Locality | With a home worker (c) a task runs where it ran before. With the shortest queue (a) it wanders, as tasks that are stolen do now |
| A small load | It must stay on one worker. So only workers that are awake may get a part, and a small batch stays where it is |
| The skewed load and a blocked worker, the reason for this core | A home that is stuck or overloaded must lose its tasks to others. Stealing stays for that, and the watcher as well |
| Turns of different length | Then equal queues are not equal work. Stealing has to cover it |

## Next

1. Turns of different length, a blocked worker and a small load in the model, for a, c, and c with (a) as a fallback for a long queue.
2. The length of the queues and the time from event to turn as counters in the prototype, to check the model at two workers and, if they show it, at
   three or four on free runners.
3. One design, judged by rules that are fixed before: p99 with 8 and 12 workers below Tokio's, no loss of throughput, and the cells with two workers
   within 1.03.
