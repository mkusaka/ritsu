# 0016 Plain sleep without sockets

**Question.** Where does a worker sleep that has its own I/O queue but no sockets?

| Option | A wake costs |
| --- | --- |
| In its queue | A write to an eventfd, then epoll wakes the thread |
| On a condition variable | A futex wakes the thread |

**What was tried.** Both runs before the change broke one spawn limit for tasks
submitted from outside: 1.16 times on both hosts in one, 1.31 and 1.12 in the other. See
[the runs](../defaults.md#two-runs-with-timers-owned-by-the-worker).

A [count of system calls](../defaults.md#what-a-submission-from-outside-costs) on macOS
found no redundant signals. Only their kind was left to change. On macOS the change
showed no gain. In both later runs on Linux the spawn limit held.

**Decision.** Without sockets and timers the worker uses the condition variable, since
[4d6bcbda](https://github.com/mkusaka/ritsu/commit/4d6bcbda). See
[parking](../driver.md#parking).

**Why.** Nothing but a waker can end that sleep, and only the owner can add a socket or
timer. Tokio does the same for workers that do not hold its driver.

**Limits of the evidence.** The runs before and after used different machines. That the
eventfd caused the slow cells is a guess on the page itself. A probe after the change
found that the worker driver still [needs more time](../progress.md#driver-notifications-and-external-bursts)
than the reactor thread for single submissions on that machine, 28.1 against 26.6 µs.

**What would change it.** A single wait in the kernel that costs no more than a futex.
