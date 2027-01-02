# What wakes the second worker on a fresh connection?

**Keep eager registration.** With the external acceptor, the moving core
wakes a peer for driver coverage, not a second connection. Delaying the
wake to a read miss usually just moved it to close. The [worker-count
control](#the-price-of-a-second-worker) found a larger cost with the
ordinary `block_on(serve)` call than with the external fixture. Spawning
`serve` narrowed the gap to present but did not match Tokio. These are
measurements of this implementation, not a minimum cost for shared work.

## Which thread accepts

[`serve`](../crates/ritsu-http/src/serve.rs) is a future, not a thread.
`serve_with` drives `accept_loop` on its poller. It reaps completed children,
acquires a seat, races cancellation with `listener.accept()`, and waits
for JoinSet admission of a supervised connection. Preparation, the request
handler and writes run in that child. The documented `Runtime::block_on`
drives the listener on the caller (a local executor on present); spawning
that same future puts its accept, reap and shutdown work on a worker. An
uncooperative handler on that worker can delay shutdown. Do not silently
move the supervisor or batch past cancellation or seat checks.

The [replay](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/perf/fresh_lifecycle.py) uses the actual public H1 function
on present. In a disposable copy it also compiles the same source with
moving listener, stream and spawner types, obtains the peer address from
the stream and adapts the moving JoinSet's key-only return. This measures
successful service, not error, shutdown or admission equivalence. Both
use the same H1 handler. Tokio accepts via its runtime listener and uses
Hyper without Ritsu's supervision. The external control instead blocks in
`std::net::TcpListener::accept` and passes a std stream to a child. Only
that last path tried delayed `from_std` registration; the trial was reverted.

## Which process occupied the busy-tail CPUs

In [run 53281533137](https://github.com/mkusaka/ritsu/actions/runs/53281533137),
`provjobd1209540` (TGID 2038) dominated non-server guest work on the two
server CPUs in all eight present/Tokio controls. In the one trace within
15% of native p99.9 (Tokio A, unpinned observer, 1.076×), the slowest 40
replies averaged 2,170 µs with their waker runnable off CPU before wake.
The named group occupied 2,162 µs/reply, 99.65% of non-server, non-idle
occupancy in those intervals. The controller, trace launcher and client
accounted for none of that recorded time. Pinning the controller did not
remove the competitor; all four pinned traces missed the perturbation
limit. A kernel thread name and TGID are not a diagnosis of the host,
or an identification of the old guest's TID 1735. Leave placement alone.

The [one repeat](https://github.com/mkusaka/ritsu/actions/runs/53287668966)
on EPYC 9V74 qualified one of four moving traces, two of four present and
neither pair of Tokio traces. Moving A (1.132× native) averaged 2,081 µs
runnable off CPU in the slowest 40. Across both CPUs, other guest work in
those intervals was 1,191 µs/reply from `Runner.Listener` (TGID 2302,
`.NET TP Worker`), 890 from `provjobd3665674` (1729) and 14 from `rcu_sched`.
Occupancies can overlap. Both qualifying present captures also saw `provjobd`;
one saw 28 µs of controller time per reply. The Python-dominated moving
capture was 1.935× native and is excluded. These guests were not isolated;
there is no evidence here that moving the client would remove the delay.

## Hypothesis and limits before the screen

The earlier [ARM64 totals](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/stage2-attribution.md#fresh-connections-on-arm64)
are **calls**, not two extra wakes. In the archived V3 H1 A trace the
external acceptor issues 963 private futex wakes on the moving core and
979 on present. Only on the moving core do workers issue another 935 wake
calls, often directly after `EPOLL_CTL_ADD`. There is also a wait for the
newly active worker to sleep again. Tokio 1.55.0 uses its reactor's eventfd
as well as futexes. Count both, and distinguish syscall attempts from wakes
returning one. The old trace omits epoll waits; it cannot identify every
reason or measure when a worker returned to sleep.

The candidate creates `TcpStream` on the worker. `Async::new` registers it,
`Driver::add_with_limit` calls `attend` if the queue can gain a waiter, and
`Bell::ring` can wake another worker before anyone has tried to read. Unlike
an external `spawn`, this is a request for driver coverage, not a runnable
connection. In contrast the moving listener's own `accept` already tries I/O
before registering. Tokio 1.55.0 `net/tcp/stream.rs` and `io/poll_evented.rs`
register on adoption; its shared poller need not use the same bell. Linux
`epoll_ctl(2)` ADD samples current readiness. The [prior placement
trial](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md) did not remove this source of work.

**Single intervention:** only for adopted moving TCP streams, set nonblocking
mode immediately, keep the shared-descriptor flag, and take the existing
unregistered path through `Io::attempt`. Leave `Async::new`, UDP, listeners,
Unix sockets and the present implementation eager. A real miss still needs
registration and attendance before suspension. The [schedule test](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/crates/ritsu-core-proto/tests/fresh_spawn_schedule.rs)
checks arrivals on either side of ADD and subscription against omitting
attendance; Linux readiness and eventual delivery are assumptions. Do not
suppress a call for a published child or hand off an unprotected event.
A connection that completes without waiting needs neither ADD nor that
attendance call. Expected cost: registration errors are reported at the
first operation that needs it; a miss can cost an extra syscall. Recheck
[readiness tickets and generations](core-readiness-proof.md) and duplicate
teardown. No new sleep, cancellation or wake transition.

- On three free GitHub ARM64 machines use official 1.101.0, two server
  workers on separate physical cores from the client, 500 fresh connections/s,
  16 lanes, 64 bytes each way, two-second windows, rotated/reversed starts,
  two labels and five rounds. Require checked replies, counts and closes,
  launch p99 ≤100 µs and client CPU ≤90%. Compare only common valid labels
  (at least three rounds per label); report both label medians, then pair
  host means of those medians. No invalid sample is a zero. No pooling
  with Ubicloud, earlier runs, or diagnostic builds.
- External H1 is primary. Predict ≥10% less CPU and ≥0.5 fewer worker wakes
  per connection. A smaller improvement is useful only if it beats the
  duplicate range of both versions on at least two hosts and the median
  CPU ratio is below one. Require the paired host median CPU and p99 ratios
  ≤1.10 vs eager for H1, HTTPS, WebSocket and H2. Report present and Tokio
  separately. Require zero lost help and held p99 ≤3 ms in 200 blocks;
  the no-help plant must show ≥25 ms median held. Keep missed cases open.
- Separately compare H1 `serve` driven by `block_on` and by a spawned task.
  The public API is still present-core only. Replay its source with moving
  listener, spawner and JoinSet bindings, not a second public backend.
  Tokio uses its own listener and Hyper. Do not transfer a gain on `from_std`
  to the public accept loop or recommend moving its shutdown supervisor onto
  a worker from CPU alone.
- Count H1 sites using [burstgap's pinned counter](https://github.com/mkusaka/ritsu/blob/46a7227d/perf/atomic_sites.py)
  in a separate rebuilt sysroot, never for timing. Keep unknown lines and
  unmatched wake reasons visible. Count idle returns in a separate kernel
  trace, not as native CPU. Burstgap `46a7227d` optimizes already registered
  operations and scheduling; sleepfloor `063c0681` changes waits, alarm
  coverage and offers. Neither removes this first registration.
- For x86-64 repeat the [identity controls](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md#criteria-before-timing)
  once, retaining the 15% perturbation and join exclusions. A name in a new
  trace cannot identify a vanished TID in an old one.

## Registration trial: rejected

[Screen at f0d2f67a](https://github.com/mkusaka/ritsu/actions/runs/53287668966):
659/660 valid on three Neoverse-N2 machines. One HTTPS round on host 3
was excluded across arms. Delayed/eager H1 CPU ratios were 1.077, 1.065,
1.062. There was **no** CPU win on the primary workload. Median ratios:

| Delayed/eager | CPU | p99 |
| --- | ---: | ---: |
| H1 | 1.065 | 0.999 |
| HTTPS | 0.922 | 0.971 |
| WebSocket | 1.039 | 0.967 |
| H2 | 0.974 | 0.964 |

All 600 blocked turns completed, held p99 1.996–1.997 ms; the no-help
plant showed 50.064–50.067 ms median. Do not trade later registration
errors for an isolated HTTPS gain. The first [timeline](https://github.com/mkusaka/ritsu/actions/runs/53288358524)
failed reduction on trailing blank lines. Replaying the raw capture after
fixing the parser found 986 ADD/DEL pairs in 1,000 delayed H1 connections.
The peer can still be open after the response: `Core::close` half-closes
and [discards input](http-server-proof.md) to avoid losing a response to a
reset. An immediately ready first read does not imply a wait-free close.

## Worker-count control: criteria before timing

Restore the original eager sources. Repeat just H1 in all three accept
modes. Pair adjacent one- and two-worker starts of each binary, reversing
order across rounds and hosts, with the **same two-CPU server mask**.
Use the validity, duplication, five rounds, three hosts and help controls
above; pair the intersection across all six cells in each mode. Report
CPU and p99 for each label. Count a two-worker premium only if the host
median ratio exceeds one and the increase exceeds both duplicate spreads
on at least two hosts. Compare the absolute CPU increase with present and
Tokio; do not assume the whole difference is futex time. One worker is a
control, not a proposed default: it cannot help a blocked poll.

## Counted H1 paths

[Run 53292486683](https://github.com/mkusaka/ritsu/actions/runs/53292486683),
V3, `lifecycle-sites-1`, `operations.jsonl` and `<arm>-<label>.{csv,sites,reasons.csv,callers}`.
Here `eager` is the original moving behavior, `candidate` the rejected
trial. All eight counted runs and twenty kernel traces met the load checks.
Each count below is A/B **per 1,000 checked connections**, not an estimate
of CPU or an extrapolation from a sample. The ordinary client is not counted.

| Counted server | Present | Moving | Tokio | Delayed |
| --- | ---: | ---: | ---: | ---: |
| Accept, spawn, first poll, handler, finished (each) | 1000/1000 | 1000/1000 | 1000/1000 | 1000/1000 |
| Readable reports | 993/995 | 2011/2007 | 1012/1012 | 994/994 |
| SeqCst loads | 3983/3990 | 109713/105663 | 3047/3036 | 66990/68118 |
| RMW attempts | 184883/185028 | 243963/239581 | 178437/178353 | 172496/172516 |
| Successful std mutex locks | 46028/46076 | 57611/56202 | 39175/39145 | 36168/36086 |
| Moving/Tokio driver claims | — | 2646/2442 | 1050/1040 | 1053/1181 |
| Futex wake successes | 1000/1000 | 1996/2002 | 1994/1995 | 1928/1806 |
| Futex wake misses | 0/0 | 1/5 | 0/0 | 1/0 |
| Futex wait calls | 1000/1000 | 2196/2202 | 1994/1995 | 2127/2005 |

Locks and claims overlap atomic operations. Readable reports are not bytes,
unique packets, or polls. The moving `tell` ran 1,000 times in both labels;
there were no visits to the instrumented steal path or stolen tasks. **One
extra worker wake and its return to waiting**, not two extra wakeups, is
the main futex difference from present. Expand `callers` PCs in each reasons
row and group by the following enclosing symbols:

- Present: `Queue::notify` → `Parker::unpark` → `Plain::wake` from the
  external submitter accounts for all 1,000/1,000 successes. The connection
  worker services its own reactor. There is no comparable driver handoff.
- Moving: `Spawner::start` → `Shared::tell` → ring accounts for 995/994.
  `Driver::add_with_limit` → `attend` rings a sleeper 995/996 times for
  reactor coverage, **not** to steal the connection. `keep_watch` → `attend`
  adds 3/6. The remaining successes are clock enrollment (2/3) and mutex
  unlock (1/3); misses are mutex (1/4) and clock (0/1). Delaying adoption
  left 985/991 registration wakes; submission contributed 941/814, clock
  1/1, mutex 1/0 plus 1/0 misses. No wake-all calls.
- Tokio: remote `schedule_task` accounts for 1,000/1,000. Leaving search
  (`transition_worker_from_searching` → `notify_parked_local`) accounts for
  994/995. This is a search handoff, not first registration. A parked driver
  can instead be interrupted by an eventfd write.

The inline symbol heuristic left 346,244 of 353,676 moving A operations
unassigned. For a separate repeat use dynamic phase tags on the source-line
CSV. Save the phase across Pending in the connection future, clear it before
returning to the scheduler, and keep operations outside tagged scopes separate.
This diagnostic cannot establish duration or justify skipping a readiness
handoff before a user callback.

## Does the caller need a peer?

The separate V3 `timeline.jsonl` in the same run recorded Linux syscalls
and scheduler edges, without rebuilding std. For each external arm and
label: 1,000 successful accepts, ADDs, DELs, data reads, response writes,
shutdowns and closes (except only 985/993 ADDs and DELs when delayed).
Each received 141,890 and sent 159,000 TCP bytes. The Ritsu arms used
`sendto`, then read EOF 1,000 times; Hyper used `writev` without that EOF
read. The counts below exclude interrupted accepts. Divide by 1,000 for
a mean per lifecycle; the two passes need not make the same scheduling
choices.

| External, A/B | Present | Moving | Tokio | Delayed |
| --- | ---: | ---: | ---: | ---: |
| `recvfrom` returning EAGAIN | 1988/1985 | 0/0 | 0/0 | 985/993 |
| `epoll_pwait` returns with matching entry | 2175/2175 | 2028/2024 | 2066/2069 | 1025/1027 |
| Main → worker successful futex wakes | 1000/1000 | 987/991 | 4/6 | 966/970 |
| Main eight-byte writes waking a thread | 0/0 | 13/9 | 996/994 | 34/30 |
| All successful futex wakes | 1000/1000 | 1991/1998 | 1000/1000 | 1955/1970 |
| Completed futex waits with matching entry | 1000/1000 | 2192/2199 | 1000/1001 | 2155/2171 |

For each eight-byte `write` return, count `sched_waking` inside the syscall
on the same thread. This is consistent with eventfd, not an FD lookup.
Tokio's worker also issued 4/6 such writes. In the counted build Tokio used
futexes at both sites instead. Do not subtract those runs or infer that a
worker did not wake just because no futex was used.

Sort `kernel.txt` by monotonic timestamp and join `before-threads.json` to
`W` targets. For an unambiguous worker-to-worker futex wake (one target,
return >0), find the caller's next `B` (non-runnable switch out):

- On moving, the previous syscall was ADD in **all 1,000/999** such wakes.
  Median time from wake return to blocking was 22.55/22.29 µs; 970/976
  blocked within 25 µs. The main thread blocked in about 2 µs median.
- With the delay, 985/991 peer wakes still followed ADD, now after a read
  miss. All blocked within 25 µs (median 9.38/9.26 µs). Waiting for EOF
  moved the wake later instead of removing it.
- On Tokio 996/992 single-target peer wakes followed an epoll wait; median
  to blocking was 16.32/16.32 µs. Present had none. A `W` edge alone is
  not a delivered futex wake: Tokio B had 1,002 such kernel targets but
  only 1,000 successful futex returns.

These are **instrumented wall gaps**, including tracing, not native CPU or
proof that the caller can safely defer the wake. The worker often reaches
its next driver check soon, but can block in a handler before then. A new
policy must cover the first miss before suspension, keep generation and
sleeper rechecks, and still help a blocked poll within 3 ms. The schedule
model tests a missing handoff, not a bound on OS scheduling.

The caller changes with the listener. In moving `block_on(serve)` a worker
woke the caller 1,000/1,000 times and the caller woke a worker 1,000/996
times. Present had 1,000/1,000 successful futex wakes total and Tokio
2,000/2,000. Spawning the listener cut total wakes to 563/580 on moving,
500/500 on present and zero on Tokio. This changes who accepts, admits and
reaps children, not just the notification used to submit a child.

## Operations by phase

[Tagged repeat at 8bb23611](https://github.com/mkusaka/ritsu/actions/runs/53294550408),
N2, restored eager moving sources (`candidate`). All six counted windows
qualified. Of 18 separate kernel traces, exclude present `serve` B (372 µs
launch p99); do not pool with V3. In `lifecycle-sites-1`, group each
`<arm>-<label>.csv` by `phase` and `source` and sum `count` for the first
14 operations in `operations.jsonl`: SeqCst loads plus RMW attempts, not
stores, other loads, fences, kernel or C atomics. Mutex and lifecycle markers
are not added again. `*.stages` retains raw PC, operation, count and tag;
`*.sites` has inline stacks. Both labels again checked 1,000 accepts,
spawns, first polls, handlers and finishes apiece.

| Operations per 1,000 external H1 connections, A/B | Present | Moving | Tokio |
| --- | ---: | ---: | ---: |
| Accept through preparing the child | 6000/6000 | 3000/3000 | 2000/2000 |
| Submit through next accept attempt | 16015/16006 | 14958/14823 | 15765/17788 |
| First poll: adopt/register through protocol entry | 5000/5000 | 25568/25019 | 5000/5000 |
| Readable event dispatch | 15482/15708 | 13467/14047 | 4913/5014 |
| Protocol entry through request head | 12125/12175 | 16139/18392 | 29883/29942 |
| Handler including body through reply | 9000/9000 | 10000/10000 | 26000/26000 |
| H1 close or Tokio TCP shutdown through completion | 43624/43755 | 37409/36109 | 8998/8996 |
| Outside those scopes | 94127/94880 | 212635/204154 | 81994/83952 |
| Total | 201373/202524 | 333176/325544 | 174553/178692 |

The connection wrapper saves its stage on each yield. Readable dispatch
covers `report_read`, moving `Readiness::report` for a readable event, or
Tokio `set_readiness` and `wake`, not later polls. Outside includes task
bookkeeping before and after the marked future, parking, other events,
lookout and retirement; it is **not** a queue-time estimate. It accounts
for 118,508/109,274 of the 131,803/123,020 extra counted operations vs
present. Examples in moving `outside`: `timers.rs:55` first-deadline loads
25,014/23,985; `runtime.rs:174` lock CAS 18,517/17,906; `marks.rs:286`
search-bit loads 9,824/9,498 and `marks.rs:270` offer loads 9,340/8,916.
Do not assign these to one connection's poll or add savings from neighboring
trials. In particular the delayed V3 build did fewer counted operations
without improving the N2 native H1 screen.

The N2 stacks again show **no steal** on moving. Successful futex wakes:
present submission 1,000/1,000; moving submission 986/941, registration
952/891, lookout 1/1, clock 2/1, mutex 1/0; Tokio submission 233/751,
search handoff 884/951. Moving missed 2/2 mutex wakes and 1/0 clock wakes;
no other misses. Absolute wake counts change with instrumentation and
which parker holds the driver. They are not native per-phase timings.

## The price of a second worker

[Paired control at e827c091](https://github.com/mkusaka/ritsu/actions/runs/53293340737),
three GitHub N2 hosts. 536/540 windows qualified. Host 1 `serve` label B
lost rounds 0 and 2 across all six cells to four launch misses, leaving
three common rounds. All other labels retained five. The 600 held turns
lost none, held p99 1.994–1.999 ms; no-help medians 50.062–50.065 ms.
`crates/*/src` matches `b49c2505`. No candidate repair or swap verdict.

| Median paired CPU increase, µs/reply (two/one) | Present | Moving | Tokio |
| --- | ---: | ---: | ---: |
| External | +4.09 (1.048×)¹ | +10.94 (1.133×) | +24.97 (1.347×) |
| `block_on(serve)` | +5.27 (1.054×) | +43.92 (1.481×) | +18.02 (1.242×) |
| Spawned listener | +18.51 (1.211×) | +28.92 (1.340×) | +2.41 (1.040×)¹ |

¹ Did not beat both duplicate spreads on two hosts. Differences and ratios
are medians of the three host differences and ratios, not differences of
pooled medians. For each `native.jsonl` filter the common `(case, label,
round)` keys, take the median per label and average A and B on that host.

| Accept mode | Moving/present CPU, 1 → 2 | Moving/Tokio CPU, 1 → 2 | Two-worker moving p99 vs present / Tokio |
| --- | ---: | ---: | ---: |
| External | 0.994 → 1.075 | 1.177 → 0.991 | 1.056 / 0.994 |
| `block_on(serve)` | 0.942 → 1.291 | 1.253 → 1.488 | 1.092 / 0.983 |
| Spawned listener | 0.946 → 1.054 | 1.360 → 1.737 | 1.004 / 1.002 |

This reproduces the earlier screen's listener direction (two-worker moving
CPU 1.280× present using `block_on`, 1.042× spawned). Sharing adds cost even
where it buys no throughput at 500/s. Tokio pays **more** to add a worker
externally but **less** with its listener. The supervised `serve` path is
not Hyper, and the two-worker penalty is not universal. Do not change the
public shutdown contract, remove parallel capacity or suppress attendance
based on this result. The [supervisor follow-up](supervisor-handoff.md#paired-screen-results)
separated caller and worker CPU and lent acceptance alone to a worker.
That saved 20.22 µs on a separate N2 screen but missed both CPU limits.

### Paired label medians

Each cell is `A/B` in µs, rounded to nearest integer. Columns pair one then
two workers. E = external, S = `block_on(serve)`, T = spawned task.

| Host/mode | Present 1 | Present 2 | Moving 1 | Moving 2 | Tokio 1 | Tokio 2 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 E CPU | 84/78 | 85/86 | 82/85 | 90/91 | 64/66 | 94/95 |
| 1 E p99 | 212/213 | 215/205 | 198/215 | 212/232 | 211/215 | 217/211 |
| 1 S CPU | 97/95 | 105/103 | 92/89 | 135/133 | 72/72 | 91/89 |
| 1 S p99 | 208/202 | 216/194 | 204/209 | 229/220 | 220/208 | 234/223 |
| 1 T CPU | 87/87 | 104/105 | 81/82 | 107/105 | 59/61 | 60/64 |
| 1 T p99 | 196/213 | 213/214 | 201/212 | 210/218 | 223/223 | 207/220 |
| 2 E CPU | 84/81 | 90/83 | 83/81 | 93/94 | 70/70 | 92/95 |
| 2 E p99 | 192/187 | 195/195 | 196/200 | 209/206 | 197/203 | 205/212 |
| 2 S CPU | 100/100 | 104/103 | 94/93 | 132/134 | 73/75 | 94/91 |
| 2 S p99 | 197/193 | 198/196 | 201/205 | 224/232 | 199/199 | 224/219 |
| 2 T CPU | 86/90 | 106/106 | 83/83 | 110/114 | 63/66 | 62/65 |
| 2 T p99 | 210/204 | 210/203 | 200/196 | 204/206 | 204/199 | 200/203 |
| 3 E CPU | 83/87 | 90/89 | 82/77 | 94/98 | 74/70 | 98/96 |
| 3 E p99 | 217/200 | 221/215 | 213/212 | 235/219 | 229/226 | 235/228 |
| 3 S CPU | 95/99 | 102/103 | 92/91 | 133/137 | 77/75 | 88/88 |
| 3 S p99 | 205/212 | 206/213 | 224/216 | 221/228 | 219/215 | 249/234 |
| 3 T CPU | 87/84 | 109/105 | 84/86 | 109/119 | 64/61 | 66/66 |
| 3 T p99 | 227/215 | 227/223 | 209/213 | 226/228 | 217/221 | 236/219 |
