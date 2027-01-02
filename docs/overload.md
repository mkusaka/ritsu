# Overload and recovery

Protocol fixed before rehearsal. This measures overload of a service with an
outstanding-work limit, not the maximum packet rate of the scheduler. No
replacement decision depends on these numbers.

One round per free job (two physical cores x64, four arm64), three rounds
on the large host. Rotate new, present, Tokio left one place each round.
Use one server worker on two cores and two on four. Use separate physical
cores for server and open-loop client, excluding SMT siblings. One process
per arm and round, same process through recovery and cleanup. Eight slots per
worker: new runtime task limit, present per-worker capacity, or Tokio owned
semaphore permit held through completion. A common blocking accept loop
submits one task per connection. B means no slot: one planned request refused
at admission, not a failed TCP connect. A admits one byte of request and a
50 ms asynchronous backend delay before reply. Separate connection, admission
and request errors by stage, exception and errno. There is no retry.

* First offer twice the delay-only ceiling (320/s per worker) for five seconds.
  Require busy replies and at least two successes/s. Capacity C is successful
  requests per second in this cohort, rounded. Drain and settle one second.
* At each of 1.2, 2 and 10 C, schedule 10 s at floor(C/2), 20 s high,
  immediately 20 s at floor(C/2). Never wait for responses to issue arrivals.
  Assign replies by scheduled start; nearest-rank p99 and p99.9 in ms from
  that instant through successful response. Report errors separately. Recovery
  is the end of the first two consecutive nonempty one-second post-load
  windows whose p99 is at most **1.10 × pooled pre-load p99 + 0.10 ms**;
  null means not observed in 20 s. For both loads going forward, allow 10%
  variation and two short requests of scheduling noise near zero. A single
  rehearsal cannot reproduce an exact tail. The old code already pooled
  the ten seconds (not the best second); the historical table stays unchanged.
* Void the factor if calibration or any component misses planned outcomes,
  client CPU reaches 90% of one CPU, p99 launch lag exceeds 5 ms, any launch
  lags over 100 ms or a generic OS error suggests local resource exhaustion.
  Two-second client timeout. Do not discard poor server outcomes as outliers.
* Finally send incomplete bodies for 10 s at C rounded down to even. Alternate
  leaving after byte one (EOF cancels a timer) and waiting for a 25 ms server
  deadline (cancels a pending read). Require exactly half each and a valid
  generator. Two seconds after drain compare with warmed post-calibration idle:
  exact task, place, source, timer and descriptor counts; RSS no more than
  1024 KiB above baseline for allocator retention. Linux VmHWM is cumulative
  peak, VmRSS sampled after each recovery and after storm, both KiB. New uses
  driver inventory. Present counts outstanding tasks as places; Tokio counts
  alive tasks and used permits. Both use application socket and sleep lifetime
  gauges, not private driver registrations. All arms also report those gauges.

## How long a connection keeps its seat

After an overload no more clients arrive, but those that hold a seat can stay
hostile. A client of `serve` holds one for at most

```text
B = setup_timeout + max_connection_age + 2 × (idle_timeout + header_timeout)
  + 2 × (body + H + W) + write_timeout + 2 × drain_timeout
body = min(body_total_timeout, 30 s + bytes of the body / 240)
W    = 30 s + bytes of the response / 240
```

with the defaults of `min_body_rate` and `min_response_rate`. H is the time of
the handler in one exchange. The last response but one can begin just before the
greatest age, so two whole exchanges count. The idle and header limits count twice
because one empty line before a request is skipped.

| Largest response, defaults, H = 0 | B |
| --- | ---: |
| 1 KiB | 84 min |
| 1 MiB | 3 h 50 min |
| 8 MiB | 20 h 49 min |

Most of the first row is the age of one hour, for a client that keeps sending
requests. A silent client leaves after 60 s, or 130 s with an empty line as late as
possible, plus the close. If every handler reads the body before it answers, one
body and one H less count. The one response of 8 MiB alone can take 9.7 h.

These remove the bound:

