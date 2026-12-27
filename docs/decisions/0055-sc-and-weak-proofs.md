# 0055 SC and weak-memory proofs

**Question.** What does a proof have to show before an atomic may use a weaker ordering?

| Tool | Shows | Does not show |
| --- | --- | --- |
| Verus with vstd atomics | Ownership and states, with sequentially consistent steps | Visibility |
| Verus with iRC11 | Visibility under stated histories | That the native atomics produce those histories |
| Loom | Small executions with weak memory | All executions |
| Miri | The executions that ran | All others |

**What was tried.** The [first lemma](../memory.md#optional-irc11-run) covers a flag that
publishes data. With a relaxed flag it fails, and Loom finds the stale read. Later
clients cover the queues, the slots and the [driver token](../driver.md#private-driver-token-visibility).

**Decision.** Never carry a sequentially consistent proof over to a weaker ordering. The
[design](../design.md#verification-architecture) states this as a rule. Such a change
needs its own iRC11 or Loom evidence.

**Why.** A proof with sequentially consistent steps cannot see a stale read.

**What it gave.** Acquire and release in AtomicSlot took 4.50 ns for each pair against
9.71 before, see [the comparison](../atomic-slot.md#b55-ordering-comparison). No part of
the runtime uses that type.

**Costs.** iRC11 needs a separate build of an experimental verifier. The combined script
took [570 s](../memory.md#reproducing-weak-ci) before it was split into two jobs.

**What would change it.** The [optimization list](../optimization.md#decisions) also asks
for a measurement first. A stable Verus with weak memory would lower the cost.
