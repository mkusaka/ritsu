# Large downloads through hyper

How Ritsu receives a body of several GiB through [ritsu-compat](../crates/ritsu-compat/README.md),
against hyper on Tokio with `TokioIo`. The [driver](../perf/receive.py), the
[programs](../perf/receive) and the [workflow](../.github/workflows/receive.yml) can repeat it.

The rule and the scenarios were fixed before the first run. **There is no verdict yet.**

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

## Counts

For one connection and 1 GiB, from the [first run](https://github.com/mkusaka/ritsu/actions/runs/52177865152)
on Linux with the code before any change. `ritsu` read at most 8 KiB at a time.

| | System calls | of them futex | Reads by hyper | Heap when idle afterwards, bytes |
| --- | ---: | ---: | ---: | ---: |
| h1, tokio | 7,180 | 1,668 | 16,621 | 373,270 |
| h1, ritsu | 542,700 | 270,600 | 135,300 | 42,816 |
| h1, ritsu+near | 210,488 | under 100 | 132,363 | 43,227 |
| h1, thread-256+near | 8,256 | under 100 | 20,182 | 328,945 |
| h1-tls, tokio | 87,652 | under 100 | 5,468 | 457,588 |
| h1-tls, ritsu | 502,848 | 257,960 | 132,123 | 101,978 |
| h1-tls, ritsu+near | 117,324 | under 100 | 131,562 | 103,624 |
| h2-tls, tokio | 67,724 | 1,552 | 131,073 | 73,010 |
| h2-tls, ritsu | 205,796 | 137,408 | 196,609 | 114,431 |
| h2-tls, ritsu+near | 68,760 | under 100 | 196,609 | 115,858 |

- The system calls come from strace, which slows the client down. The reads come from
  another run without it, so the two columns differ where a fast client finds less.
- A body that nobody consumes holds up to 0.6 MB with HTTP/1.1 and 2.2 MB with HTTP/2, on
  both runtimes. That is the flow control window of hyper. A dropped request leaves less
  than 100 bytes for each connection.

## Larger reads

Reads by hyper used to end after 8 KiB, and with TLS after one record. Now one read goes
on over all records that are there, and `Compat` offers up to 256 KiB. CPU time of the
client for 1 GiB, medians of 5 interleaved rounds on a Mac with a load of about 300. They
show a direction and are no verdict.

| | Tokio | Before | After |
| --- | ---: | ---: | ---: |
| h1-tls, one worker, s | 0.50 | 1.16 | 0.82 |
| h1-tls, default, s | 0.50 | 2.17 | 1.22 |
| h2-tls, one worker, s | 0.86 | 0.98 | 0.98 |
| h2-tls, default, s | 0.86 | 1.32 | 1.40 |

**HTTP/2 gains nothing**, because the h2 crate asks for about 8 KiB at a time. The rounds
of its default spread from 1.26 to 1.53 s, so the last row shows no difference.

**An idle HTTP/1.1 connection keeps more**, because hyper's own buffer grows with full reads
and is not given back. Heap after 4 MiB on macOS: 47 to 472 KB without TLS and 104 to
535 KB with TLS. On Linux Tokio keeps 373 and 458 KB. HTTP/2 stays at about 0.1 MB.

A small message pays for the clearing. [This program](../perf/receive/src/bin/small.rs)
measures it without a socket: 101 ns in place of 5 for a read of 64 bytes, and 2.3 µs once
for the first one after a large burst.
