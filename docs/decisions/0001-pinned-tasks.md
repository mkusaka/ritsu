# 0001 Pinned tasks

**Question.** May a task change its worker after its first poll?

| Option | For | Against |
| --- | --- | --- |
| Stay with the owner | The owner alone polls and destroys. No handoff of a started future | A busy worker delays all its started tasks |
| Move when another worker is idle | Uses free workers | Needs an argument for pinning, wakes and sockets |

**What was tried.** Only the cost of staying was measured. No version that moves
started tasks exists.

| Measurement | Result | Source |
| --- | --- | --- |
| 16 active jobs, 8 on each worker against 16 on one | 21.52 against 39.92 ms, 1.85 times | [skew](../../perf/started-skew.md#measurements) |
| 1,000 connections, all on one worker | 256 / 261 thousand replies/s. Tokio 500 / 503 | [defaults](../defaults.md#skew) |
| Polls of 1 ms on one worker, p99 of its own sockets | About 4.1 ms. Tokio 2.2 to 2.3 ms | [defaults](../defaults.md#skew) |
| Same, p99 of the other worker's sockets | About 55 µs. Tokio 2.3 ms | [defaults](../defaults.md#skew) |

**Decision.** Pinning was the first step of the [design](../design.md), not a final
choice. It is still in force. The [plan](../plan.md#direction-from-2026-12-27) now has a
prototype of tasks that move, 0002.

**Why the plan changed.** The owner set the goal of light M:N tasks and agreed to the
[direction](../plan.md#direction-from-2026-12-27) on 2026-12-27 (stated afterwards). One
stuck task should also not stop neighbours that could move, see the
[design rules](../plan.md#security-policy).

**Earlier advice.** The skew page suggests splitting work before moving a started task.
The plan goes further.

**What would change it.** The [limits of the prototype](../task-core.md#limits-for-the-prototype-fixed-in-advance)
were fixed before its first measurement. The owner decides on the results.
