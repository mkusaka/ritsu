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
- It is off because the [first version](https://github.com/mkusaka/ritsu/blob/f92cc3d0/docs/runtime.md)
  woke all available peers for each job, could scan every pinned entry, and asked to
  evaluate contention first. The [design](../design.md#verification-architecture) also
  asks for a measurement of skew and both proofs.
- 0004 and 0030 removed the first two costs. No later measurement decided the default.
- Taking the newest job dates from the same version. No reason recorded, also not in the
  available logs.

**What would change it.** A comparison under even load and with many workers, or the
prototype of tasks that move, which would replace both forms.
