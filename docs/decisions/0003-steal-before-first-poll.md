# 0003 Stealing before the first poll

**Question.** What may an idle worker take from a busy one?

| Option | Result |
| --- | --- |
| Nothing, `Runtime::new` | Default |
| Jobs that were never polled, `with_work_stealing` | Opt-in |
| Started tasks | See 0002 |

**What was tried.** 256 CPU jobs that all prefer one of two workers took a median of
5.00 ms with fixed placement and 2.20 ms with stealing, see
[performance](../performance.md#owner-local-reuse-and-direct-worker-admission). A second
set of samples of the same probe is in [runtime](../runtime.md#skew-probe). The load was
chosen to favor stealing.

Waking all peers for each job was replaced by waking at most one, see
0004. Searching the inbox was replaced by links, see 0030.

**Decision.** Keep stealing as an option. `spawn_on` always pins a job.

**Why.**

- A job that was never polled has no pinned address in use and no registered waker, so
  its reservation can move with it. The [model](../stealing.md) covers this.
- The fanout page asks to [evaluate contention](../runtime.md#optional-work-stealing)
  before enabling it. That was not done, which may be why it is off (inferred).
- No reason recorded for the default, nor for taking the newest job.

**What would change it.** A comparison under even load and with many workers, or the
prototype of tasks that move, which would replace both forms.
