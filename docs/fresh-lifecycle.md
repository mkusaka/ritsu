# What wakes the second worker on a fresh connection?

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

The [replay](../perf/fresh_lifecycle.py) uses the actual public H1 function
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

The earlier [ARM64 totals](stage2-attribution.md#fresh-connections-on-arm64)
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
trial](fresh-spawn-trial.md) did not remove this source of work.

**Single intervention:** only for adopted moving TCP streams, set nonblocking
mode immediately, keep the shared-descriptor flag, and take the existing
unregistered path through `Io::attempt`. Leave `Async::new`, UDP, listeners,
Unix sockets and the present implementation eager. A real miss still needs
registration and attendance before suspension. The [schedule test](../crates/ritsu-core-proto/tests/fresh_spawn_schedule.rs)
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
- For x86-64 repeat the [identity controls](fresh-spawn-trial.md#criteria-before-timing)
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
