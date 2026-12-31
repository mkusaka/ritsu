# Echo cost: count the server, then screen the runtime

The candidate is the opt-in joined arm, not a replacement for the present
core. Keep the shared lazy, shared adaptive, present Ritsu and Tokio arms in
the count matrix. The earlier [cost map](cost-map.md) included the peer and
varied with parking; its totals are not a per-reply budget. Preserve readiness,
rescue, timer delivery and shutdown. Nonblocking socket I/O, epoll wakeup and
the runnable handoff are distinct costs; only work the present core avoids is
a plausible prototype-specific saving.

## Criteria fixed before counting

Use official stable and Linux release code. Trace only the server; verify every
reply in a separate peer. For each arm collect echo, WebSocket and cancel
of a freshly polled timer at three doubling sizes. Measure a gated single
exchange after observing the server workers asleep, and traffic without that
gate. The initial unforced run uses eight-request trains. If parking makes
the trains unstable, collect a separate stream as well; keep both. Report all
sizes and disagreement instead of reporting just the
most favorable slope. Treat latest adjacent slopes more than 5% apart as
unstable; a small function need not itself be stable to account for its exact
sample contribution. Count syscall types separately with strace, report
executed, identifiable linked-ELF atomic instructions separately from lock
calls, and do not count a local saving offset by more atomics or syscalls.
Instruction counts under instrumentation are not CPU or tail measurements.

Timer cancellation uses the 64-byte echo as a control: add one first poll and
cancel before the reply, then report both the combined server cost and its
paired difference from echo, including any scheduling side effects. A train
has at most eight outstanding exchanges, a stream up to 1,024, and neither
claims to prevent parking.

