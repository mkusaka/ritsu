# 0063 Optimizations rejected for now

**Question.** Which known techniques does Ritsu leave out?

The [list](../optimization.md#decisions) comes from a review of the code. It names most
ideas without a reason. The table separates what the repository shows.

| Idea | Evidence in the repository |
| --- | --- |
| Timer wheel | Measured, see 0018 |
| Busy polling | Not measured for sockets. Spinning before a park was, see 0019 |
| Weaker atomics | Need a measurement and a proof, see 0055 |
| Intrusive channel lists | None. They would need unsafe code (inferred) |
| MSG_ZEROCOPY | None |
| splice and sendfile by default | None |
| EPOLLEXCLUSIVE | None. One queue for each worker leaves it little use (inferred) |
| Arena for tasks | Stated: tasks end in any order, so an arena would hold their memory |
| Arena for a connection | Stated: it keeps the peak that a client chose |
| compact_str for received fields | Stated: offsets into the buffer serve better, and values are bytes |

**Decision.** Do not work on these now. An arena for one request and compact_str for
text that the program builds are accepted ideas.

**Why.** The page puts [other work first](../optimization.md#independent-of-the-task-core):
allocations in HTTP and system calls in accept. It says to count first, then measure time.

**What would change it.** A profile of a real load that names one of these costs. Large
files or bodies would be a reason to test splice, sendfile or MSG_ZEROCOPY (inferred).
