# 0063 Optimizations rejected for now

**Question.** Which known techniques does Ritsu leave out?

The [list](../optimization.md#decisions) comes from a review of the code. The reasons
marked with * were stated afterwards, 2026-12-27.

| Idea | Reason |
| --- | --- |
| MSG_ZEROCOPY, splice, sendfile by default | Buffers stay owned until completion, a pipe costs extra, TLS cannot use them, small messages gain nothing * |
| EPOLLEXCLUSIVE | A listener has one owner, so there is no herd to avoid * |
| Busy polling, SO_BUSY_POLL | Polling costs CPU *. For spinning before a park see 0019 |
| Intrusive channel lists | Channels already use a VecDeque, without a node for each message * |
| Weaker atomics and padding | Wait for a measurement of contention *. Weaker atomics also need a proof, 0055 |
| Timer wheel | Measured, 0018 |
| Arena for tasks | Tasks end in any order, so an arena would hold their memory |
| Arena for a connection | It keeps the peak that a client chose |
| compact_str for received fields | Offsets into the buffer serve better, and values are bytes |

**Decision.** Do not work on these now. An arena for one request and compact_str for
text that the program builds are accepted ideas.

**Why.** The page puts [other work first](../optimization.md#independent-of-the-task-core):
allocations in HTTP and system calls in accept. It says to count first, then measure time.

**What would change it.** A profile of a real load that names one of these costs. Large
files or bodies would be a reason to test splice, sendfile or MSG_ZEROCOPY (inferred).