| Missing limit | What a client can do | Instead |
| --- | --- | --- |
| `min_response_rate = None` | Each byte that it takes starts `write_timeout` again. A send of `ritsu-ws` is always like this: 200 bytes took 191 limits | Keep the rate, or put `ritsu::time::timeout` around the send |
| A response without end | Take it at the smallest rate for ever. The age never cuts a response | End it in the handler |
| `min_body_rate = None` and `body_total_timeout = MAX` | Send one byte before each `body_timeout` | One of the two is enough |
| `max_connection_age = MAX` | Send requests for ever | Keep an age |
| An upgraded connection | It keeps its place until closed, and nothing closes it but the program | Limit its time there, see [upgrades](../crates/ritsu-http/README.md#upgrades) |
| HTTP/2 with `max_connection_age = MAX`, not public yet | A stream is subject to its 300 s limit, but a new one can follow | Keep an age: it [ends the succession](http2-api.md#limits-that-applications-meet) |

What stands behind this: [a model](system-models.md) in which the client picks any
event at any time, where TLC reaches B exactly, a [proof](http-server-proof.md#longest-hold)
of B for all limits and sizes on the decisions of the server, and a replay of the
model's paths, the longest among them, on the server in virtual time. Assumed are a
clock, an operating system that reports events, a scheduler that runs a task when its
limit ends, and handlers that end. A client waiting in the backlog has no seat. An
accepted connection that waits for a place in a full runtime holds one, for as long
as the other tasks take.

**Measured next to other limits.** L is the limit for one write. In an ARM64 container a peer read
one byte every 0.9 L over a real socket. A byte does not free space in the socket, so it is no progress:

| Server or limit | Connection ended after |
| --- | ---: |
| HTTP/1.1 of `ritsu-http` | 1.0 L |
| `ritsu::time::timeout` or Tokio's `timeout` around each write | 1.0 L |
| Hyper on Tokio with a timer for each write | 1.0 L |
| Hyper over `Compat` with a timer that looks at the socket first | 2.0 L, and 3.0 L if the peer reads 64 KiB |
| Hyper without a timer for writes | Still open at the end of the test, 60 L |
| HTTP/2, not public yet, L = 1 s, with 0.1 s of drain | 1.1–2.1 L, because the driver polls the socket every second |

With a scripted stream every byte is progress. For a body of 200 bytes HTTP/1.1 ended after 14.7 L
with a grace of 10 L, and HTTP/2 with its defaults after 30.0 s of a virtual clock. A Tokio `timeout` for each write
took 187 L and Hyper with a timer for each write 188 L, which is until the last byte. One `ritsu::time::timeout` around
the whole send ended exactly at its limit. These are single runs of scratch programs that are not in the
repository. The two tests of `ritsu-http` that start with `one_byte_before_each_write_deadline` keep the bounds of
its two servers.

## CPU protocol (fixed before measurement)

Use `--cpu` or workflow `only=cpu`, one free x64 round, one worker,
new / present / Tokio. Measure the service **after decoding**, not loopback:
TCP setup and Python would saturate first at 200k/s. A Rust dispatcher on
another physical core submits directly through the same three admission
paths. Limit 64 tasks per worker (roughly 3.2 ms queued service, enough
for short bursts without an unbounded backlog). No sockets, timers or storm.
At startup on the server core tune a dependent integer chain to 50 µs by
median batches, verify with fresh batches (40–60 µs or void), then freeze
iterations across arms. No clock checks inside the work.

* Calibrate each arm at 40,000/s for 5 s. Same C, busy requirement, phases,
  scheduled cohorts, recovery and void rules as above. Absolute deadlines;
  sleep in short batches, never pace from completion. Require every outcome
  within two seconds of schedule; abort on missing drain or OS errors.
  Measure dispatcher CPU by Linux thread scheduler time, worker utilization
  by summed other thread scheduler time / wall window. Report saturation
  (at least 95% of one core during high); lower utilization is a finding.
* Add a logical healthy client at 50/s throughout, including calibration,
  offset 7.13 ms, same cost and queue, no priority. Exclude it from C and
  flood percentiles. Report its high successes / 1000 and successful p99;
  at least one success means some service, not isolation. Include both
  streams in launch and accounting checks, check probe lag separately too.
* Report high successful flood requests/s, and whether 10 C retains at least
  90% of C. Report successful scheduled-to-start wait p99 and scheduled-to-end
  p99/p99.9. Mean refused submit ns is dispatcher wall time around spawn
  through synchronous drop/detach, including instrumentation and preemption,
  not marginal CPU or a network reply. No ranking from a single host.

## Free rehearsals, 29 December 2026

[Two physical cores, x64](https://github.com/mkusaka/ritsu/actions/runs/52424067608)
and [four, arm64](https://github.com/mkusaka/ritsu/actions/runs/52433398124)
ran `e289a5ee` before the per-worker event queue replacement. All 18 trials
were valid. Peak client utilization across windows was 14.8% of one CPU and
worst p99 launch lag 2.10 ms. **No TCP connection failed**. Every refusal
was B on an established connection. At 10 C about nine requests in ten were
turned away; the latency percentiles below are for the rest. The present
core on x64 missed the strict recovery cutoff once. One round on shared
hosts with a 50 ms delay does not establish a scheduler ranking.

Within each cell read the three loads in order: **1.2 / 2 / 10**. C is in
requests/s, tails in ms, recovery in seconds (dash: not observed).

| Host, arm | C | Successful | Busy | p99 | p99.9 | Recovery |
| --- | ---: | --- | --- | --- | --- | --- |
| x64 new | 153 | 2944 / 3062 / 3182 | 736 / 3058 / 27418 | 51.26 / 51.26 / 51.31 | 53.38 / 51.88 / 51.37 | 4 / 11 / 3 |
| x64 present | 153 | 2944 / 3062 / 3183 | 736 / 3058 / 27417 | 51.26 / 51.25 / 51.30 | 51.34 / 51.29 / 54.09 | 11 / 10 / — |
| x64 Tokio | 151 | 2898 / 3023 / 3112 | 722 / 3017 / 27088 | 52.75 / 52.63 / 52.80 | 52.91 / 53.13 / 52.93 | 7 / 5 / 20 |
| arm64 new | 316 | 6346 / 6320 / 6382 | 1234 / 6320 / 56818 | 51.16 / 51.15 / 51.28 | 51.18 / 51.18 / 51.32 | 14 / 4 / 6 |
| arm64 present | 314 | 6293 / 6282 / 6383 | 1247 / 6278 / 56417 | 51.15 / 51.16 / 51.28 | 51.18 / 51.18 / 51.32 | 5 / 4 / 5 |
| arm64 Tokio | 307 | 6095 / 6191 / 6242 | 1265 / 6089 / 55158 | 52.92 / 52.72 / 53.01 | 53.08 / 52.85 / 53.18 | 2 / 4 / 4 |

All storms were valid. Tasks, places, timers and sources read zero before
and after; descriptor counts were unchanged. RSS did **not** always return
exactly, but stayed within the allowance. Each row gives counts for each
half of the storm, not their sum.

| Host, arm | Deadlines = departures | FDs | Warm / peak / final KiB |
| --- | ---: | ---: | --- |
| x64 new | 760 | 7 | 3256 / 3256 / 3256 |
| x64 present | 760 | 9 | 3208 / 3212 / 3212 |
| x64 Tokio | 750 | 7 | 3308 / 3308 / 3308 |
| arm64 new | 1580 | 7 | 2584 / 2592 / 2592 |
| arm64 present | 1570 | 12 | 2472 / 2472 / 2472 |
| arm64 Tokio | 1530 | 7 | 2668 / 2676 / 2676 |

The measured revision polled the incomplete read first: an already visible
EOF could skip timer registration. Departures count clients, not proven timer
cancellations. The follow-up polls the timer first and adds striped clients
for the large run; these changes were not used for the tables.

## CPU rehearsal, 29 December 2026

[Free x64 job](https://github.com/mkusaka/ritsu/actions/runs/52467997242),
`351e2af9`, EPYC 7763, server CPU 0 and dispatcher CPU 2. All nine valid.
40,267 iterations took 50.012 / 50.086 / 50.265 µs at startup in arm order.
Worker utilization was at least 99.98% in every high window. Across windows
and streams the worst dispatcher CPU was 8.54% (rounded up), p99 launch lag
3.70 ms and maximum lag 4.10 ms (upper bounds). All scheduled outcomes
accounted for. The 80 µs sleep allowance batches arrivals; scheduled wait
includes that delay, not just time inside the runtime.

C and goodput are flood requests/s, refused cost is mean ns, wait and
successful completion tails are ms, recovery is seconds. Probe shows
successes out of 1,000 and successful p99 ms. The rest were refused.

| Arm (C) | Load | Goodput | Busy | Refused ns | Wait p99 | End p99 / p99.9 | Probe ok / p99 | Recovery |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| new (19849) | 1.2 | 19807.45 | 80231 | 315 | 3.24 | 3.29 / 4.86 | 397 / 3.47 | 3 |
| new | 2 | 19867.15 | 396617 | 190 | 3.27 | 3.32 / 3.47 | 347 / 3.31 | 2 |
| new | 10 | 19870.90 | 3572382 | 125 | 3.31 | 3.36 / 3.55 | 6 / 3.41 | 2 |
| present (19787) | 1.2 | 19765.40 | 79572 | 145 | 3.25 | 3.30 / 3.43 | 527 / 3.35 | 2 |
| present | 2 | 19798.55 | 395509 | 95 | 3.28 | 3.33 / 3.49 | 340 / 3.35 | 2 |
| present | 10 | 19754.75 | 3562305 | 59 | 3.37 | 3.42 / 5.21 | 3 / 5.03 | 4 |
| Tokio (19825) | 1.2 | 19702.90 | 81742 | 110 | 4.70 | 4.75 / 6.48 | 993 / 4.75 | 2 |
| Tokio | 2 | 19787.35 | 397253 | 65 | 4.73 | 4.78 / 4.84 | 957 / 4.78 | 3 |
| Tokio | 10 | 19808.40 | 3568832 | 39 | 4.77 | 4.82 / 4.90 | 1 / 4.59 | 2 |

At 10 C all held goodput (100.11%, 99.84%, 99.92% of C), but almost
no probe traffic got through. Every pre-load probe succeeded (500/500 per
trial). Even the best 10 C result was only 6/1000. Probe p99 there is just
the maximum of one to six replies. Periodic arrivals can align with batching
and slot release, and both streams share a dispatcher. This shows no reliable
protection from the flood in this schedule, not relative client fairness or
starvation probability. Neither refusal timing nor throughput includes TCP.
Recovery concerns successful latency, not restoration of every client's share.

## Reproducing the run

On Linux with Python 3.11+, from the repository root:

```sh
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0
cargo +1.101.0 build --locked --manifest-path perf/baseline/Cargo.toml --release --features proto --bin overload
OVERLOAD_BIN=perf/baseline/target/release/overload python3 perf/multicore/test_overload.py
python3 perf/multicore/overload.py --workers 1 --out overload.jsonl
```

For the CPU load add `--cpu` to the last command (use a fresh output path),
or set `only=cpu` in the x64 workflow below. CPU JSON rows include `work_ns`,
`iterations`, per-window `worker` and `probe` instead of storm and memory data.

For the free workflow use `prototype.yml` with `groups=["overload"]`,
`hosts=[1]`, `checks=false`, `rounds=1`, `workers=1` on `ubuntu-24.04`
or `workers=2` on `ubuntu-24.04-arm`. Do not mix other groups into this job.
The artifact `baseline-overload-1` includes the environment and one JSON line
per arm with every window, outcome histogram, lag and client CPU fraction.
`void` excludes a trial from comparisons. `storm_complete` and `returned`
are observations, not reasons to erase a leak or a refusal. Check storm `void`
separately. Failure to come back by the cutoff does not imply a permanent leak.

For the integrator only: on the 32-core arm64 host use `--workers 8 --full`.
Eight client processes stripe the global sequence by index, on separate cores
with one common monotonic epoch. A saturated stripe invalidates the whole
sample. Nine server lifetimes at 168 s each require 25.2 minutes before drains,
client synchronization, setup and compilation. Budget 35 minutes, about **$0.66**
at the [previous arm64 rate](multicore.md#runs-and-cost) of $0.01875/minute;
a 45-minute job cap would cost about $0.84. This assumes the same 32-core
allocation behind the 30-vCPU label; verify topology and price first.

## After replacement: soak

For a continuous 24 h or longer use a self-hosted Linux runner or a supervised
process on an existing dedicated host outside GitHub-hosted jobs (six-hour
limit). Keep the same server PID through repeated cycles, rotate load order,
and checkpoint per-cycle raw counts, post-drain RSS and peak to disk hourly.
Compare each idle snapshot to the original warm baseline, not to the previous
cycle. Stop on a stuck drain; retain the last good and first bad inventories.
On existing hardware this takes 24 host-hours/day and no additional runner
fee, excluding electricity. A free fallback is five sequential five-hour jobs
with a fresh process each time ($0 at the public-repo rate); that checks
repetition, **not** 24 h retention. At the above hosted rate 24 billed hours
would be $27, before setup, not a quote for a self-hosted machine.
