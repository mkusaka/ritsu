# 0048 The blocking pool

**Question.** Where does blocking work run, and who limits it?

| Option | Result |
| --- | --- |
| A pool that the program creates, `blocking::Pool` | Kept, for a fixed budget and a clean end |
| One shared pool for the process, up to 512 threads | Added for use without setup |
| Files and name resolution in that pool | Replaced by separate queues, 0049 |
| block_in_place | Rejected, 0050 |

**What was measured.** With one general thread asleep for 25 ms, from
[the comparison](../blocking-comparison.md#shared-worker-isolation), p50 on two hosts:

| Probe | Time |
| --- | ---: |
| Same pool with one thread | 25,106 / 25,138 µs |
| Separate queue for files | 31 / 32 µs |

A warm job takes about as long as in Tokio and smol: 26.11, 26.17 and 26.16 µs.

**Decision.** General jobs, files and name resolution have their own threads and
queues: 512, 32 and 8 threads. The queue is bounded, and submitters wait.

**Why.** Otherwise slow files of one client can occupy every blocking thread. The
[security policy](../plan.md#security-policy) asks for this division.

**Not covered.** Clients within one class still share its budget. The limits
[follow Tokio and smol](../runtime.md#shared-blocking-pool) and were not tuned. No reason
recorded for 32 and 8, not in the available logs. The single thread in the test shows the
effect, not the case with 512 threads.

**What would change it.** The task core plans a reserved share for each class below
[one limit for the process](../task-core.md#limits-for-clients).
