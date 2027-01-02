# HTTP/2 server comparison

**The native server is a [public opt-in experiment](one-server.md), not stable.**
The [promotion gate](http2-gate.md) compares the public package; the first
measurements below used the replay build. With bursts of 100 small
replies on one connection it used less CPU than hyper on Tokio, about 15% on
x64 and 25% on ARM, but two of the four cells are inconclusive by the rules.
Serial small replies cost 19% more CPU on x64 and 12% more on ARM.

## Paced 100-stream results

`95116567`, stable 1.101.0, [x64](https://github.com/mkusaka/ritsu/actions/runs/52656871180)
(Xeon 6973P-C, EPYC 7763, Xeon 6975P-C, EPYC 9V74) and
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52656875878) (four Neoverse-N1),
under the rules below. All seven triples were valid on every host. Ratios to
hyper on Tokio, medians within each host and then across the four hosts:

| Cell | Arm | CPU | p50 | p99 | p99.9 | CPU by host |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| x64 plain | native | .842 | .909 | .896 | .906 | .978, .666, 1.106, .707 |
| | duplicate | 1.015 | 1.024 | 1.014 | 1.023 | 1.011, 1.104, .999, 1.019 |
| x64 TLS | native | .858 | .971 | .946 | .981 | 1.016, .651, 1.069, .700 |
| | duplicate | .972 | .994 | 1.009 | .995 | 1.033, .914, .961, .983 |
| ARM plain | native | .745 | 1.014 | .764 | .777 | .659, .758, .732, .803 |
| | duplicate | 1.004 | **1.059** | 1.017 | 1.012 | .940, 1.008, 1.004, 1.005 |
| ARM TLS | native | .752 | 1.022 | .765 | .808 | .694, .736, .768, .786 |
| | duplicate | **1.069** | **1.061** | 1.013 | .983 | 1.006, 1.084, 1.054, 1.094 |

Replies/s were equal, as the schedule fixes them. The **bold** duplicates
make both ARM cells inconclusive, so this is no win in all four cells. The
CPU savings on ARM are several times the drift. On x64 the result depends on
the processor: both EPYC hosts saved 29% to 35%, the two Xeons between 2%
less and 11% more. The latencies include up to 2 ms that the client needs to
issue 100 requests at once.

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

## Driver turns, measured

