# 0005 Worker backends

**Question.** Which queue and task storage should a worker use?

| Backend | Idea |
| --- | --- |
| Mutex | A locked inbox and a local executor. The reference |
| Ticket | Wakes as byte tickets in one atomic word |
| Inline | Job and result in one pinned allocation |
| Atomic, AtomicSlots | Admission and stealing without the inbox lock |
| Embedded | The wake signal inside the task allocation, up to a size limit |

**What was tried.**

| Comparison with Mutex | Result | Source |
| --- | --- | --- |
| Ticket, skewed jobs | 2.195 against 2.114 ms | [old page](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-pool.md) |
| Embedded, CPU per reply at a fixed rate | 2.3 to 3.7 times | [limits](../defaults.md#limits-applied) |
| Embedded, spawn from a worker with 1,024 bytes | 1.3 to 1.5 times the time | same |
| Embedded, suspended task without capture | 136 against 209 bytes | [memory](../defaults.md#memory) |
| Embedded, idle runtime with two workers | 238,880 against 2,464 bytes | same |
| AtomicSlots | Six limits broken on both hosts. 2 of 8 cells gained enough | [run](../defaults.md#atomic-slots-against-the-mutex-inbox) |

**Decision.** Keep Mutex. The owner approved deleting the others with their proofs, in
[89abbc40](https://github.com/mkusaka/ritsu/commit/89abbc40). That removed about 26,000
lines.

**Why.** The limits were fixed before the runs. The best candidate broke them.
Embedding brought nothing there, because slots already reuse their wake signals,
according to an [earlier plan](https://github.com/mkusaka/ritsu/blob/78c75718/docs/plan.md).

**Known weakness.** The socket scenarios used a capacity of 16,384, which put Embedded
at a disadvantage. The spawn limit was broken at the default capacity too.

**What would change it.** The current code cannot repeat these runs. A new queue starts
from the [prototype](../task-core.md#scheduler-first-version) with the mutex as reference.
