# Large downloads through hyper

How Ritsu receives a body of several GiB through [ritsu-compat](../crates/ritsu-compat/README.md),
against hyper on Tokio with `TokioIo`. The [driver](../perf/receive.py), the
[programs](../perf/receive) and the [workflow](../.github/workflows/receive.yml) can repeat it.

The rule and the scenarios were fixed before the first run.

**In short, before any change:** the default of ritsu-compat misses the rule everywhere
except with four connections of HTTP/2 over TLS, where it is unclear. With the connection
and its consumer on one worker, HTTP/2 is about level with Tokio, and HTTP/1.1 is not. A run
with [larger reads](#larger-reads) is still to come.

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
| distance, a round trip of 20 ms | HTTP/2 with TLS and five settings of hyper, no verdict | 1 | 0.25 |

| Variant | Way from the socket to hyper |
| --- | --- |
| tokio | `TokioIo`, the reference |
| ritsu | `Compat` as it is, what a user gets without any option |
| own-N, thread-N | A buffer of the connection or of the thread, up to N KiB, then a copy |
| direct-N | The memory of hyper, up to N KiB. The one unsafe step is in hyper-util |
| +near | The connection and its consumer on one worker, with `HyperExecutor::on_worker` |

## First run

[Run 52177865152](https://github.com/mkusaka/ritsu/actions/runs/52177865152) at 4784c330, before
any change. Ratios to Tokio, lowest to highest of three hosts. All variants and hosts are
in [the summary](../perf/receive-52177865152.csv).

| Protocol, connections | ritsu, throughput | CPU per GiB | Rule | ritsu+near, throughput | CPU per GiB | Rule |
| --- | ---: | ---: | --- | ---: | ---: | --- |
| h1, 1 | 0.07 to 0.15 | 6.58 to 19.58 | misses | 0.35 to 0.57 | 2.36 to 2.52 | misses |
| h1, 4 | 0.19 to 0.42 | 2.41 to 4.93 | misses | 0.39 to 0.54 | 2.09 to 3.41 | misses |
| h2, 1 | 0.82 to 1.08 | 1.73 to 2.22 | misses | 1.03 to 1.04 | 1.10 to 1.10 | misses |
| h2, 4 | 0.71 to 1.01 | 1.06 to 1.11 | misses | 1.03 to 1.05 | 0.94 to 1.01 | good enough |
| h1-tls, 1 | 0.25 to 0.26 | 3.18 to 3.99 | misses | 0.72 to 1.58 | 0.65 to 1.31 | unclear |
| h1-tls, 4 | 0.37 to 0.55 | 1.62 to 1.91 | misses | 0.63 to 0.81 | 1.22 to 1.71 | misses |
| h2-tls, 1 | 0.69 to 1.11 | 1.09 to 1.89 | misses | 0.94 to 1.27 | 0.77 to 0.91 | unclear |
| h2-tls, 4 | 0.81 to 1.05 | 0.91 to 1.01 | unclear | 0.97 to 1.03 | 0.89 to 1.04 | good enough |

The settings at a distance have no result. Transfers of both runtimes got stuck at 5 MiB/s
after single losses of packets of 64 KiB, the size on loopback, until the job ran out of
time. The scenario now uses packets of 1,500 bytes.

The hosts disagree widely about one connection of HTTP/1.1 with TLS, and nobody has
looked into that.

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

### What is left for HTTP/1.1

A profile of both clients on the Mac, h1-tls on one worker: decryption, the system call and
copies take most of the time on both. Only Ritsu clears memory, with 9.5% of the samples, and
copies take 16.7% in place of 12.6%. So clearing 256 KiB at a time costs more than the time
for 8 KiB suggests.

**Dropped:** letting rustls read from the socket itself saves the copy of the ciphertext. Over
7 interleaved rounds the CPU time stayed at 0.80 against 0.81 s for HTTP/1.1 and 1.04 against
1.06 s for HTTP/2, while socket reads rose from 58,600 to 68,000 and from 60,800 to 110,900.

### Proposal: what clearing protects

Not built. The memory of a thread serves connections of different clients. Clearing it
protects against three failures:

| Failure | With clearing | Without |
| --- | --- | --- |
| A reader reports more bytes than it wrote | The client gets zeros | It gets plaintext of another client, without an error |
| A reader looks at the memory it is given | It sees zeros | It sees plaintext of another client |
| Something else reads the memory of the process later | At most the present read is there | Up to 256 KiB of old plaintext for each thread |

Sockets report the count of the kernel, and the reader of rustls copies before it counts. If
only these *sealed* readers skipped the clearing, the second failure could not happen, and
the first one would need a bug in rustls, in the standard library or in the loop of
ritsu-tls that adds up several records. That loop is our own code. An offset that is wrong
there would send bytes of one client to another, as Heartbleed did, and no test of a
single connection would notice. Two more conditions would be needed:

- Memory that a sealed reader has left dirty has to be cleared before any other reader.
- `TlsStream` lives in another crate, so the seal would be a hidden trait that anyone can
  implement. It would be a promise and not a guarantee.

**Recommendation: keep the clearing.** It concerns HTTP/1.1 only. A better way to save it is
a buffer that belongs to the connection during a burst and is freed when it has to wait.
Then no memory is shared, and a wrong count can only repeat bytes of the same client. The
first run had this as `own-256`: 3 to 8% less CPU time than `thread-256` for HTTP/1.1 with
TLS on all three hosts, and no clear difference for HTTP/2.

### One failure without an explanation

The program that measures the heap ended once with `IncompleteMessage`, for hyper on Tokio
without TLS. It did not happen again in 75 runs. The driver reports such a failure and goes
on, so that a run cannot hide it.
