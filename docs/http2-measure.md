# HTTP/2 server comparison

**Keep the server private.** No complete workload meets the 10% benefit / 3%
regression screen against hyper on Tokio. The bulk changes narrow the gap,
notably for plain 1 MiB downloads, but serial small replies still cost 19%
more CPU on x64 and 12% more on ARM. No 100-stream result is usable.

## Paced 100-stream screen (fixed before dispatch)

The closed loop saturated the client. Keep its exclusions and change the
question: what does a burst cost at a fixed offered rate? Use the native
screen setup below, substituting `small,1,100,512,10000,100`: one warmed
connection, 100 concurrent slots each issuing one request at the same due
instant every 10 ms, 512 bursts, 51,200 checked 64 B replies per sample.
Late slots never shift the schedule. This is not sustained saturation or a
guarantee that 100 streams are simultaneously on the wire.

Use fresh processes for hyper on Tokio, an identical Tokio duplicate and
native, in that permutation order then the remaining five permutations in
lexicographic index order, then repeat the first. Run plain and TLS separately.
Apply pilot exclusions to the whole triple; also void zero CPU or nonpositive
latency. Keep raw rows. For each host report medians of seven within-round
native/Tokio and duplicate/Tokio ratios for server CPU/reply and scheduled
p50, p99 and p99.9 (nearest rank through body completion), plus replies/s.
Require seven valid triples on at least three of four hosts per transport and
architecture. Use medians of those host ratios, never pool requests or drop
noisy hosts. If any duplicate median differs from unity by >3%, call that
cell inconclusive. Claim a win over hyper only with ≥10% CPU saving, no
latency rise >3% and no throughput loss >3% in **all four** cells, and then
confirm it on dedicated hosts. Offered rate caps throughput. HTTP/2 is
required for 1.0, so this screen informs the owner's decision on publication
and is not a condition for it.

