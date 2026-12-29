# HTTP/2 server comparison, pilot 1

Freeze before timing. This is a loopback feasibility run, not the dedicated-host
[adoption gate](http2-design.md#is-it-worth-maintaining). No native results yet.

Run `python3 perf/h2.py` on one free four-core Linux runner, stable release,
locked perf/receive workspace. One fresh server on CPU 0 (one worker), one
independent Tokio client on CPUs 1–3 (two workers). Seven pairs per cell,
Tokio first on odd rounds, Ritsu first on even. Warm each connection with a
64-byte reply before starting. Same hyper service and HTTP/2 prior knowledge,
TCP_NODELAY, static 64 KiB body pieces, no manual flush, fixed 1 MiB stream and
8 MiB connection windows in both directions; TLS uses tokio-rustls with h2 ALPN
on both arms. No handshakes in the sample.

Replay [the scripts](../perf/h2.csv) once each over plain and TLS. Columns are
workload, connections, foreground streams per connection, requests per stream,
requests/s (0 means closed loop), simultaneous arrivals per batch. Stream slots
cycle in connection-major order; scheduled times never slide after a late reply.
Mixed holds a GiB response per connection after its first data frame until all small
replies finish. Upload consumes 1 MiB before replying with 64 bytes. Download
streams one GiB. Other responses are 64 bytes. Require 200 and exact body sizes.

Void the pair on any error, timeout (120 s per sample), client CPU ≥ 160% of
one core, any client thread ≥ 90% of a core, a change of thread population,
or fixed-rate p99 dispatch lag ≥ 5 ms. These screens cannot exclude
a serial client bottleneck; confirm saturation with more clients before claiming
capacity. Report only complete seven-pair cells: medians of within-pair Ritsu /
Tokio goodput, server CPU/request and scheduled p99. Record p50 and p99.9 and
Linux process I/O call counts as diagnostics. Sum per-thread `/proc/PID/task/TID/schedstat` runtime deltas; no CPU ratio
with zero runtime. `syscr` and `syscw` include non-socket reads and writes,
not epoll or futex calls. They do not by themselves establish causality.

`python3 perf/h2.py --smoke` checks both transports and runtimes without
printing timing data. To replay one recorded row, start `h2bench tokio CERT 1`
(or `ritsu`; `native` is reserved). Pass `-` instead of CERT for plain. Read
the port, then run `h2bench client PORT CERT ROW`. Send a newline after each
of `ready` and `done`. Retain the entire row as one argument. A future server
can substitute at the port boundary; the scripts record application operations,
not frame ordering or malformed wire inputs.

## First table: one free Arm runner

[Run 52479789646](https://github.com/mkusaka/ritsu/actions/runs/52479789646),
commit `445ffa09` (temporary dispatch through dissect), [280 raw rows](../perf/h2-52479789646.csv).
Each entry is the median of seven Ritsu/Tokio ratios; lower is better except
for replies/s. No native arm. These are observations on one shared host.

| Script | Transport | Replies/s | CPU/reply | p99 | Write calls/reply |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 serial | plain | 0.907 | 1.236 | 1.040 | 1.000 |
| 1 serial | TLS | 0.940 | 1.254 | 1.038 | 1.000 |
| 6 upload | plain | 0.978 | 1.046 | 0.947 | 0.892 |
| 6 upload | TLS | 0.992 | 1.009 | 1.012 | 1.209 |
| 9 spaced | plain | 1.000 | 1.199 | 1.004 | 1.000 |
| 9 spaced | TLS | 1.000 | 1.210 | 0.997 | 1.000 |
| 10 burst | plain | 1.000 | 0.915 | 0.987 | 0.281 |
| 10 burst | TLS | 1.000 | 0.875 | 1.004 | 0.281 |

Serial replies cost Ritsu 24–25% more CPU with one write call on each arm.
The largest count difference is in bursts: 0.281 versus 1 write per reply,
consistent with batching. Here Ritsu used 8–12% less CPU. The offered rate
limits both spaced and burst throughput. These counts cannot explain the
serial gap: measure wakes and scheduler costs next. `syscr` was zero for
small replies; it is not a count of all socket receives.

Scripts 2–5, 7 and 8 lacked seven clean pairs on either transport. The client
hit exclusion thresholds; do not rank these cells. The raw `valid` flag is
the automatic screen only. Also discard **all** 4 and 5 rows: detached client
connection tasks logged broken pipes around teardown (178 panics), not
propagated by the original client. The client now cancels and joins drivers
before dropping senders and fails on early exit. This change was smoke-tested,
not remeasured. A second client process or host is needed for the busy cells. No ranking from incomplete cells.
