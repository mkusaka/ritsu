# 0031 Allocations of a task

**Question.** How many allocations does a task need, and can they be reused?

| Step | Allocations | Source |
| --- | --- | --- |
| Local spawn, 16,384 tasks, first version | 49,280 | [performance](../performance.md#results) |
| With recycled signal and join cell | 16,512 | [recycler run](../performance.md#owner-local-reuse-and-direct-worker-admission) |
| Submission to a worker, one shared control block | 3 to 2 | [runtime](../runtime.md#shared-remote-ownership) |
| Spawn and join on a worker | 3 on Linux, 5 on macOS, Tokio 1 | [optimization](../optimization.md) |

**Decision.** The local executor keeps up to 256 empty pairs, see
[recycler](../recycler.md). One allocation for a task on a worker is open, 0032.

**Why.** Reuse needed no unsafe code. A pair is reused only if nobody else holds it, so
an old waker cannot reach a new task.

**Why macOS needs more.** Stated afterwards, 2026-12-27. The standard Mutex allocates there at
its first lock. A small program confirmed it.

**What was tried for one allocation.** The [backends](0005-worker-backends.md) Inline and Embedded, and
[compact](0006-local-executors.md). Embedded saved memory for each suspended task but cost more CPU. It
also keeps the whole task alive while a waker leaks: 1,160 bytes against 84 with a
capture of 1,024 bytes, see [memory](../defaults.md#memory).

**Limits of reuse.** Cold bursts, large results and kept wakers still take about
[three allocations](../performance.md#dispatch-and-storage-probes) for each task.

**What would change it.** The prototype uses one `Arc` for each task and is rejected
with [more than one allocation](../task-core.md#limits-for-the-prototype-fixed-in-advance).
Large futures get their own box, so that a leaked waker keeps less.
