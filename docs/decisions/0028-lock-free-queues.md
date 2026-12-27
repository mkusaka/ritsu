# 0028 Mutex against lock-free queues

**Question.** Should wakes and admission avoid a lock?

**What was tried.**

| Candidate | Against | Result | Source |
| --- | --- | --- | --- |
| Seven byte tickets in one word, 8 producers | Mutex and VecDeque | 8.3 against 20.7 ms | [queue](../queue.md#localexecutor-inbox-probe) |
| BoxQueue, 2 pairs of threads | concurrent-queue | 2.20 against 1.57 ms | [storage](../storage.md#comparison) |
| Ticket workers, skewed jobs | Mutex inbox | 3.8% slower | [old page](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-pool.md) |
| Atomic slots | Mutex inbox | Six limits broken | [defaults](../defaults.md#atomic-slots-against-the-mutex-inbox) |

**Decision.** Workers, channels and the local executor use a mutex. The ticket word is
used in the [mailbox](../mailbox.md), whose values are still locked.

**Why.**

- The one clear gain is for bytes with a fixed receiver. It did not carry over to
  workers.
- The rule for [adoption](../plan.md#b2-lock-free-adoption) asks for a repeatable gain and
  a proof with weak memory. See 0055.
- The common return of capacity already avoids the lock with
  [one atomic counter](../runtime.md#returning-admission-capacity).

**Limits of the evidence.** No run had more than two workers under the fixed limits.
Contention for the inbox should grow with workers, so this is the least tested part
(inferred).

**What would change it.** A profile that shows the inbox lock as a cost with 8 or more
workers. The prototype keeps the mutex as the reference for such a test, 0065.
