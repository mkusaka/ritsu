# 0015 When a busy worker looks for events

**Question.** How long may an event wait while its worker is busy?

| Option | Result |
| --- | --- |
| After 32 turns | p99 of 3.2 ms with polls of 100 µs, see [skew](../defaults.md#skew) |
| A count from the average length of past turns | Proposed, not built. It reacts late when long turns follow short ones |
| After 50 µs or 255 turns, with a clock read after each turn | In use |

**What was tried.** Three intervals with 1,000 connections, 64 bytes, closed loop.
Values are replies per second and p99 in µs, from [polling](../polling.md#polling-interval).

| CPU | 25 µs | 50 µs | 100 µs |
| --- | ---: | ---: | ---: |
| AMD | 466,624 / 2,710 | 468,522 / 2,541 | 473,796 / 2,743 |
| Intel | 683,435 / 1,630 | 699,042 / 1,616 | 691,213 / 1,606 |

A longer interval halves the number of looks but did
[not raise throughput](../polling.md#why-fewer-polls-do-not-guarantee-higher-throughput).

**Decision.** Keep 50 µs. A worker without sockets and timers does not look at all and
does not read the clock.

**Why.** An event waits less than 50 µs plus one turn. The count of 32 also made short
turns, such as those of timers, look several times as often.

**Sources disagree.** The [driver page](../driver.md#open) still says that the bounds are
not tuned. That holds for 255 turns and for the watchdog.

**What would change it.** Measurements over TCP or a physical network. The clock read
costs about 25 ns after each turn.
