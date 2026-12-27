# 0017 Timers in the driver

**Question.** Which thread fires the timer of a task?

| Option | Result |
| --- | --- |
| One timer thread for the process | Still used without the worker driver, for foreign executors and as a fallback |
| The worker that polled the timer | In use with the worker driver |

**What was tried.** With 1,000 periodic timers beside 5,000 idle connections. Ratios are
worker driver to reactor thread, all for p99.

| Version | Ratio | Source |
| --- | --- | --- |
| Timer thread wakes the worker | 54 to 97 µs later. Broke the limit of 1.10 in one of two runs | [runs](../defaults.md#two-runs-after-skipping-unneeded-looks) |
| Worker fires its own timers | 0.63 to 1.04 | [runs](../defaults.md#two-runs-with-timers-owned-by-the-worker) |

On Linux a timerfd ends the sleep. The driver page explains
[why not a timeout](../driver.md#timers): epoll_wait counts milliseconds, and both forms
may end late by the timer slack.

**Decision.** The worker fires its own timers since
[bec72913](https://github.com/mkusaka/ritsu/commit/bec72913).

**Why.** The timer thread had to interrupt a sleeping worker. That step is gone.

**Open.** On a Mac, instructions fell by 3 to 6% but
[cycles did not](../defaults.md#workers-that-fire-their-own-timers). The cause is not known.

**What would change it.** Driver B of the [prototype](../task-core.md#driver-two-candidates)
needs only one store of timers.
