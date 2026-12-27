# Polling and socket waiters at 1,000 connections

Keep the 50 µs busy-turn threshold. Doubling it helped small messages
in seven of eight rounds on AMD but only three of eight on Intel. On
AMD the 64-byte median p99 rose from 2,541 to 2,743 µs. Halving it
lowered median throughput for small messages on both machines.

## Polling interval

Each entry gives median replies per second and median round p99 in µs.
All runs used Unix sockets. The paced case targeted 20,000 replies/s.
The server used two workers on two CPUs and the client ran on the other
two CPUs. Each cell has eight 2 s measurements after 500 ms of warmup.
Variant order rotated each round, with the case order reversed on odd
rounds. Each comparison is within one shared Linux runner.

| CPU and load | 25 µs | 50 µs | 100 µs | Tokio |
| --- | ---: | ---: | ---: | ---: |
| AMD, 64 B closed | 466624 / 2710 | 468522 / 2541 | 473796 / 2743 | 507634 / 2375 |
| AMD, 16 KiB closed | 231887 / 5323 | 236239 / 5268 | 236640 / 5360 | 229969 / 5177 |
| AMD, 64 B paced | 20000 / 77 | 19998 / 85 | 20000 / 78 | 20000 / 93 |
| Intel, 64 B closed | 683435 / 1630 | 699042 / 1616 | 691213 / 1606 | 802503 / 1429 |
| Intel, 16 KiB closed | 331178 / 3381 | 328418 / 3445 | 330070 / 3371 | 327044 / 3330 |
| Intel, 64 B paced | 20000 / 171 | 20000 / 157 | 20000 / 164 | 20000 / 207 |

Tokio won every paired 64-byte closed round against every interval.
At 50 µs the server used 4.25 vs 3.80 CPU µs per reply on AMD and
2.85 vs 2.36 on Intel. For 16 KiB the throughput gap disappeared,
but the default p99 still exceeded Tokio on both hosts. Paced delivery
had lower p99 than Tokio on both hosts. The thresholds bound the time
between checks only when turns return promptly.