The [change to the driver](http2-native-turns.md#counting-the-driver-after-rearming)
against its predecessor, by the [native rules](#native-screen-rules-fixed-before-replay):
`019f21ac` on [x64](https://github.com/mkusaka/ritsu/actions/runs/52666814705) (three Xeon
8573C, one EPYC 9V74) and [ARM](https://github.com/mkusaka/ritsu/actions/runs/52666820490),
`4adcd4a8` on [x64](https://github.com/mkusaka/ritsu/actions/runs/52668308995) (three EPYC 7763,
one Xeon 8573C) and [ARM](https://github.com/mkusaka/ritsu/actions/runs/52668314477). ARM hosts
are all Neoverse-N1. All cells had at least three complete hosts. Median CPU per request
against hyper, before → after:

| Workload | Transport | ARM, Tokio | ARM, Ritsu | x64, Tokio | x64, Ritsu |
| --- | --- | --- | --- | --- | --- |
| serial | plain | 1.099 → 1.075 | 1.013 → .995 | 1.118 → 1.135 | 1.038 → 1.055 |
| serial | TLS | 1.107 → 1.073 | 1.036 → 1.044 | 1.177 → 1.171 | 1.074 → 1.122 |
| idle | plain | 1.097 → 1.110 | 1.022 → 1.013 | 1.137 → 1.154 | 1.063 → 1.110 |
| idle | TLS | 1.199 → 1.129 | 1.105 → 1.081 | 1.191 → 1.186 | 1.171 → 1.136 |
| upload | plain | 1.075 → 1.100 | 1.049 → 1.036 | 1.083 → 1.152 | 1.073 → 1.155 |
| upload | TLS | 1.107 → 1.120 | 1.092 → 1.082 | .962 → 1.215 | 1.043 → 1.157 |
| download | plain | 1.159 → 1.100 | 1.119 → 1.135 | 1.160 → 1.197 | 1.135 → 1.185 |
| download | TLS | 1.127 → 1.151 | 1.103 → 1.128 | 1.217 → 1.215 | 1.161 → 1.203 |

- **Halving the turns saved at most a few percent.** ARM is the fairer comparison, with one
  kind of processor: serial replies went down by 2 to 3 points against Tokio, which is within
  the spread between hosts. The x64 columns compare different processors.
- **On ARM most of the serial gap is not HTTP/2.** Against hyper on the same runtime the
  server is within 5%, so the rest belongs to the runtime under light load.
- TLS uploads depend on the processor. The one Xeon before the change had 1.27, those after
  it 1.21 to 1.23, while EPYC hosts had .92 to .96 on both sides.
- Downloads of 1 MiB cost 10% to 22% more CPU everywhere, also against hyper on Ritsu, so
  that is a cost of this server.

## Warm download replay

`cargo +stable test --locked -p ritsu-compat --features hyper --test h2_driver -- counts hundred_ready_replies --nocapture` on stable 1.101.0. One worker,
one connection, warm with a 64-byte reply, then check 64 bytes and 1 MiB.
Count calls on a ready in-memory transport **below** TLS, through retirement,
including the final empty DATA. No kernel waits. Predict roughly 32 writes
if the two queued pages can travel together; require fewer on both paths,
no extra writes, locks or polls for 64 bytes or the 100-reply cohort and no
change to budgets, receipts or credit. Apply the native screen separately.

| Before | Writes | Bytes/write | Reads (Pending) | Handler/driver polls | Mailbox locks |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plain 64 B | 1 | 129 | 5 (4) | 2/4 | 13 |
| TLS 64 B | 1 | 151 | 6 (5) | 2/4 | 13 |
| Plain MiB | 66 | 15,897 | 37 (36) | 34/36 | 203 |
| TLS MiB | 66 | 15,940 | 38 (37) | 34/36 | 203 |

**Paired DATA:** plain 34 writes (30,859 bytes/write), TLS 34 (30,922).
One head with a page, 31 pairs, one last page and an empty finish. No need
to defer a wake: the handler already fills two free pages. Reads, Pending
reads and polls stayed as above. Returning space under one lock per completed
pair cost 205 locks per MiB versus 267 with separate returns. The 64-byte
rows were unchanged. The ready cohort stayed at 10 writes, 61 driver turns,
200 child polls and 1,300 locks; `driver_poll_counts` stayed at 3/104 polls
for 1/100 streams. This is not a throughput or latency result.

**Native screen of the pairs**, `ed7ccec6`: [x64](https://github.com/mkusaka/ritsu/actions/runs/52693197793)
(Xeon 8573C, Xeon 6975P, EPYC 7763) and [ARM](https://github.com/mkusaka/ritsu/actions/runs/52693206294)
(three Neoverse-N1), medians of the hosts against hyper on Tokio:

| 1 MiB download | CPU/request | p99 | Requests/s | CPU before (table above) |
| --- | ---: | ---: | ---: | ---: |
| x64 plain | 0.813 | 0.938 | 1.203 | 1.197 |
| x64 TLS | 0.960 | 0.965 | 1.108 | 1.215 |
| ARM plain | 0.887 | 0.845 | 1.100 | 1.100 |
| ARM TLS | 0.934 | 0.948 | 1.074 | 1.151 |

Downloads now cost less than hyper on both runtimes and all three hosts of each
architecture, though before and after ran on different hosts. A
[profile](https://github.com/mkusaka/ritsu/actions/runs/52693201838) counts 47–56 system
calls per MiB against 68 for hyper on Tokio. The other cells did not move: on x64 small
replies cost 1.12 to 1.20 and uploads 1.21 to 1.23 of Tokio's CPU, on ARM 1.03 to 1.07 and
1.11 to 1.12. These are the next target.

[Run 52680059360](https://github.com/mkusaka/ritsu/actions/runs/52680059360)
reported 93 vs 77 syscall entries plain and 102 vs 75 TLS against hyper on
Ritsu. Futex was zero on all four arms. Two extra writes in replay cannot
identify the other calls. A Pending
read need not enter the kernel: the stream retains its blocked registration.
The profile now separates read/readv, recvfrom/recvmsg, write/writev,
sendto/sendmsg, epoll waits, futex, sched_yield and a residual. Read and
receive exit counts include only EAGAIN, not extra syscall entries. Compare
within host; do not assign the old +16/+27 to empty reads by subtraction.

## Bulk body counts

One warm request of 1 MiB through `h2bench`, server only, macOS. Counts, not times.

| Download, plain / TLS | Ritsu | hyper on Ritsu |
| --- | ---: | ---: |
| Handler polls | 34 | 3 |
| Driver polls | 35 | 4 |
| Writes | 66 | 64 |
| Body bytes copied in user space, before TLS | 0 | 15,789 |
| Allocations | 31 / 326 | 7 / 200 |
| Stream and mailbox locks, not the same scope | 203 | 273 |

Frames, writes, copies and allocations do not explain the CPU of a download. The turns between
handler and driver remain: 32 KiB accepted for each stream needs at least 32 fills.

For an upload the peer spends its last window bytes in a short DATA. The next page then lost its
alignment, and nearly 16 KiB moved, 16 times per MiB. The driver now reads a short payload with its
header, so one page moves. Doing this for large frames too delays the credit: 48 window updates
instead of 28. The [test](../crates/ritsu-http/src/h2/acceptance.rs) `window_remainders_preserve_page_alignment`
fixes the trace.

**Screen,** four hosts each, one worker, CPU per request against hyper on Ritsu, without → with the
alignment and a reused TLS send operation:

| | x64 [before](https://github.com/mkusaka/ritsu/actions/runs/52675217850), [after](https://github.com/mkusaka/ritsu/actions/runs/52675210090) | ARM [before](https://github.com/mkusaka/ritsu/actions/runs/52675221462), [after](https://github.com/mkusaka/ritsu/actions/runs/52675213965) |
| --- | ---: | ---: |
| 64 B, plain | 1.06 → 0.99 | 1.03 → 0.98 |
| 64 B, TLS | 1.13 → 1.06 | 1.07 → 1.05 |
| Download, plain | 1.17 → 1.15 | 1.23 → 1.20 |
| Download, TLS | 1.26 → 1.18 | 1.11 → 1.15 |
| Upload, plain | 1.08 → 1.00 | 1.03 → 1.02 |
| Upload, TLS | 1.11 → 1.11 | 1.12 → 1.09 |

The x64 hosts have different processors, and one cell spreads by 0.1 to 0.3 between hosts. Plain
small replies use neither change and moved as much, so this shows no gain. It shows no loss either.
The alignment stays, because it is small and removes work. The TLS operation does not.

## Server CPU attribution (criteria before dispatch)

What explains the [download gap](#driver-turns-measured)? Compare absolute
µs/request within each host, workload and transport, not percentages across
machines. Subtract hyper on Ritsu from native first; subtract hyper on Tokio
from hyper on Ritsu to check the runtime. Pair before taking medians; keep CPU
models separate. Require three complete hosts per architecture, the same sign
on each and at least 1,000 samples per cell. Treat lost samples, a missing
positive gap or unresolved stacks large enough to reverse the lead as
inconclusive. Screen for a group or related set accounting for at least half
the gap; otherwise investigate several costs rather than picking a winner.

- Excess scheduler, handler and mailbox time on downloads suggests testing
  [fewer handoffs](http2-native-turns.md#bulk-output-options). If common to
  both Ritsu arms, investigate runtime wakes first. Check switches and futex
  calls: many logical wakes need not mean kernel waits.
- Driver time without those costs suggests framing, flow control or readiness;
  compare upload and the 125-byte control for direction and fixed overhead.
  More network time with more calls suggests batching, not a new task model.
- Copies, allocation or crypto concentrated in TLS suggest checking record
  staging and provider paths by CPU model before changing plain output.

Run `gh workflow run dissect.yml --ref main -f group=h2-native -f only=profile -f runner=ubuntu-24.04 -f 'hosts=[1,2,3,4]'` after integration; repeat with
`runner=ubuntu-24.04-arm`. Each artifact has revision, stable compiler, perf
version and CPU model in `host.txt`, and the three-arm tables in `report.txt`.
`python3 perf/h2.py --native --profile --smoke` checks parsing, bodies and
controller shutdown without reporting times. The diagnostic omits `--smoke`.
It retains release optimization and adds line tables. One worker, matched
windows, one warmed connection, one outstanding request: repeat each MiB
direction 4,096 times and a GET returning 125 bytes 131,072 times, plain and
TLS. The ordinary `small` case still returns 64 bytes.

After ready, attach disabled `perf stat` and `perf record` to the server PID
(all threads), await enable acknowledgments before releasing the client,
then disable at done before teardown. Count context switches, all syscall
entries and `futex` entries (not waits), cycles and instructions per checked
completion. Only stat needs privileged tracepoint access. Sample `cpu-clock`
every 500,000 CPU ns with 8 KiB DWARF stacks even when hardware is available;
report missing PMU counts rather than zeros. No client or handshake samples.
[Classification](../perf/h2_profile.py) assigns one group per sample, leaf
first, never following a kernel stack back into a user task. For an empty
call chain, classify the sampled IP from a second `perf script --hide-call-graph`
pass in recording order. Require one matching PID per sample. Check totals
against an independent PID listing from each recording. Multiply each share
by the server threads' summed `schedstat` CPU delta per request. Inspect the
40 most frequent leaves and residual groups for inlining, truncation and
ambiguous callers. Stack collection and syscall tracing perturb these totals;
raw stack data stays temporary on the runner.

These are triage criteria, not causal estimates or adoption gates. Recheck
any prototype uninstrumented with the [native rules](#native-screen-rules-fixed-before-replay),
including p99, multiplexing and idle controls.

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

## Request cost screens: one method for HTTP/1.1 and HTTP/2

The [HTTP/2 run of 2026-12-31](https://github.com/mkusaka/ritsu/actions/runs/52935601035)
(`763e1a7a` against `af302b81`) has no verdict. By the rules fixed before it, one sample with
a peer at 80% CPU or a launch lag over 500 µs is enough for that. 664 of 3,000 samples were
over a limit, on all six hosts (Neoverse N2, EPYC 7763 and 9V74), so another host would
not have helped:

- Hyper as the peer cost more CPU per request than the server. All closed-loop cells on x64
  and three of five on ARM64 went over 80%, with post16k on x64 at up to 99.9%.
- After a sleep of 100 ms the ARM64 peers woke up to 4 ms late, which lost the paced burst.

Eight of 20 cells had no invalid sample, and none of them shows a regression of the candidate.
Five also had a duplicate within its limits. They are a reading, not a verdict:

| Cell | CPU/request over the control, three hosts | p99 |
| --- | --- | --- |
| x64 get30-paced | 0.846 / 0.884 / 0.866 | 0.952 / 1.007 / 0.951 |
| x64 post16k-paced | 0.953 / 0.969 / 0.939 | 0.962 / 0.998 / 0.985 |
| ARM64 get30-paced | 0.878 / 0.901 / 0.869 | 0.911 / 0.980 / 0.956 |
| ARM64 post16k-window | 0.862 / 0.865 / 0.868 | 0.916 / 0.846 / 0.874 |
| ARM64 reply1k-paced | 0.978 / 0.983 / 0.991 | 0.985 / 0.984 / 0.944 |

In x64 reply1k-paced (CPU), ARM64 post16k-paced (p99) and ARM64 reply1k-window (requests, CPU)
the duplicate left its limits. In the invalid x64 get1-paced cell the candidate had a p99 of 1.078
on one host, and 0.978 and 0.955 on the others.

Both HTTP/1.1 runs of the same day ended the same way, with `ad7d22bd` as the candidate.
[One](https://github.com/mkusaka/ritsu/actions/runs/52933264994) compares only the later cuts
(control `78540b86`) and has 658 of 3,600 samples over a limit. [The other](https://github.com/mkusaka/ritsu/actions/runs/52933268859)
compares all cuts (control `27336747`) and has 711 of 3,435. There one ARM64 host stopped at a late start of the
controller. Twelve hosts were of six models: Neoverse N2 and V3, EPYC 7763 and 9V74, Xeon 6975P-C and
8573C. The train and one-field window cells were invalid on every host that measured them. In valid window cells
the candidate used less CPU, in the second run 0.92 to 0.97 of the control. These values are over a
limit on a host without an invalid sample in the cell and with the duplicate in its limits. Only the p99 of x64
get10-paced occurs in both runs, so look at that cell first in the next one. The others were on one host only:

| Run | Cell and host | Value |
| --- | --- | --- |
| Later cuts | x64 get1-serial, host 1 | 0.955 requests/s |
| Later cuts | x64 get10-paced, host 2 | 1.062 p99 |
| Later cuts | x64 reply1k-paced, host 3 | 1.060 p99 |
| Later cuts | ARM64 get1-paced, host 1 | 1.066 CPU/request |
| Later cuts | ARM64 reply1k-paced, host 1 | 1.034 CPU/request |
| All cuts | x64 get10-paced, host 2 | 1.094 p99 |

### Two runs without a sound verdict

With the next method both screens failed and stay failed: [HTTP/2](https://github.com/mkusaka/ritsu/actions/runs/52976756504)
(`98905d89` against `037f0dba`) in the CPU of ARM64 reply1k-paced and the p99 of ARM64 post16k-paced,
[HTTP/1.1](https://github.com/mkusaka/ritsu/actions/runs/52976760335) (`de934515` against `c0a322b4`) in the CPU
of ARM64 get1-paced and post1k-paced. That rule failed a cell for one host over the limit. But the HTTP/2
run also had a second build of the control's own commit, and by the same rule that build fails too:
over 3% CPU in 6 of 14 decided results of a host in an ARM64 paced cell. Two sources, measured in the same data:

- **The build on a host.** The second build had other bits, from another source path. On one ARM64 host it cost more
  CPU in all ten cells, by 0.8% to 8.1%, on another host between -2.3% and 2.0%, with the same two files and the
  same CPU model. The duplicate, the same file as the control, stayed within 3% there. So this is neither noise of the
  rounds nor a fixed cost of the layout, and a duplicate cannot show it. The order of the arms does not explain
  it. Whether the cause is the place of the file in memory is not known.
  Two builds at one path are identical to the bit. At another path 2,373 of 10,544 functions have another place.
- **The rounds.** In the ARM64 paced cells of HTTP/1.1 the CPU of one round has a standard deviation of 5% to 16%, and
  even the duplicate moved by up to 7.6% on a host. A paced p99 also takes any stall of the runner: on one ARM64 host
  7 to 11 of 40 rounds of every arm had a p99 over 250 µs.

The p99 of post16k-paced (1.114 on that last host, 1.020 and 1.017 on the others) has no cause in the counts.
In an ARM64 container both servers answered 1,500 paced uploads with the same 6,001 receives, 1,546 sends and
46 window updates of 512 KiB, all on the connection. The candidate used 48,437 instructions for each upload instead of 57,219.

### Rules

Fixed before the next run of either screen:

1. The server has CPU 0 and one worker. CPU 1, on x64 the other thread of that core, stays idle.
   The two peers have CPUs 2 and 3. The screens do not measure work between workers.
2. The HTTP/2 peer sends prepared field blocks and checks each frame of the reply without Hyper.
   The HTTP/1.1 peer remains the Python one. Its CPU per request was about half of the server's.
3. A peer sleeps until 5% of the interval before a launch and spins for the rest. The lag counts
   from the launch time or the end of the reply before, whichever is later. Latency counts from the
   launch time, so a slow server cannot invalidate its own sample.
4. A round counts for no arm if a peer uses 80% of its CPU or more, launches over 500 µs late, or if a
   build of the control misses the offered load by 3%. A candidate that misses it has failed.
5. A late start of the controller costs that sample, not the host.
6. There are four arms: two builds of the control and two of the candidate. Every build has its own source path, also
   for every host, so no result rests on one layout. Architecture build jobs provide the four binaries for each host;
   the timing job verifies their hashes before use. They take turns, and each odd round mirrors the one before.
7. On one host the effect is the mean of the two candidate builds over that of the two control builds, each
   build with its median over the valid rounds. A host counts with 8 valid rounds of 10.
8. The verdict is per cell, metric and architecture, on the median over the hosts. The limits are as
   before: 3% for requests and CPU, 5% for p99. Every architecture gets 25 hosts for a paced cell and 10 for another.
9. No single host may be worse by more than 20%, whatever the median. A paced p99 has no such cap, because a stall of a
   runner moves it by up to several times.
10. A cell passes if both architectures are within the limit and the cap with at least 90% of their hosts. With
    fewer hosts it is undecided, but a median or a host over its limit fails it at once.
11. Only undecided cells are repeated, on new hosts and at most twice (input `cases`). All results of all
    runs count together: `python3 -B perf/http1_screen.py judge [--h2] RUN1/*/samples.csv RUN2/*/samples.csv`.
12. A branch may land when every cell passes. A screen judges candidates only after it passed once with the control's own commit as
    the candidate.

### What these rules can see

`python3 -B perf/screen_power.py RUN` draws whole screens from the recorded rounds and gives them to the judge. Each
of the four builds gets the offset that the second build had on a random recorded host, with a random sign, and
the rounds of a random host. 3,000 screens each:

| Screen | Passes without a change | 5% more CPU in one cell of one architecture is found | 5% fewer requests | p99 loss found in 90% |
| --- | --- | --- | --- | --- |
| HTTP/2 | 96.6% | 95.1% | 95.7% | 10% |
| HTTP/1.1 | 98.8% | 95.6% | 99.2% | 7% |
| WebSocket | 95.7% | 97.2% | 98.9% | 7% |

Each value is for the worst cell. A p99 loss of 5% lies on its limit, so it is found in about half of the
screens at any size. With 20 hosts for the paced cells, HTTP/2 and WebSocket passed only 94% of the time.

One screen takes 50 jobs, about 16 hours of runners for HTTP/2, 17 for HTTP/1.1 and 8 for WebSocket, or
3 hours with six jobs at a time.

The weak points: the offsets come from three hosts of each architecture in one HTTP/2 run. HTTP/1.1 uses its own
`main` arm, which also has a small change of the source, and WebSocket borrows the HTTP/2 offsets. The number of
hosts and the median of each build were chosen on the same data. The cap comes from the HTTP/2 run (the largest
offset of a host in 8,000 was 16%, and 18% in the check on HTTP/1.1). Rule 12 is the test on new data.

The results are not comparable with earlier runs. In a check of the peers in a shared ARM64 VM, not
a timing of the servers, the HTTP/2 peers used at most 20% of a CPU and the HTTP/1.1 peers 42%.
### Final paired-screen verdicts

| Pair | Runs | Cells (pass / miss / undecided; judge exit) | Worst median ratios: requests/s / CPU/request / p99 |
| --- | --- | --- | --- |
| HTTP/2 calibration | [53006330866](https://github.com/mkusaka/ritsu/actions/runs/53006330866) + [53035291810](https://github.com/mkusaka/ritsu/actions/runs/53035291810) | 30 / 0 / 0; 0 | 0.993 / 1.007 / 1.011 |
| HTTP/2 candidate | [53044209220](https://github.com/mkusaka/ritsu/actions/runs/53044209220) + [53089023203](https://github.com/mkusaka/ritsu/actions/runs/53089023203) | 30 / 0 / 0; 0 | 1.000 / 0.984 / 0.984 |
| HTTP/1.1 calibration | [53091914667](https://github.com/mkusaka/ritsu/actions/runs/53091914667) | 36 / 0 / 0; 0 | 0.998 / 1.003 / 1.008 |
| HTTP/1.1 candidate | [53091915366](https://github.com/mkusaka/ritsu/actions/runs/53091915366) | 36 / 0 / 0; 0 | 1.000 / 0.978 / 0.998 |
| WebSocket calibration | [53089023210](https://github.com/mkusaka/ritsu/actions/runs/53089023210) | 15 / 0 / 0; 0 | 0.984 / 1.016 / 1.032 |
| WebSocket candidate `72463da7` | [53121573351](https://github.com/mkusaka/ritsu/actions/runs/53121573351) | 14 / 1 / 0; 1 | 0.999 / 1.001 / 1.005 |
| WebSocket integration calibration | [53139430200](https://github.com/mkusaka/ritsu/actions/runs/53139430200) | 15 / 0 / 0; 0 | 0.988 / 1.012 / 1.017 |
| WebSocket repaired candidate `32f659d0` | [53148212025](https://github.com/mkusaka/ritsu/actions/runs/53148212025) | 15 / 0 / 0; 0 | 0.993 / 1.007 / 1.012 |

See the [WebSocket result and its limits](websocket-cost.md#passing-screen-and-integration).

Ratios are candidate divided by control. Worst means the lowest throughput median or the highest CPU or p99 median across cells and architectures, not the largest individual-host loss. Paced p99 has no per-host cap; its largest individual-host ratios were 2.187 (HTTP/2) and 2.946 (HTTP/1.1). The pooled HTTP/2 burst100-paced cell had 50 valid x64 and 42 valid ARM64 hosts; CPU/p99 ratios were 0.715/0.769 on x64 and 0.746/0.778 on ARM64. Artifact environment files identified the expected fixture and pair on all 50 hosts of each of the five newly judged artifact sets.

HTTP/1.1 timed the exact landing tip `8b5a5240d4524a5abf21158915f6fff81867718fa61d346af7e5057abc91f6d8`. HTTP/2 timed `98905d89` against `037f0dba`, not landing tip `cb6745fa71c5b2a88cefdd0b05ad8f123b6adcebe67e3c63e9238d8c2c706031`; the latter preserves native HTTP/2 production paths but adds newer main changes, including TLS, and documentation. Both landing tips passed `affected` (exit 0). Neither screen timed the combined tree.

The estimated 90%-detection thresholds for p99 are 10% for HTTP/2 and 7% for HTTP/1.1 and WebSocket; smaller losses may go undetected. These single-worker screens do not measure work between workers, establish correctness, or settle comparative instruction targets against Hyper or Tungstenite.
