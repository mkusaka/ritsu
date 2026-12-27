# 0020 Inline readiness

**Question.** Should one reader and one writer have a fixed place in the socket's record,
in place of the general wait queue?

**What was tried.** The feature `inline-readiness` against the default.

| Test | Default | Inline | Source |
| --- | ---: | ---: | --- |
| Two CPUs, TCP p50 | 17.7 µs | 27.2 µs | [first pairs](../io.md#linux-readiness-registration-and-loopback-cost) |
| Two CPUs, TCP p50, after Event had its own inline head | 27.50 µs | 27.29 µs | [repeat](../io.md#immediate-edge-retries-and-the-inline-event-head) |
| One CPU, UDP p99 | 12.23 µs | 14.05 µs | same |
| 1,000 connections, 64 bytes, replies/s | 399,213 | 402,174 | [polling](../polling.md#waiter-representation) |
| 1,000 connections, 16 KiB, p99 | 5,446 µs | 5,828 µs | same |

**Decision.** Keep the feature off by default.

**Why.** Its first advantage was an exchange without allocations. The default reached
that too, once Event stored its first listener inline. What remains is below 1% of
throughput, with mixed tails.

**Cost of keeping it.** Two registration paths need tests and proofs.

**What would change it.** The pages ask for a repeat on isolated CPUs with counts of
system calls. If that shows no gain, the feature could go (inferred).
