# 0045 Bounded admission and scopes

**Question.** What limits the number of tasks, and what happens at the limit?

| Option | Result |
| --- | --- |
| No limit, as in Tokio and smol | Not taken as the default. A client could use all memory |
| A limit for each worker, 1,024 by default | In use |
| A limit for each scope | Planned, 0046 |

**What was built.** `spawn` fails with Full and returns the future. `spawn_wait` waits
in arrival order. Both have forms for one worker, see
[admission](../runtime.md#admission-and-wakeups).

**What was measured.** With 32 places and small jobs, p99 of admission was 0.97 µs
against 6.36 µs for Tokio with a semaphore, on a loaded machine. See
[spawn-wait](../../perf/spawn-wait.md). No source measures the cost of the bound itself.
The fence for each release is [listed as not measured](../runtime.md#waiting-for-capacity).

**Decision.** The bound stays until the task core changes. The plan first said to keep
it as a strength. [Later](https://github.com/mkusaka/ritsu/commit/09c97630) it moved the
bound to a scope.

**Why it moves.** The runtime cannot know who a client is, and the application can. A
limit for each worker counts all clients together. See
[limits for clients](../task-core.md#limits-for-clients).

**The default of 1,024** came with the [runtime builder](https://github.com/mkusaka/ritsu/commit/fc4cffe7)
as a constant. It was chosen without evidence (stated afterwards, 2026-12-27).

**Known problem now.** A task keeps its place while it waits for another one. If all
running tasks wait, none can go on. The demo has to
[compute its capacity](../demo.md#surprising) by hand for this reason.

**What would change it.** The prototype fails if a spawn without a limit needs any
atomic operation for limits.
