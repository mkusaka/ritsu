# Large downloads through hyper

How Ritsu receives a body of several GiB through [ritsu-compat](../crates/ritsu-compat/README.md),
against hyper on Tokio with `TokioIo`. The [driver](../perf/receive.py), the
[programs](../perf/receive) and the [workflow](../.github/workflows/receive.yml) can repeat it.

**No result yet.** The rule and the scenarios below were fixed before the first run.

## Rule

- Each sample is a new process that downloads the bytes over loopback and drops them. The
  time starts after 4 MiB on each connection. The CPU time is that of the whole client.
- The server is the same Tokio program for all clients, with two threads on two CPUs. The
  client has two worker threads on two others.
- Both clients use the same versions of hyper and rustls, the same TLS configuration and
  the same counters around the socket.
- The order of the variants rotates with the round and the host. A run has three hosts
  and five rounds.
- **Good enough:** the median of the ratios to Tokio within a round is at least 0.95 for
  the throughput and at most 1.05 for the CPU time per GiB, on every host. **Misses:** one
  of the two fails on every host. Anything else is unclear.

## Scenarios

`python3 perf/receive.py plan` prints them.

| Group | Protocols | Connections | GiB |
| --- | --- | --- | ---: |
| plain | HTTP/1.1, HTTP/2 | 1, 4 | 4 |
| tls | HTTP/1.1, HTTP/2 | 1, 4 | 2 |
| distance, a round trip of 20 ms | HTTP/2 with TLS and six settings of hyper, no verdict | 1 | 0.25 |

| Variant | Way from the socket to hyper |
| --- | --- |
| tokio | `TokioIo`, the reference |
| ritsu | `Compat` as it is, what a user gets without any option |
| own-N, thread-N | A buffer of the connection or of the thread, up to N KiB, then a copy |
| direct-N | The memory of hyper, up to N KiB. The one unsafe step is in hyper-util |
| +near | The connection and its consumer on one worker, with `HyperExecutor::on_worker` |
