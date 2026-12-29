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
Mixed holds a GiB response unread per connection after headers until all small
replies finish. Upload consumes 1 MiB before replying with 64 bytes. Download
streams one GiB. Other responses are 64 bytes. Require 200 and exact body sizes.

Void the pair on any error, timeout (120 s per sample), client CPU ≥ 160% of
one core, or fixed-rate p99 dispatch lag ≥ 5 ms. These screens cannot exclude
a serial client bottleneck; confirm saturation with more clients before claiming
capacity. Report only complete seven-pair cells: medians of within-pair Ritsu /
Tokio goodput, server CPU/request and scheduled p99. Record p50 and p99.9 and
Linux process I/O call counts as diagnostics. CPU tick resolution can swamp short
samples; no CPU ratio with zero ticks. No ranking from incomplete cells.
