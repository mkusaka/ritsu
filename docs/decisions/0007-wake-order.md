# 0007 A slot for the latest wake

**Question.** Should a task woken by the running task be polled next?

| Option | Result |
| --- | --- |
| Plain FIFO | In use |
| One preferred slot, at most 1 or 3 polls in a row | Measured in a model of the queue |
| Tokio's private slot | Not taken. A task in it waits while its worker is stuck |

**What was tried.** A pair of tasks that wake each other, beside 32 others. The
[experiment](../../perf/wake-order.md) covers the queue only, without sockets or threads.

| Limit | p99 of the pair | p99 of the others | Longest wait in polls |
| ---: | ---: | ---: | ---: |
| 0, FIFO | 2,794 ns | 2,874 ns | 33 |
| 1 | 150 ns | 17,075 ns | 64 |
| 3 | 140 ns | 37,106 ns | 128 |

**Decision.** Keep FIFO. The first draft of the task core had the slot. A
[later commit](https://github.com/mkusaka/ritsu/commit/09c97630) made it a second variant
because of these numbers.

**Why.** With a limit of 3 the pair takes 75% of all polls. FIFO gives it about 3%.

**What would change it.** The prototype compares both under a server load. The slot is
rejected if p99 of background tasks more than doubles or the gain is below 10%. If it
is used, other workers have to be able to take the task in it.
