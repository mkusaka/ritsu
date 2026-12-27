# 0010 One I/O queue for each worker

**Question.** Do workers share one epoll or kqueue instance?

| | One shared queue | One queue for each worker |
| --- | --- | --- |
| Socket moves to another thread | Nothing to do | The registration moves |
| Event for another worker | The poller has to wake it | Rare after the move |
| Poller starts a long poll | Someone has to take over | Others poll their own queue |

The full comparison is in [the driver](../driver.md#decision).

**What was tried.** Only the second form was built. With one worker blocked for 50 ms,
p99 of the other worker's sockets was 44 to 46 µs. In Tokio, which shares one queue, it
was 48 to 49 ms, see [skew](../defaults.md#skew). The two runtimes differ in more than
the queue.

**Decision.** One queue for each worker. A socket moves once to the worker that uses
it. If it is used elsewhere after that, it moves to the reactor thread for good.

**Why.** A started task never leaves its worker. With a shared queue about half of all
events would still cross threads with two workers. That figure is an argument in the
driver page, not a measurement.

**Costs.** The registration has to move, and a watchdog has to serve the queue of a
stuck worker.

**What would change it.** Tasks that move remove the main reason, 0066. The prototype builds
[both forms](../task-core.md#driver-two-candidates). The shared one is rejected if it has
over 10% less throughput or 15% higher p99.
