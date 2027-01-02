# ARM64 burst CPU with two work-sharing runtimes

## Before measuring

At `8e048a96` the question is **why the shared candidate costs more than
Tokio**, not whether stealing beats fixed assignment. Five 64-byte echoes
per millisecond, round-robin over 64 TCP connections on loopback. The
[clock sweep](help-cost.md) found 1.049× Tokio even without periodic help.
The [placement experiment](task-core-sticky.md) and the [earlier count
run](https://github.com/mkusaka/ritsu/blob/0b61fab5/docs/task-core-arm-burst.md)
argue against charging every steal a migration, allocation or context switch.
This revision already reuses the haul. No timer, limit or default change.

### Follow one reply

Read the [server](../perf/baseline/src/bin/server.rs), [worker](../crates/ritsu-core-proto/src/runtime.rs),
[duty](../crates/ritsu-core-proto/src/duty.rs), [driver](../crates/ritsu-core-proto/src/driver.rs),
[readiness](../crates/ritsu-core-proto/src/readiness.rs) and [task](../crates/ritsu-core-proto/src/task.rs)
against the **baseline** lockfile's Tokio 1.55.0 (`5fb19a83`), Mio 1.2.6
and rustix 1.1.7. The table describes Linux release, two workers, shared
queue for events, no background work. Predictions are priors in **extra
cycles per reply** at the earlier ~35k cycles, not measurements or additive
bounds. A line shared by writers is a candidate for traffic, not evidence
of a transfer.

| Step | Shared candidate | Tokio 1.55.0 | Prediction and what the difference buys |
| --- | --- | --- | --- |
| Idle | After empty local pop and offer search, enter lookout gate, publish asleep bit, recheck own queue and advertised peers. One worker claims the role; another can sleep privately. | After local/global miss and steal attempt, join locked sleeper stack. Last searcher checks for work again. Try-lock driver or sleep privately. | +100–350 for gate, queue rechecks and role. Rechecks close the publication race. |
| First packet | Kernel wakes one event waiter. Edge-triggered shared epoll, rustix `epoll_pwait` for ordinary waits here, capacity 128. Busy look after 64 turns or 50 µs if role free. | Same single driver, Mio `epoll_wait` (Linux ARM64 `epoll_pwait`), capacity 1,024. Also try a zero-time driver turn every 61 ticks. | Capacity ~0: only five requests. Extra zero polls could cost tens of cycles; frequent looks bound service behind short polls. |
| Resolve edge | Release role before callbacks. Drain batch under sources mutex, validate slab slot and generation. Per-side SC u32 CAS updates edge and READY/WAITING, lock waiter table when needed, detach wakers before calls. | Token points to `ScheduledIo`, registration lifetime protected by deferred release. Packed readiness/tick AcqRel update, Acquire reads. Lock waiter list, wake after unlocking, driver still held. | +100–400 for lookup, second word and line ownership. Stale-event rejection, both directions and multiple waiters. |
| Notify task | Wake consumes Arc; SC OR QUEUED, only first idle wake enqueues. Current worker locks movable FIFO, writes relaxed length hints on unlock. At length two, publish spare and call immediately. | AcqRel CAS on state including refs. Worker puts non-yield wake in private LIFO slot, displaced task goes to FIFO. While parker is out, delay peer notification until batch end, then check for >1. Eager driver handoff off. | +300–700 if the thief arrives while the owner is still writing the queue. Immediate help even if the next callback blocks; no private slot across callbacks. |
| Search and recruit | SC offered bitmap, SC searching and asleep masks. Do not call if a searcher is observed; mark target before claiming lowest sleeper. Independent empty workers can scan offers; no half-pool cap. | SC packed idle counters including `fetch_add(0)` before notifying. Wake most recent sleeper when none searching. Admit steal scans below half the pool (one here; test and increment separate); random first victim. Last searcher leaving can notify. | ±100 at two workers. Bitmap avoids scanning empty queues; count denied scans separately. |
| Unpark | Per-worker SC token CAS/swap, route using seat. Private mutex/condvar (Linux futex wait/wake); event waiter gets `write` to eventfd. Early token need not ring. | SC parker CAS/swap, same condvar handshake or Mio eventfd `write` for the driver. Driver itself returns on readiness, not a second unpark. | ±150 if both actually wake one peer per burst. A notification, syscall and scheduled thread are different counts. |
| Steal and poll | Oldest ceil(remaining/2), cap 32; victim mutex, reusable vector, destination mutex, pop again. Withdraw last offer under lock. No global injection queue; outside tasks distributed round-robin. | FIFO ring of 256, half spills on overflow. Acquire head/tail, Release publish, AcqRel/Acquire head CAS. Take ceil(visible/2), at most 128, run one directly. Slot not stealable. Global first initially every 61 ticks, then 200 µs / smoothed poll cost clamped to 2–127; also on local miss. | +100–400 for lock and publication traffic despite similar totals stolen. Locked queue also accepts remote pushes. Global interval ~0 with persistent tasks. |
| Task storage | Arc counts plus Rust-layout header (home Arc, slot u32, pinned/seated bits, optional limit), separate u32 rights, stage and join waker. Fat runnable. Box future/output above 2 KiB. | 128-byte aligned C-layout cell on ARM64: state/ref word, injection link, vtable, owner ID and scheduling metadata; scheduler, ID, stage, then cold links/join waker. Thin notification. Large release future boxed above 16 KiB. | +50–300 if ref and poll words move separately. Independent accounting and no custom Arc. Both allocate task and frame at connection setup, not per reply. |
| Run | SC load and weak CAS for Begin, Arc clone for context waker, SC AND clears RUNNING on Pending. Fresh cooperative budget 64. | Acquire state load and AcqRel/Acquire transitions, borrowed raw waker. Up to three consecutive LIFO follow-ons share budget 128. | +50–200 for references, ~0 for budget on this echo. Neither interrupts a blocking poll. |
| Socket loop | Read full frame, set byte zero, write, try read again; WouldBlock clears same edge, install cloned waker with readiness recheck. | Same application loop and TCP_NODELAY, clear matching readiness tick on WouldBlock, register and recheck. | ~0 call delta if both do two receives and one send. Different placement can still change kernel cost. |
| Back to sleep | Offer work behind a poll, search and re-arm. Separate adaptive lookout, worker patrol including overdue post-nap checks. | No equivalent regular blocked-poll rescue. | +400–1,000 for observation and induced work. Off cannot keep 3 ms held help. |
| Lifetime and written lines | Both workers can write queue mutex/data, hints, offered line, sleep/search marks, seat token, private bell, gate and per-connection readiness, Arc counts, stage and frame. Workers, seats, bells and offer storage separately 128-aligned. | Both can write ring head/data, idle counts and sleeper lock, parker, readiness and task state; cell and `ScheduledIo` aligned to 128. | No steady task allocation/free predicted. Last Arc (relaxed increments, Release decrement and final Acquire) or Tokio ref drop (AcqRel) can free on a different worker; the fixture exits without timing shutdown. |

[Tokio source](https://github.com/tokio-rs/tokio/tree/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime):
`scheduler/multi_thread/{worker,idle,park,queue,stats}`, `task/{core,state,harness}`,
`io/{driver,scheduled_io}`. The read-only clone at `a5f315c9` says 1.55.1.
Its multi-thread scheduler, runtime task code and net sources compare equal;
it changes io_uring setup, registration-list pointer access, the separate
cached blocking parker and histogram code. Do not substitute it for the pin.
On LSE-capable ARM64, SC RMW and AcqRel RMW can both use acquire-release
LSE instructions; SC does not imply a full fence per update. Check CPU
`atomics` and disassembly for outlined helpers vs inline CAS/LDSET/LDCLR/LDADD.
Neither counts transfers or identifies a hot line.

### Four interventions and rejection rules

1. Replay [only the periodic override](../perf/help_cost.py) against its
   own native setting, not a different build. Expect 1–4% less CPU with
   regular looks off, not parity. Keep the unmodified candidate too.
2. Favourite: the early bell exposes the FIFO to a thief mid-delivery.
   In a disposable echo-only build keep offers, claims and token changes,
   delay only the physical ring to the end of delivery. Predict ≥1% saving,
   fewer contended locks and ≥250 fewer user cycles. Try to refute it:
   require recorded deferrals, compare against same-binary noise and check
   for fewer steals or wakes instead. A foreign callback could block before
   a ring, so this control cannot ship, even if the echo runs cleanly.
3. Align only readiness to 128 like Tokio. Predict 0–1% saving, fewer L1D
   refills if neighbours matter. This costs memory; it cannot prevent true
   sharing of a connection.
4. Compile only the candidate crate with `+lse` on capable hosts. Predict
   0–1% saving and fewer user instructions, not a change in ordering. Test
   whether this instead explains ≥1%; do not assume every CPU has LSE.

Use five free ARM64 jobs, Rust 1.101.0, two physical server CPUs disjoint
from the client. Five rotated rounds with each timing arm twice, reversed
second pass, 500 ms warmup then 10 s. Keep 50,000 replies and
`small_load_ok` (including launch p99 ≤100 µs and ≥75% close sends).
Use ≥4 complete common rounds per host and ≥3 hosts; otherwise label partial.
Average duplicate medians per host, pair there and report median and range
across hosts. Call a saving resolved only if positive on every qualified host,
larger at the median than the median absolute duplicate spread of both arms
and supported by the mechanism check. Missing a size prediction is not an
adoption rule. Report isolated effects, not their sum or a transfer count.
A repair needs the existing echo limits against **both** controls, no lost
wake and held p99 ≤3 ms, plus the cross-architecture pilot. These controls
cannot qualify a replacement.

Reproduce with `gh workflow run prototype.yml --ref exp/tokio-burst-gap -f
'groups=[]' -f checks=false -f replacement_pilot=tokio-gap`. The
[collector](../perf/tokio_gap.py) archives the pinned base and instruments
only a disposable copy of the locked Tokio crate. `--check` checks the
fixture builds without timing (not the Linux-only paths or LSE wrapper).
Keep both copies of each control. `time` uses window deltas in schedstat ns,
process user/kernel ticks and summed per-thread context switches. Ticks
can alias with millisecond bursts. Use two separate runs per count tool:
500 ms warmup for instrumented `counters` snapshots, none for server-only
whole-process `perf stat` and `strace -f -c` (includes startup). Use only
fully scheduled PMU events. ARM PMUv3 raw 03/17 count L1D/L2D refills, not
cache-to-cache transfers. Check the absolute change in instructions before
attributing an effect to LSE. Never rank timings from count builds or traces.
A failed shape or count stays in the artifact, not the matched medians.

`r`/`t` counters 0–7 are epoll returns, zero-event returns, raw events,
admitted ordinary search passes, empty passes, stolen tasks, eventfd and
private worker rings. Slot 8 is Ritsu failed queue try-locks or Tokio denied
searches, 9 is deferred rings. Echo `empty` counts polls without reaching
`answer`, not the final WouldBlock of a productive poll. Wake counts are
rings requested after a parked token, not kernel wake successes. Counters
can perturb races. The first local fixture check rejected combining two
crates' distinct line types; snapshots now return plain integer arrays.
