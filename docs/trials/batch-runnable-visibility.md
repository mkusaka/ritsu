# Select a runnable privately for any singleton driver callback

- Board ID: `batch-runnable-visibility`; latest stage: Rejected.
- Rounds: 2; latest result: 1/1 runnable hidden by private selection.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2026-12-30

**Plan:** Select a runnable privately for any singleton driver callback; Reject any work stranded across a blocking callback.

**Do:** [Scheduler experiment](../research-scheduler.md), [ARM64 follow-up: decision 0291](../research-light-load.md#decision-0291); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A forwarding callback stopped after scheduling hid 1 of 1 runnable tasks from a peer in the replay, against 0 of 1 when only a known runtime wake could bypass publication.

**Act:** [Decision 0231](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2026-12-28

**Plan:** New core: collect the tasks of a batch apart until all wakers were called; use the workload and limit in the linked record.

**Do:** [design](../task-core-queues.md#how-it-is-built); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A waker is code of the program, and one that blocked for 50 ms hid the tasks woken before it for that time; they now go into the queue at once and move afterwards.

**Act:** [Decision 0164](../decisions.md#decisions) closes this approach; later evidence: see the next round.
