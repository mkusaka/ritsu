# Attribution before the next replacement candidate

The subject is `b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf`,
not the adopted runtime. The [rehearsal at `a7e91fa6`](https://github.com/mkusaka/ritsu/blob/7ab50476e19b120296b691f1575aacf82066aa0c2ec052111dbe13f0cd950161/docs/task-core-stage2-rehearsal.md)
sets the questions, not the outcomes for this subject. Use official Rust
1.101.0 on free hosted Linux with physically separate server/client CPU
sets. Publish raw receipts, arm order and failures. No diagnostic changes
production code or judges a replacement condition.

## Readout

**Do not freeze a repair from this run alone.** Reducing to one worker
closed the measured fresh CPU gap without isolating its cause. The one
comparable EPYC candidate trace places the busy-tail delay before the
read wake, mostly while the waiter was runnable off CPU. Closed-upload
TCP counts match present closely and do not support an extra-call repair.
Phase-level ARM64 CPU and wake attribution remains open.

Raw Linux receipts: [free-host run 53265816523](https://github.com/mkusaka/ritsu/actions/runs/53265816523),
checkout `7115da8f` with an unchanged product tree. Both x86-64 jobs and
both ARM64 jobs finished. `A` and `B` are the same executable with separate starts. The reduction applies the existing
`load_ok` checks to the raw tail rows: the client checks identity and drains
outstanding replies itself. The original diagnostic flag also compared
in-window reply count with the drained latency cohort; these are different
windows and need not have equal counts. No workload limit changed.

The candidate-to-present p99.9 loss reproduced on both x86-64 hosts,
while p99 was 0.17–0.38× present. The duplicate spread makes the Xeon
p99.9 loss inconclusive by itself and the Tokio ordering did not reproduce.
Each label had five valid rounds; the two label medians have equal weight.

| Host | Candidate/present p99 | Candidate/present p99.9 | Candidate/Tokio p99.9 | Same-binary p99.9 high/low: present / candidate / Tokio |
| --- | ---: | ---: | ---: | ---: |
| AMD EPYC 9V45 | 0.384 | 2.940 | 1.434 | 1.220 / 1.011 / 2.312 |
| Intel Xeon 6975P-C | 0.174 | 2.369 | 0.764 | 1.053 / 2.396 / 1.630 |

On EPYC, only one of six traces per arm preserved p99.9 to within 15%
of its own short native control. On Xeon, two present and one Tokio trace
qualified; no candidate trace did. In the EPYC captures the slowest 40
replies per arm averaged the following intervals, in µs. A runnable waiter off CPU is a
guest scheduling observation, not proof of a hypervisor, power state,
lookout period or queue-order cause.

| Arm | End to end | Runnable waker off CPU | Other readiness to wake | Other wake to poll | On-CPU computing overlap within wake to poll | Outside readiness to poll |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Present | 1,093 | 940 | 76 | 48 | 0 | 30 |
| Candidate | 2,075 | 1,887 | 27 | 148 | 34 | 13 |
| Tokio | 1,647 | 1,475 | 22 | 136 | 45 | 14 |

The compute column is contained in the wake-to-poll interval. No capture
identified a task ahead of the request in a runtime queue. During the
candidate's runnable-waker interval, one server logical CPU had a marked
computing poll for 1,883 µs/reply and the other ran a non-server guest TID
for 1,886 µs/reply; one TID accounts for nearly all of that second number.
To reproduce, intersect each waker's runnable interval from `sched_wakeup`
and `sched_switch` with its request's readiness-to-wake interval, then
intersect both server CPU timelines with that window. The compute subset is
where the active TID is between its `B` and `E` markers. Present and Tokio
also show both logical CPUs occupied in their comparable
capture. This identifies guest competition during the delay, not the
other process's identity or why the runtime chose that waiter. The
[named repeat](fresh-lifecycle.md#which-process-occupied-the-busy-tail-cpus)
identifies only the competitors on the new guests. An epoll
return on the waker thread appeared for all 40 joined tail replies in each
capture; it does not identify the returned event as the request's edge.
The low qualifying trace count limits this to the captures, not all native
losses.

### HTTPS upload on x86-64

All 12 traced samples made exactly one TCP write per checked reply and
returned 1,050,068.9 read bytes and 162 written bytes per reply. TCP read
attempts per reply, including unsuccessful attempts:

| Host | Present | Candidate | Tokio |
| --- | ---: | ---: | ---: |
| EPYC | 60.21–60.85 | 60.06–60.82 | 70.50–70.99 |
| Xeon | 61.11–61.59 | 60.26–60.55 | 72.41–73.94 |

Candidate failed receives/reply were 0.82–0.92, versus 1.09–1.83 present
and zero Tokio. Native candidate CPU/reply was 1.024× present on EPYC
and 0.968× on Xeon (average of duplicates); the EPYC candidate duplicates
alone differed by 1.168×. Extra candidate calls or bytes do not explain
an HTTPS upload loss vs present on these two hosts. Trace CPU is not native
CPU; the TCP bytes include protocol framing and the mean can hide early
connection turns.

### Fresh connections on ARM64

On Neoverse-V3 the strongest reproducible control was **one worker**.
The two-worker candidate cost 1.36× / 1.05× / 1.20× / 1.11× present for
HTTP/1.1 / HTTPS / WebSocket / HTTP/2; with one worker the ratios were
1.02× / 0.98× / 0.96× / 1.01×. All native duplicates qualified. Same-worker
execution removes inter-worker handoffs, but also changes parking, wake
traffic and idle search; it does not charge the gap to migration alone.
With two workers and persistent connections, none of the four cells cost
more CPU than present. This removes several lifecycle phases together, not
one measured cost per phase.

Native server CPU in µs/checked reply, present / candidate / Tokio:

| Protocol | Fresh, two workers | Fresh, one worker | Reused, two workers |
| --- | ---: | ---: | ---: |
| HTTP/1.1 | 35.05 / 47.53 / 46.89 | 34.80 / 35.36 / 29.96 | 13.00 / 12.16 / 16.71 |
| HTTPS | 138.55 / 145.39 / 134.15 | 140.53 / 138.03 / 127.84 | 14.36 / 13.64 / 17.88 |
| WebSocket | 50.18 / 60.07 / 63.79 | 50.47 / 48.54 / 51.09 | 11.81 / 10.49 / 11.65 |
| HTTP/2 | 73.38 / 81.31 / 81.40 | 57.96 / 58.79 / 56.38 | 26.49 / 16.54 / 15.78 |

Two-worker counter windows on the same host, mean of duplicate labels per
lifecycle, in the same order. These are totals, not costs assigned to phases.

| Protocol | Instructions, thousands | Cycles, thousands | Linux switches | Linux thread migrations | Rust allocations | Rust allocated bytes, thousands |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP/1.1 | 145.6 / 159.6 / 159.3 | 99.1 / 129.3 / 123.4 | 3.19 / 4.21 / 5.01 | 0.005 / 1.993 / 1.990 | 17 / 17 / 17 | 14.4 / 13.5 / 38.1 |
| HTTPS | 1023.6 / 1029.2 / 984.3 | 421.5 / 434.5 / 397.9 | 5.19 / 6.21 / 5.00 | 0.013 / 1.986 / 0.012 | 124 / 124 / 111 | 65.6 / 62.2 / 62.0 |
| WebSocket | 213.7 / 218.2 / 250.2 | 139.2 / 163.3 / 176.5 | 4.20 / 5.20 / 5.00 | 0.015 / 1.998 / 1.983 | 22 / 21 / 26 | 10.3 / 9.0 / 152.4 |
| HTTP/2 | 273.5 / 276.3 / 283.5 | 199.2 / 221.7 / 215.5 | 5.20 / 5.64 / 6.00 | 0.011 / 1.988 / 1.261 | 33 / 29 / 29 | 44.4 / 43.3 / 47.0 |

The syscall windows show about one `accept4`, two `epoll_ctl` and one
`close` per lifecycle for each runtime. Those are not extra candidate
operations. Candidate futex calls were about two higher than present for
HTTP/1.1, HTTPS and WebSocket, but **lower** for HTTP/2; futex calls and
context switches do not count delivered task wakes. Rust allocation
counts/bytes do not explain the common gap. Kernel PMU counting worked,
but the ARM PMU refused sampled `cpu-clock` (no sampling/overflow
interrupts), so there is no confirmed phase-specific CPU, instructions,
cycles or allocation charge for accept, spawn, registration, first read,
reply, close or retirement. Nor is there a task-identity migration count.
These gaps prevent naming and confirming individual dominant phases.
A [later tagged run](fresh-lifecycle.md#operations-by-phase) counted Rust
operations by lifecycle phase, not native cycles. The [listener replay](fresh-lifecycle.md#the-price-of-a-second-worker)
separates the external acceptor from the public `serve` path.

The later Neoverse-N2 receipt replicated the one-worker result: native
candidate/present ratios 1.153 / 1.162 / 1.180 / 1.192 fell to 0.992 /
0.991 / 0.989 / 0.989, in the same protocol order. On N2 the candidate
thread migration counts were 1.96–1.99 per fresh lifecycle versus
0.01–0.03 present; Tokio was also near two except HTTPS (0.018).
Sampling again failed. The [external-spawn pilot](fresh-spawn-trial.md)
separates the accepting thread and first worker turn from this aggregate.

### Closed uploads on ARM64

Neoverse-V3, traced TCP data per checked reply (present / candidate / Tokio).
Each trace used one write call per reply. On this host both Tokio **native**
TLS rows were above 90% client CPU; the traced counts are usable separately.

| Protocol | Read attempts | Read bytes, all three | Write bytes, all three |
| --- | ---: | ---: | ---: |
| HTTP/1.1 | 131.77 / 131.90 / 3.09 | 1,048,638.90 | 140 |
| HTTPS | 60.38 / 60.21 / 75.50 | 1,050,068.90 | 162 |
| WebSocket | 66.91 / 66.06 / 9.54 | 1,048,590.00 | 66 |

The big plaintext read-call gap is shared by present and candidate. It
cannot be booked as replacement-only extra syscalls; TLS changes the call
pattern. The next discriminating plaintext diagnostic is a histogram of
successful read sizes and their scheduling turns, not another total count.
On N2 the same three cells returned the same byte totals and one write per
reply; read attempts were 131.47 / 131.00 / 3.00 (HTTP/1.1), 60.66 /
60.04 / 74.01 (HTTPS), and 67.97 / 66.62 / 9.24 (WebSocket), in present /
candidate / Tokio order.

## What the other branches already change

These are source-level exclusions, not measurements of the fresh, tail, or
upload cells on this subject.

| Fixed trial | Work it removes | Work it does not establish |
| --- | --- | --- |
| [Burstgap portable changes](https://github.com/mkusaka/ritsu/blob/1916a8d8/docs/tokio-burst-gap.md#portable-changes-under-test) | One home Arc increment/decrement for same-runtime scheduling; a repeat lookup on an already registered source; a separate initial readiness load on a successful clear; a duplicate single-park sleeper clear; some speculative empty pops. | Initial accept/spawn/registration and retirement stay; a foreign wake still clones, and a real readiness edge still has to be matched and delivered. The empty hint cannot certify sleep. Nothing here establishes fewer upload data calls or removes time behind a long computing poll. |
| [Sleepfloor repaired protocol](https://github.com/mkusaka/ritsu/blob/a7f9cd76/docs/sleep-parts.md#who-owes-help) | Avoids coupling timer coverage to lookout attendance, covers new foreign minima, offers remaining work before a potentially blocking callback, and avoids scans or cancel locks under stated coverage/detachment conditions. The portable trial keeps timerfd. | The offer helps only eligible work that can be seen and serviced by a free peer; it does not preempt an executing poll, shorten host scheduling delay, or remove TCP/readiness work. The actual busy-tail path has to use the offer before claiming a saving. |

The burstgap trial that delayed rings saved 0.18% CPU, below its repeat
spread, and does not justify weakening the offer schedule. The older
[sleepfloor combined trial](https://github.com/mkusaka/ritsu/blob/35311290/docs/sleep-floor.md#six-host-results)
saved serial sleep calls but missed concurrent sleep and echo limits. Neither
result measures this subject's fresh or busy-tail cells.

## Repair hypotheses, ranked by evidence for a gain

1. **Fresh: retain locality through admission and the first productive
   readiness turn.** The one-worker control removes the two-worker excess,
   giving 4–26% candidate CPU headroom to parity by protocol on V3, not an
   estimate of the saving of a two-worker repair. First separate initial
   placement from park/search and notification with task IDs and a
   one-change control; do not simply reduce worker count. Keep the
   [singleton offer and blocked-turn schedule](core-park-proof.md#one-task-behind-a-blocked-turn),
   and preserve [generation, ticket and fresh-read evidence](core-readiness-proof.md)
   when handing over registered I/O.
2. **Tail: allow the available worker to service readiness without relying
   on one runnable off-CPU waiter.** Lower confidence: verify the same
   result with a named guest competitor and cohort-matched controls before
   changing the runtime. On EPYC the p99.9 needs 63% less latency to meet
   1.10× present, but even the largest traced interval is not a prediction
   of a change to native p99.9. Preserve the checked sleeper recheck and the
   same blocked-turn schedule; never consume a kernel bell owed to another
   waiter or hold the event role across an arbitrary callback.

Do not prioritize an upload repair on these counts. If a later histogram
shows short reads repeatedly yielding an otherwise productive large upload,
keep bounded cooperative turns, urgent/EOF and nonstream exclusions, and the
[observed-empty and fresh-read obligations](core-readiness-proof.md) when
revisiting the [older bulk-read trial](task-core-prototype.md#short-reads-of-a-bulk-upload).

## Rules fixed before running

- **Tail:** two x86-64 hosts, two logical server workers, 64 persistent 64-byte
  exchanges at 20,000 singles/s, and the existing computing task. Use five
  10 s rounds, separate fresh processes and an `@again` label for each of
  present, Tokio and the candidate. Require checked replies, 100,000 latency
  samples and client launch p99 ≤100 µs. Compare the host median of the two
  equally weighted labels against each control and report each binary's
  high/low duplicate ratio. Do not explain a ratio of the same size as that
  spread. Separate traces join the slowest 0.1% by frame ID, not by matching
  separate percentiles. Require 99.5% joins overall and 99% of the tail band,
  physical separation, unchanged server threads, complete kernel edges and
  replies. Report marked-vs-native p99.9 and do not transfer time attribution
  to an untraced regression if it changes by over 15%. Measure actual
  computing-turn overlap separately from waiting to run; when an event or
  task is not identified, report the remaining interval unassigned.
- **Protocols:** ARM64 fresh HTTP/1.1, HTTPS, WebSocket and cleartext HTTP/2
  at the same 500/s load and 16 lanes; closed 1 MiB uploads for x86-64 HTTPS
  and ARM64 HTTP/1.1, HTTPS and WebSocket. Start fresh processes, rotate the
  same three binaries and their duplicates. Keep all payload, request-id,
  close and server-count checks. Keep the 90% client CPU and 100 µs launch
  limits. Snapshot performance counters and outstanding or cumulative Rust
  heap only for the server; require complete counter coverage and report
  unsupported hardware or separate sampling overhead as such. Trace socket
  calls and returned bytes separately, not syscall time as native CPU. Require
  the captured TCP payload count to cover every checked application byte;
  count unsuccessful attempts but give them zero bytes. For CPU-clock samples,
  assign only a recognizable frame to a phase; `read` means any read, not
  necessarily the first. The remainder and absent per-task wake or migration
  events are unknown. Linux CPU migrations count threads, not tasks.
- **One-change controls:** keep the lifecycle and payload identical when
  changing worker count; this switches off inter-worker movement, but also
  changes runnable placement. A persistent connection with the same request
  is a control for the combined setup/teardown cost, not a way to split it
  into separate ingredients. A phase only gets a causal attribution if a
  separate intervention changes that phase and the outcome beyond duplicate
  spread. Distinguish thread-level attribution from per-task migration and
  do not report unavailable events as zero.
