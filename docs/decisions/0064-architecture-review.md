# 0064 Reviews of the architecture

**Question.** Do the present parts fit the goals, and which are needed at all?

**What the repository records.**

| Review | Result | Source |
| --- | --- | --- |
| External review, 2026-12-27 | The evidence is strong and the public API is behind it. This set the order of priorities | [plan](../plan.md#current-priorities) |
| Core review, 2026-12-27 | A `spawn_wait` waker could take the park token of a worker. Models of parking must include user callbacks | [plan](../plan.md#proof-backlog) |
| Two reviews of the task core | They contributed to its requirements | [task core](../task-core.md) |

The task to write this log says that a second model took part in a review of the
architecture. No page or commit states that, and none has the text of a review.

**What followed.** The task core lists the [smallest set of mechanisms](../task-core.md#smallest-set-of-mechanisms):
task, scheduler, driver and scope. They would replace the inbox, the return handshake, the
recycler, the reactor and timer threads and the limits for each worker. It follows that
the reviews supported fewer parts (inferred).

**Corrected afterwards.** The first draft had a slot for the latest wake and a limit on
program size. [Earlier measurements](https://github.com/mkusaka/ritsu/commit/09c97630)
moved the slot to a second variant, 0007. The owner made the size a
[recorded value](https://github.com/mkusaka/ritsu/commit/11443b8e) instead of a limit.

**Decision.** Build the prototype first. Nothing of the task core is on main.

**What would change it.** The results of the prototype.