After integration run from the repository (one dispatch per architecture):

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run dissect.yml --ref main -f group=h2-native -f only=burst100 -f runner="$runner" -f hosts='[1,2,3,4]'
done
```

Expect about 215 s of scheduled traffic per host (42 samples), plus setup,
smoke and two builds. Budget 10–20 min per host, two waves per dispatch
at three parallel jobs, excluding queue time. Check matching SHAs in
`host.txt` before comparing. The `paired` lines add p50 and p99.9 after
the five native columns. Local check: `python3 perf/h2.py --native --burst100 --smoke`.

## Bulk replay

`6f5d44a0` [x64](https://github.com/mkusaka/ritsu/actions/runs/52621528542)
(EPYC 9V45, Xeon 6975P-C, EPYC 9V74, EPYC 9V45 in artifact order) and
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52621537594) (four Neoverse-N1).
The earlier accepted-write server `6ec930fc` ran **separately** on
[x64](https://github.com/mkusaka/ritsu/actions/runs/52595898614)
(EPYC 9V45, EPYC 7763, Xeon 6973P-C, Xeon 6975P-C) and
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52595905893) (four Neoverse-N1).
All used Rust 1.101.0. These are not measurements of the subsequent merge.

[All hosts, both revisions and both references](../perf/h2-native-results.csv):
from 16 `samples.csv` files (3,360 rows), group by run, host, cell and TLS.
Require all three arms valid in each of seven rounds. Divide native by each
hyper arm **within round**, then take the median for each host and the median
of complete hosts. Round only for display. Below, hosts 1–4 are CPU/request
against Tokio; the last two columns are **CPU/request, scheduled p99,
replies/s** against hyper on the named runtime. Only replies/s favors larger.

| Arch | Workload | Transport | 1 | 2 | 3 | 4 | Tokio | Ritsu |
| --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| x64 | serial | plain | 1.19 | 1.37 | 1.15 | 1.20 | 1.194, 1.040, 0.954 | 1.086, 0.981, 1.008 |
| x64 | serial | TLS | 1.21 | 1.30 | 1.21 | 1.19 | 1.213, 1.039, 0.948 | 1.110, 1.000, 0.986 |
| x64 | upload | plain | 1.10 | 1.25 | 1.08 | 1.12 | 1.112, 0.899, 1.008 | 1.057, 0.908, 0.999 |
| x64 | upload | TLS | 0.98 | 1.19 | 0.93 | 0.98 | 0.979, 0.958, 1.024 | 0.925, 0.861, 1.159 |
| x64 | download | plain | 1.07 | 1.11 | 1.09 | 1.09 | 1.089, 1.042, 0.926 | 1.074, 1.082, 0.942 |
| x64 | download | TLS | 1.08 | — | 1.10 | 1.10 | 1.098, 1.038, 0.919 | 1.060, 0.996, 0.955 |
| x64 | idle | plain | 1.21 | 1.25 | 1.14 | 1.30 | 1.228, 1.061, 0.950 | 1.106, 1.011, 0.989 |
| x64 | idle | TLS | 1.23 | 1.33 | 1.16 | 1.23 | 1.231, 1.062, 0.945 | 1.147, 1.040, 0.983 |
| ARM | serial | plain | 1.13 | 1.11 | 1.09 | 1.16 | 1.119, 1.017, 1.014 | 1.021, 0.960, 1.064 |
| ARM | serial | TLS | 1.13 | 1.16 | 1.05 | 1.09 | 1.113, 1.005, 1.016 | 1.043, 0.984, 1.040 |
| ARM | upload | plain | 1.08 | 1.09 | 1.18 | 1.09 | 1.091, 1.025, 0.993 | 1.066, 0.957, 1.007 |
| ARM | upload | TLS | 1.13 | 1.12 | 1.10 | 1.13 | 1.124, 1.036, 0.885 | 1.058, 1.006, 0.956 |
| ARM | download | plain | 1.15 | 1.13 | 1.20 | 1.15 | 1.149, 1.154, 0.921 | 1.092, 1.137, 0.961 |
| ARM | download | TLS | 1.12 | 1.19 | 1.13 | 1.08 | 1.124, 1.100, 0.981 | 1.106, 1.093, 0.965 |
| ARM | idle | plain | 1.14 | 1.19 | 1.07 | 1.12 | 1.132, 1.000, 1.010 | 1.039, 0.978, 1.049 |
| ARM | idle | TLS | 1.11 | 1.18 | 1.16 | 1.18 | 1.171, 1.019, 1.002 | 1.092, 0.971, 1.039 |

On x64 host 2, TLS download round 2 hit 0.918 client cores on one thread
in the native arm. Six rounds cannot supply a host ratio; the other three
hosts suffice. At 100 streams **zero** rounds passed the three-arm screen
on any host, plain or TLS, in either revision. Do not infer capacity.
Only x64 TLS upload clears the median screen against hyper **on Ritsu**;
host 2 still regresses there (1.205 CPU, 1.211 p99). This is not a win
against Tokio or a reason to promote the server.

Plain download CPU ratios against Tokio went from 2.073 to 1.089 on x64
and 1.862 to 1.149 on ARM. Plain uploads went from 1.475 to 1.112 and
1.420 to 1.091. Serial ARM plain went the other way (1.006 to 1.119).
Different runs, hosts and several simultaneous changes preclude attributing
any delta to one change. See [the API and serial counts](http2-api.md#serial-reply-cost).

## Native screen: rules fixed before replay

Does `ritsu_http::requests` on Ritsu cost less than **hyper on Tokio**?
Use hyper on Ritsu as a second reference to separate a stack comparison
from a change of runtime. Report both, not the better result. This is a
loopback screen, not the [dedicated-host gate](http2-design.md#is-it-worth-maintaining).

Run `python3 perf/h2.py --native` via `dissect.yml` group `h2-native` on
four fresh Linux hosts each of x86-64 and ARM64, stable 1.101.0. Keep pilot
CPU placement, one server worker, one task per request, TCP_NODELAY, warmup,
client, payload pieces and barriers. Match server receive windows to native
(65,535 bytes per stream, 1 MiB per connection), leaving the client at
1 MiB / 8 MiB. Use the same rustls configuration and h2 ALPN; native uses
ritsu-tls rather than tokio-rustls. Framing, automatic headers and internal
buffering are stack costs, not isolated scheduler effects.

Replay [these rows](../perf/h2-native.csv) over plain and TLS, closed loop,
separately: one connection with serial
64-byte replies (4,096 requests), 100 concurrent streams (64 each), serial
1 MiB uploads with 64-byte replies and serial 1 MiB downloads (128 each),
then serial small replies with **1,000 additional warmed connections held
idle** through the done gate. For `idle` the connection column counts only
idle peers, plus one active connection. Use `download1m`, not the pilot GiB download.
Require 200 and exact sizes. Keep idle drivers subject to early-exit checks.

Rotate through all six orders of Tokio, Ritsu and native, then repeat the
first. Apply every pilot exclusion below to the entire round of three.
Keep raw rows including voids. For each reference take the median of seven
within-round native/reference ratios per host for server CPU/request,
scheduled p99 and replies/s. No ratio with a zero denominator or zero CPU.
Publish host values and their median separately by architecture, transport
and workload. Require at least three complete hosts per cell; otherwise
inconclusive. Flag a ≥10% CPU saving or throughput gain only if neither
cost nor p99 rises >3% and throughput does not fall >3% against that
reference. No pooling or substituting cells. Confirm capacity separately.

`python3 perf/h2.py --native --smoke` checks all three arms without timing
reports. For manual replay append `matched` after the server worker count.
Each `h2-native-N` artifact contains `host.txt`, `samples.csv` and `report.txt`.
The `paired` lines list replies/s, CPU/request, p99, reads and writes ratios,
in that order, for each complete cell on that host.

## Pilot 1

Freeze before timing. This is a loopback feasibility run, not the dedicated-host
[adoption gate](http2-design.md#is-it-worth-maintaining). The pilot had no native arm.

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
(or `ritsu` for the other pilot arm). Pass `-` instead of CERT for plain. Read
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
