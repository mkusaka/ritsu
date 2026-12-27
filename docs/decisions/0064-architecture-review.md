# 0064 Reviews of the architecture

**Question.** Do the present parts fit the goals, and which are needed at all?

**Two earlier reviews**, both on 2026-12-27, are in the plan. One found the evidence
strong and the public API behind it, and set the [priorities](../plan.md#current-priorities).
The other found that a `spawn_wait` waker could take the
[park token](../plan.md#proof-backlog) of a worker.

**Reviews with a second model.** Stated afterwards, 2026-12-27. The model was gpt-6.3-astra,
always read-only, on the same day.

| Round | Result |
| --- | --- |
| 1, architecture | Named unbounded shutdown of services, a deadlock of parent and child at capacity and exceptions in the cancellation contract. Returning capacity needs no concurrent protocol |
| 2, direction | Both reviewers advised to commit to pinned tasks. Withdrawn after the owner stated the goal of M:N tasks like those of Go |
| 3, security | The execution right also covers destruction. "One stuck task does not stop its neighbours" cannot be promised as written |
| 4, mechanisms | Four are enough: task, scheduler, driver and scope, see [task core](../task-core.md#smallest-set-of-mechanisms) |

**Advice not followed.**

| Advice | Instead |
| --- | --- |
| One readiness queue as the first design | Both forms are prototyped, 0066 |
| An explicit capability for a spawn without limit | `spawn` inherits the scope, 0046 |
| A preferred slot from the start | Plain FIFO first, because of the [measurement](../../perf/wake-order.md), 0007 |

**Decision.** Build the prototype first. Nothing of the task core is on main.

**What would change it.** The results of the prototype.