- [AMD EPYC 9V74](../perf/poll-amd.csv), server CPUs 0,1 and client
  CPUs 2,3. [Measurement job](https://github.com/mkusaka/ritsu/actions/runs/52075865919/job/161020994385) at 64b7e138.
- [Intel Xeon 6975P-C](../perf/poll-intel.csv), server CPUs 0,2 and client
  CPUs 1,3. [Measurement job](https://github.com/mkusaka/ritsu/actions/runs/52076555235/job/161023190151) at aa077a8a.
  Its separate proof job failed on work in progress. Only the release
  benchmark is evidence here.

Both runs used stable 1.101.0. From the repository root, raise the
descriptor limit to 65536 and run `python3 perf/poll_intervals.py`.
It builds disposable copies of HEAD and emits POLL_SAMPLE JSON lines.
Replay the archived rows with `python3 perf/poll_report.py perf/poll-amd.csv perf/poll-intel.csv perf/poll-edges.csv`.
These samples do not cover TCP, physical networks or idle energy.

## Waiter representation

Run `python3 perf/poll_intervals.py edges` to keep the same 50 µs
threshold but switch the readiness registration. The [third job](https://github.com/mkusaka/ritsu/actions/runs/52076849723/job/161024132649)
at 20560273 ran nine rounds on an AMD EPYC 7763, server CPUs 0,1
and client CPUs 2,3. [Raw rows](../perf/poll-edges.csv) use 50 for
the default implementation. The units and warmup match the table above.

| Load | Default | inline-readiness | Tokio |
| --- | ---: | ---: | ---: |
| 64 B closed | 399213 / 3128 | 402174 / 3044 | 451197 / 2654 |
| 16 KiB closed | 208765 / 5446 | 209941 / 5828 | 209579 / 5803 |
| 64 B paced | 20000 / 70 | 20000 / 66 | 20000 / 94 |

The inline path won six of nine paired throughput rounds for each
closed case. Median throughput changed by less than 1% and 16 KiB p99
grew by 7%. Keep the feature opt-in. Neither experiment explains the
small-message CPU gap. Measure syscall and wake counts per delivered
reply next.

## Why fewer polls do not guarantee higher throughput

Two separate probes follow the 64-byte closed case at 1,000 connections.
Use these for diagnosis only. Neither is an uninstrumented measurement.

[Tracing](https://github.com/mkusaka/ritsu/actions/runs/52077836410/job/161027250495)
the server with `python3 perf/socket_calls.py` counted calls from startup
through shutdown, including warmup. Build the two defaults binaries first
using `cargo +stable build --release --locked --manifest-path perf/Cargo.toml --bin defaults_server --bin defaults_client`.
The [records](../perf/socket-calls.jsonl) contain four alternating pairs.
Each syscall entry gives calls followed by failures. Per 1,000 sendto calls
the Ritsu process issued 83.6–85.8 epoll waits and Tokio issued 10.7–11.2.
No sendto failed. These ratios include setup work. The tracer slows syscalls
and can make a worker reach its elapsed-time threshold sooner. Its sample
counts cover only the timed window, so they are not the denominator.

[A second probe](https://github.com/mkusaka/ritsu/actions/runs/52078715527/job/161030093374)
used relaxed counters in a disposable build at 46ed3c64. Run
`python3 perf/poll_probe.py` on Linux with four CPUs and the same descriptor
limit. On an AMD EPYC 9V45 the server used CPUs 0 and 1. The client used
2 and 3. Each interval had eight 2 s rounds, with 500 ms warmup. The
[raw rows](../perf/worker-batches.csv) also include Tokio as an uninstrumented
reference. Its zero counters mean the probe did not run on that path.

| Interval | Busy service calls per 1,000 replies | Events per busy call | Replies/s | p99 µs |
| --- | ---: | ---: | ---: | ---: |
| 25 µs | 127.5 | 8.2 | 553366 | 2245 |
| 50 µs | 65.5 | 15.7 | 565431 | 2028 |
| 100 µs | 33.9 | 29.9 | 555964 | 2308 |

All entries are medians of per-round values. Busy calls count successful
non-sleeping service passes, including those with zero events. In every
Ritsu round fewer than 0.08% were empty and fewer than 0.006% filled the
event vector. Sleeping passes varied from 0 to 16,112 per round and are
counted separately. Samples of the counters are not an atomic snapshot.
Larger batches nearly halved the rate of busy service but did not improve
median throughput on this host. Keep the polling interval and vector size.

## Transfer checkpoints

Native streams currently check the cooperative budget both in the exact
transfer loop and in the readiness operation. A [disposable build](https://github.com/mkusaka/ritsu/actions/runs/52079300990/job/161031988393)
at 74417544 omitted the outer check. Run
`python3 perf/poll_intervals.py checkpoints` to repeat on the same
workloads. The [nine rounds](../perf/checkpoint-matrix.csv) ran on an
AMD EPYC 7763, using CPUs 0 and 1 for the server and 2 and 3 for the
client. The table gives replies/s and median round p99 in µs.

| Load | Default | Inner check only | Tokio |
| --- | ---: | ---: | ---: |
| 64 B closed | 399772 / 3087 | 399648 / 2926 | 453723 / 2603 |
| 16 KiB closed | 200166 / 5723 | 197827 / 8272 | 203365 / 5690 |
| 64 B paced | 20000 / 82 | 19995 / 81 | 20000 / 112 |

The 64-byte CPU time stayed at 4.98 µs per reply in both Ritsu builds.
The echo future remained 640 bytes against 216 for Tokio. Retain the
outer checks. Generic readers and writers can always return ready and
need not implement their own budget. Removing a checkpoint also changes
how often a hot task yields. The experimental build is for this benchmark
only. Replay both probes with
`python3 perf/poll_report.py perf/worker-batches.csv perf/checkpoint-matrix.csv`.

## Cross-crate inlining

A [nine-round run](https://github.com/mkusaka/ritsu/actions/runs/52080145604/job/161034700301)
at 478f36d4 added inline hints to the native readiness operations,
exact stream helpers and transfer loops in a temporary build. The
AMD EPYC 7763 used CPUs 0 and 1 for the server and 2 and 3 for the
client. Run `python3 perf/poll_intervals.py inlining` to repeat, or
`python3 perf/poll_report.py perf/inline-matrix.csv` to summarize
the [rows](../perf/inline-matrix.csv). Units are replies/s and µs.

| Load | Default | Inline hints | Tokio |
| --- | ---: | ---: | ---: |
| 64 B closed | 411082 / 2862 | 412511 / 3002 | 463114 / 2610 |
| 16 KiB closed | 208103 / 5757 | 208815 / 5530 | 209688 / 5609 |
| 64 B paced | 20000 / 72 | 20000 / 72 | 20000 / 93 |

Hints won five paired rounds in each closed case. The throughput change
was below 0.4%, and the smaller frame saw a worse median p99. Keep the
production attributes unchanged. An inline hint does not prove the
compiler actually inlined any call.