The deciding screen uses the [adaptive rules](adaptive-lookout.md) and
[join guardrails](shard-lookout.md#screen-fixed-before-timing-on-x64-and-arm64).
Use paired free hosts on both Linux architectures, with CPU/reply and p99 on
the same rows; report p99.9 and service checks separately. The rest workload
schedules eight requests together every 100 ms across 64 connections. Require
80 replies/s ±1%, launch p99 ≤100 µs and at least 75% of arrivals within 25 µs
of the preceding one. Compare the entire burst against the unchanged joined
arm: at most 3% more CPU/reply or p99. The first- and series-help tests are
separate from these burst results. Do not adopt an arm from the counts.

## Forced park changes the instruction bill

At `c33085b0` on Linux ARM64 with stable 1.101.0, a separate peer verified
256, 512 and 1,024 replies per cell. In forced cells both workers were observed
in an epoll or futex wait before every exchange, in each of the Callgrind and
strace runs. The observations are sequential, not a simultaneous snapshot.
Report `(512−256)/256` and `(1024−512)/512` from the three raw instruction
totals. The peer, its wait observations and its sleeps are not profiled.
At 1,024 parked echoes, both joined workers were observed in epoll for all
2,048 observations in each run. The server and peer are separate processes;
these are not the screen's fixed CPU placements.

```sh
COST_TOOLCHAIN=1.101.0 python3 -B perf/echo-cost.py --ref c33085b0 \
  --mode park --mode train --mode stream > echo-cost.tsv
for ref in c33085b0 4f2776d8 e1128a4d fc7a735e; do
  COST_TOOLCHAIN=1.101.0 python3 -B perf/echo-cost.py --ref "$ref" \
    --core proto-lazy-shards --op echo --mode park > "$ref.tsv"
done
```

| Server | Parked echo Ir/reply | Parked WS Ir/reply | Parked timer + echo Ir/reply | Timer minus echo, larger slope |
| --- | ---: | ---: | ---: | ---: |
| Present Ritsu | 4,056 → 3,943 | 12,312 → 12,332 | 4,910 → 4,961 | 1,018 |
| Tokio | 3,388 → 3,420 | 21,405 → 20,920 | 5,227 → 5,250 | 1,830 |
| Shared lazy | 4,697 → 4,841 | 10,883 → 11,223 | 6,784 → 8,286 | 3,444 (unstable) |
| Shared adaptive | 3,326 → 3,416 | 9,176 → 9,185 | 5,690 → 5,545 | 2,129 |
| Joined | 3,239 → 3,265 | 9,158 → 9,012 | 4,516 → 4,385 | 1,120 |

Parked echo drift is 0.8–3.0% across the five arms; the legacy forced timer
cell drifts 18.1%. WebSocket uses different frame implementations in Ritsu
and Tokio, so that comparison includes protocol work. In eight-request trains
Ritsu and joined echo drift 30.6% and 17.4%; the peer is still serial across
trains and can change how often the server parks. The forced result does not
reproduce the historical process-wide ordering: shared lazy is 23% above
present Ritsu, while the joined arm is 17% below it. It is not a throughput
or CPU result and does not supersede the light-load CPU gate.

The separately measured unforced streams give echo slopes of 562→566 for
Ritsu, 621→641 for Tokio, 564→555 for lazy, 552→553 for adaptive, and 538→549
for joined. Slopes agree within 3.2% across all five arms. Stream WebSocket
and timer-plus-echo slopes agree within 1.6%, except Tokio's combined timer
cell (1,615→1,433, 12.7%). Separate the steady data path from the wake path:
the five streaming echo costs are close despite the much larger differences
in parked replies.

| Forced echo (larger slope) | Linked RMW/reply | Identifiable ordered accesses/reply | Outlined lock/wait calls/reply | Server syscalls/reply |
| --- | ---: | ---: | ---: | ---: |
| Present Ritsu | 56.98 | 45.11 | 0.000 | 5.22 |
| Tokio | 27.25 | 46.34 | 0.004 | 4.03 |
| Shared lazy | 71.03 | 113.29 | 0.000 | 5.58 |
| Shared adaptive | 41.22 | 64.76 | 0.008 | 4.24 |
| Joined | 39.03 | 53.28 | 0.004 | 4.19 |

RMW is executed linked-ELF machine instructions, not source-level operations;
ordered accesses are the identifiable ARM acquire loads and release stores and
can overlap an LL/SC sequence. Neither counts ordinary-looking relaxed loads
or atomics in shared libraries. The lock/wait column is named Callgrind arcs,
not all lock acquisitions: the regular mutex fast paths are inlined or call
an outlined atomic helper. The separate strace totals include kernel-call
counts, not kernel instructions. Joined's highest syscall slopes are two
`recvfrom`, one `sendto` and about 1.1 `epoll_pwait` per forced reply; the two
reads include the failed attempt to re-enroll for another packet.

### Ranked exclusive functions on every arm

Rows are ranked within each column by the later slope. Each cell records
`function: early → late` in server Ir/reply. These are exclusive counts, not
sums of caller and callee costs. `read` and `write` distinguish monomorphs.

| Rank | Present Ritsu | Tokio | Shared lazy | Shared adaptive | Joined |
| ---: | --- | --- | --- | --- | --- |
| 1 | `Attempt::poll` read: 443→443 | `Context::run`: 288→299 | `run_worker`: 407→411 | `run_worker`: 385→394 | `run_worker`: 377→382 |
| 2 | `LocalExecutor::run_until_stopped`: 239→239 | `Registration::poll_ready`: 222→222 | `Shared::has_work`: 345→376 | `Io::poll_until` read: 245→245 | `Io::poll_until` read: 245→245 |
| 3 | `Reactor::dispatch`: 249→234 | `TcpStream::poll_read_priv`: 168→168 | `Io::poll_until` read: 245→245 | `Header::schedule`: 162→162 | `Header::schedule`: 162→162 |
| 4 | `Signal::transition`: 205→205 | `ScheduledIo::poll_readiness`: 164→164 | `Duty::sleep`: 227→234 | `Readiness::edge`: 117→117 | `Readiness::edge`: 117→117 |
| 5 | `__aarch64_cas4_acq`: 184→182 | `Instant::now`: 118→118 | `__aarch64_cas4_acq`: 195→207 | `Driver::collect`: 107→109 | `Duty::sleep_owned`: 110→110 |
| 6 | `EventQueue::notify_guarded`: 179→179 | libc `__internal_syscall_cancel`: 117→117 | `__aarch64_swp4_rel`: 156→166 | `__aarch64_cas4_acq`: 102→104 | `Driver::collect`: 105→109 |
| 7 | `__aarch64_swp4_rel`: 147→146 | `Context::park_internal`: 100→100 | `Queue::wait`: 160→160 | `Io::poll_until` write: 97→97 | `__aarch64_cas4_acq`: 105→105 |
| 8 | `Enrollment::poll`: 124→124 | `Timespec::sub_timespec`: 98→98 | `Instant::now`: 151→157 | `Duty::park`: 89→88 | `Io::poll_until` write: 97→97 |
| 9 | libc `__internal_syscall_cancel`: 116→116 | libm `pow`: 98→98 | `Header::schedule`: 158→157 | `Instant::now`: 80→88 | libc `__internal_syscall_cancel`: 87→87 |
| 10 | `Instant::now`: 113→94 | `ScheduledIo::wake`: 90→90 | `Duty::park`: 130→148 | libc `__internal_syscall_cancel`: 87→87 | `Instant::now`: 87→86 |

The combined top-ten drift is 1.82%, 0.75%, 3.89%, 1.32% and 0.55%,
respectively, even though a few individual clock and park rows drift more.
The controls put readiness checks and scheduling in different bodies rather
than skipping those obligations. The recurring shared-lazy work that the
present core does not do is the repeated `Shared::has_work` check inside
its sleep and offer protocol, electing/handing off the event role in
`Duty::sleep` and `Duty::park`, and watching peers across timed waits.
At the larger slope the last three prototype arms' streaming read/write
polls are all about 100/97 Ir/reply; the present stream costs 83/64 in its
read/write `Attempt::poll`. Tokio's largest stream row is readiness
registration (116.5 Ir/reply), not its worker loop. That is why a stream
cannot recover the cost of repeatedly parking the scheduler.

### Where the largest joined costs go

Ranked by exclusive instructions per forced reply on the larger slope; the
present runtime equivalents explain what can and cannot simply be deleted.
The raw TSV also ranks every function in the other four arms.

| Joined function | Ir/reply | Work and present-core comparison |
| --- | ---: | --- |
| `runtime::run_worker` | 382 | Worker turns, queue search and dispatch. The present executor runs a fixed owner loop: no moving already-started tasks or publishing turn progress for a lookout. |
| `source::Io::poll_until` (read) | 245 | Attempts TCP reads, parks a waiter and handles the next edge. Present Ritsu does this too; `Attempt::poll` read costs 443 Ir in this sample. |
| `Header::schedule` | 162 | Queues the movable task at its current worker or distributes it. Present Ritsu posts fixed-owner work and does not offer a started task to a thief. |
| `Readiness::edge` | 117 | Advances the generation and detaches waiters without calling them under the lock. Present has a readiness transition too, with its own wait table. |
| `Duty::sleep_owned` | 110 | Own work and peer offers are rechecked after marking the seat asleep; it uses a token plus the park gate. Present uses its worker poller/rest protocol, not the movable-scheduler seat. |
| `Driver::collect` | 109 | Resolves event keys, detaches callback targets and tests due timers. Present pays for its `Reactor::dispatch` (234 Ir) rather than this driver. |
| `__aarch64_cas4_acq` | 105 | Outlined acquire CAS, used for mutexes and state. Present also pays it (182 Ir); this symbol is not one lock. |
| `source::Io::poll_until` (write) | 97 | Takes the ready write side and handles short or blocked writes; present also attempts the socket write. |
| libc `__internal_syscall_cancel` | 87 | Cancellation-point wrapper on socket calls. The present core also enters libc and the kernel; this cost is not all scheduler overhead. |
| `Instant::now` | 86 | Monotonic clock calls for turn/event pacing, lookout and deadlines. Both runtimes read the clock; present does not run the prototype lookout or its shared worker patrol. |

The legacy-specific debt is larger: `Shared::has_work` alone is 376 Ir/reply,
`Duty::sleep` 234 and `Duty::park` 148, with the shared wait and patrol limit
also increasing clock and time-subtraction work. Shared adaptive removes
most of that sleep-patrol work; joined removes the shared role itself.

## Three cuts on the joined arm

Each row compares one commit to its immediate runtime parent in the forced
park echo. The whole-server slope includes timed looks and process startup
noise; refer to the changed function as well as the total. These cuts remove
work rather than replace it with notification or atomic operations.

| Commit | Exclusive instructions in the changed path, per reply | Whole-server Ir/reply (larger slope) | Linked RMWs at 1,024 replies | Syscalls at 1,024 replies |
| --- | --- | ---: | ---: | ---: |
| `4f2776d8`, owned leave | `sleep_owned` + `Duty::leave`: 131 → 109; one fewer ordered load | 3,265 → 3,186 | 40,332 → 40,302 | 4,500 → 4,567 |
| `e1128a4d`, empty Linux alarm | `Alarm::update`: 56 → 0; one uncontended alarm mutex removed per park | 3,186 → 3,059 | 40,302 → 38,186 | 4,567 → 4,556 |
| `fc7a735e`, one waker | Waker `Drain::drop`: 16.8 → no positive steady slope; the combined two delivery bodies also fell 0.4 | 3,059 → 3,050 | 38,186 → 38,045 | 4,556 → 4,471 |

Across all three sizes, original to final totals went from 6,995,677 to
6,744,231 instructions, 71,039 to 67,181 linked RMW instructions, and 8,150 to
8,102 strace calls. The 1,024-reply sample has 50 more `epoll_pwait` and 17
more futex calls at the owned-leave step. The old leave branch cannot ring or take a watcher or limit
on a dedicated queue; the cut removes a check and keeps the same sleep-bit
release and delivery order. Timed looks, lock contention and kernel scheduling
are still in the raw totals, so that particular whole-server comparison alone
cannot qualify the cut. The first smaller alarm slope is also noisy (6.4%
drift); the disappearing alarm body and mutex are the direct counts, not a
claim that 127 Ir/reply was all alarm work.

The 512/1,024/2,048 repeat finds 131→109 Ir for the two park-exit bodies,
56→0 for the alarm body and 14.4→1.3 for waker-drain destruction. At 2,048
verified replies the four revisions used **6,946,781 → 6,920,275 → 6,750,293
→ 6,695,907 Ir** and **80,023 → 79,846 → 75,998 → 75,972 linked RMWs**.
The strace totals were **8,958 → 8,918 → 9,096 → 8,918**. The step with an
increase in raw strace totals changes between the two runs; the repeat's
alarm step has more futex calls and empty event looks, not an added timerfd
arm on the empty path. The larger whole-server slopes were 3,150→3,161→
3,053→3,060 Ir/reply. Do not assign the smaller whole-server changes to a
cut when their signs reverse; use the direct path counts. Across the bundle,
both largest samples used fewer instructions, atomics and syscalls.

Only the dedicated epoll owner sets its timerfd, so an empty deadline snapshot
can skip the alarm mutex. A remote new minimum still interrupts the queue;
no lock is bypassed for a nonempty deadline. The epoll unit test exercises a
bell on an empty wait and then a timerfd edge. The one-waker cut empties the
batch before the same callback and leaves the multiple-waker path unchanged;
its delivery proof checks the ordered callback log. None changes a park-gate
transition or proves the open joined delivery and retirement boundaries.

## ARM64 timing screen

[Run 52865835350](https://github.com/mkusaka/ritsu/actions/runs/52865835350)
did not clear the screen. The [paired readout](screen-reading.md#echo-cuts-a-failed-job-is-not-a-blanket-exclusion)
keeps six valid host-1 rest-burst rounds after rejecting rounds 4 and 7 for
late launches. The rest cell passes on ARM64, but qualified light CPU and
series help miss their limits. Duplicate drift leaves six other ARM64 cells
without a verdict. No x64 result was supplied.

## Dispatch (integrator only)

Publish the integrated ref with `c33085b0` available as the unchanged joined
control. Verify `LONG_RUNNER` is unset or free. Use eight rotating rounds on
three hosts per architecture; the duplicate adaptive control detects drift.

```sh
for runner in ubuntu-24.04 github-arm64; do
  gh workflow run prototype.yml --repo mkusaka/ritsu --ref "$REF" -f runner="$runner" \
    -f groups='["any"]' -f hosts='[1,2,3]' -f rounds=8 -f workers=2 -f window=10000 -f checks=true \
    -f runtimes='ritsu,tokio,proto-lazy,proto-lazy-adaptive,proto-lazy-adaptive@w2,proto-lazy-shards+c33085b0,proto-lazy-shards' \
    -f only='^(single-(5000|20000)(-64)?|rest-burst-64|closed-64-64|busy-worker|even-paced|paced-64|blocked-worker(-first|-series)?)$'
done
```

After the two runs finish, preserve their artifacts separately and apply the
paired gate. It requires one revision, stable 1.101.0 and all six hosts, at
least three qualified common rounds per cell and host, the duplicate within
3%, and the separate attributed help rows. It reports CPU/reply, p99 and
p99.9 together. An exit of 1 misses a limit; 2 is no verdict. The gate is
not a substitute for green Actions correctness jobs (including settled-idle
and socket/timer service checks). If both qualify, run the separate
same-depth replay screen before any paid run.

```sh
gh run download "$x64_run" --repo mkusaka/ritsu -D free/x64
gh run download "$arm64_run" --repo mkusaka/ritsu -D free/arm64
python3 -B perf/echo-screen.py free
```

`python3 -B perf/test_echo_screen.py -v` tests the published dispatch with a
local shell stub, feeds its selected scenarios through the result writer,
and checks the reader against paired, regressed and missing evidence. It
does not contact GitHub or run a timing sample.
