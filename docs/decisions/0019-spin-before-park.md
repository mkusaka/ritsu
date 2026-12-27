# 0019 Spinning before a worker parks

**Question.** Should an idle thread poll for work for a moment before it sleeps?

**What was tried.** First in the local executor, then in workers.

| Test | Without | With 128 probes | Source |
| --- | ---: | ---: | --- |
| 8,192 handoffs, CPUs 0 to 3, wall ms | 147.1 | 2.7 | [local](../primitives.md#opt-in-local-handoff-probing) |
| Same, one CPU, wall ms | 13.2 | 13.6 | same |
| 128 rare waits, one CPU, process CPU ms | 14.3 | 18.4 | same |
| Worker driver, 256 tasks of 4 KiB, ns per task | 2,126 | 1,563 | [workers](../progress.md#driver-notifications-and-external-bursts) |
| Same, single tasks, ns per task | 28,068 | 26,546 | same |
| Same, single tasks, spin only in a burst | 28,068 | 28,481 | same |

**Decision.** No default changed. Workers do not spin. A dedicated thread can call
`run_until_with_spin_budget`.

**Why.** Handoff times depend on placement. On one CPU rare waits cost 29% more CPU. The
burst rule raised the CPU cost of single tasks from 18,510 to 19,548 ns.

**Limits of the evidence.** The worker test ran on one shared machine with an
instrumented build. Its gain for large bursts was not followed up.

**What would change it.** A test of idle CPU, mixed I/O and timer tails. The log names
these three as missing.
