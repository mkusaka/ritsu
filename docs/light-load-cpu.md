# CPU per isolated reply: test the delivery path

Keep present Ritsu. **The evidence does not establish a residual of six or
seven percentage points.** In [the archive](../perf/task-core-shards.csv),
run 52438932340, x64 `single-5000-64`, the three host CPU/reply ratios
against present were 1.24872, 1.22511 and 1.28794 (five pairs each); the
median was 1.31640 against Tokio. The p99 comparisons failed the duplicate
gate. In 52470164738, removing lookout **and** delivery threads (`c576e947`)
gave 0.81660 of unchanged and 0.93753 of present at `single-5000` — **1,000**
connections, not 64. Even transferring that factor would give
1.24872 × 0.81660 ≈ 1.020, not 1.065. That product is not a measurement.
Removing recovery changes worker behavior too. First measure the same cell
on the current scheduler; its [rest policy](lookout-light-load.md) has changed.

## One Linux reply, by inspection at `852e4522`

[Server](../perf/baseline/src/bin/server.rs) lines 108–134, 172–199 and
280–321: plain echo, two workers, TCP_NODELAY, established connection,
one 64-byte frame in one read, writable socket, no next frame yet. Start
with one sleeping reader and end waiting for the next edge. Assume one
readable event alone, no interruption, assistance, contention, budget yield
or concurrent wake. These are **path counts**, not Linux averages or a
complete instruction count. Batching amortizes waits; partial frames, extra
edges, stale notifications and stalls can add turns. No accept, allocation
of a connection task or socket epoll_ctl per such reply.

Paths below are under `crates/ritsu/src` (R), `crates/ritsu-core-proto/src`
(P) and released [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/)
(T, relative to `src/runtime`), with [Mio 1.2.6](https://docs.rs/crate/mio/1.2.6/source/src/sys/unix/)
as locked in `perf/baseline/Cargo.lock`.

| Event per cycle | R: fixed owner | P: sharded, lazy role | T: multi-thread |
| --- | --- | --- | --- |
| Wait and edge | One owner epoll-family wait. Resume token before dispatch; table mutex and weak upgrade per event, notify readers. `io/worker.rs:279–359`, `io/linux.rs:232–295` | One shard wait under fetch mutex; one sources lock per nonempty batch, serial check, Arc clone, readiness word update and waiter lock. `driver.rs:78–114,179–209`, `readiness.rs:247–301` | One shared driver winner polls Mio epoll; other worker can remain on a condvar. Atomic readiness update and waiter mutex. `scheduler/multi_thread/park.rs:132–181`, `io/driver.rs:197`, `io/scheduled_io.rs:251`, Mio `selector/epoll.rs:46` |
| One task wake → one poll | Listener wakes Signal; state and ready queue mutexes, owner dequeues after park. `io/readiness.rs:49`, `executor.rs:69–104,139–150,184–225` | Publish batch, pop one, recheck empty: **3 pending lock acquisitions** for one callback. Wake, begin and pending use task word transitions; local queue push and pop each locked. `driver.rs:108–113,171–178`, `task/rights.rs:193,238`, `task/word.rs:43`, `runtime.rs:577–609,783–844` | Task notified/running/idle atomics, local LIFO slot or run queue; peer notification reconsidered after park. `task/state.rs:117,151,215`, `scheduler/multi_thread/worker.rs:891–943,1342–1406` |
| Data and next read | 1 receive, 1 send, **2** EAGAIN receives: subscribe after first miss, settle home and retry before awaiting. `io.rs:211,594`, `io/readiness.rs:91–116,176–206` | 1 receive, 1 send, **1** EAGAIN receive. Full read does not clear readiness; clear on miss, install sole waiter under lock with word recheck. `split.rs:45–56,118–146`, `source.rs:326–378`, `readiness.rs:318–339,372–397` | 1 receive, 1 send, **1** EAGAIN receive, clear matching readiness and register reader. `io/registration.rs:133–192`, `io/scheduled_io.rs:318` |
| Placement and next sleep | `spawn_on` rotates connections, zero started-task moves. Ready lock, token prepare/resume and looks increment. `runtime.rs:799–821`, `io/parker.rs:23–42`, `io/worker.rs:234–244` | Registration rotates independently of spawn. Wake stays with fetching worker; zero steals required, not permanent affinity. Empty pop and locked sleep recheck, relaxed length stores on unlock, SC sleep mask OR/AND, offer/search checks. `driver.rs:230`, `runtime.rs:425–428,701–746,799–826`, `sleep.rs:26–40` | Zero moves required; another driver owner or steal can change worker. Search/park state and atomic parker, shared driver try-lock. `scheduler/multi_thread/worker.rs:1185–1240`, `park.rs:132–158,228` |
| Futex and eventfd | No mandatory futex or worker bell. Token notification after resume need not interrupt; disturbing resting shared watch can write once. `io/worker.rs:78,239`, `io/linux.rs:177–202` | No mandatory futex or local bell. A remote sleeper or spare-work call can cost one eventfd write; assisted delivery can notify condvar sleepers. `runtime.rs:655–678`, `sys/epoll.rs:136`, `driver/lookout.rs:66–111` | No mandatory futex or bell for local work. Unpark of a condvar sleeper may cause futex wake/wait; driver unpark can write eventfd. `scheduler/multi_thread/park.rs:277–307`, Mio `waker/eventfd.rs:44` |
| Clocks and extra waits | No application timer update. No timerfd programming absent deadlines. Active watch checks at 10 ms; extra nonblocking look after 255 turns or 50 µs. `io/worker.rs:27–32,135–163,312`, `io/linux.rs:251` | No application timer update. Empty first-deadline check under alarm mutex, atomic due scan, no shard timerfd set. Extra look at 64 turns or 50 µs. First out of rest exchanges flag and requests outer alarm; 400 µs samples can entail timerfd_settime and outer epoll return, not one each per reply. `timers.rs:153–172`, `sys/alarm.rs:22`, `sys/epoll.rs:112–149`, `runtime.rs:58–61,756`, `driver/lookout.rs:39–50,130–197` | No application timer update; time driver checks wheel and processes elapsed timers around park, timeout via driver, no per-reply timerfd. `time/mod.rs:205–257,292`, `io/driver.rs:177–199` |

Mutex acquisitions are not futex calls. Nor is a `write` trace alone proof
of an eventfd target. Count server syscalls by thread, including empty
waits and timer programming. The [old shared prototype](task-core-prototype.md)
reported 8 versus 6.2 calls for a lone request including a watcher futex
pair; do not assign that pair to this implementation. The [idle repeat](task-core-idle.md#what-the-order-costs)
found +2.1% sleeps but no host above its syscall limit. Preserve wake order.

## Ranked tests, fixed before changing code

Predictions are fractions of current prototype CPU/reply at `single-5000-64`,
not additive estimates. A gated null rejects a **material** effect, not all cost.

1. **Outer alarm and wake cycles (5–15%).** The old screen counted 0.485
   x64 returns/reply at 5k singles. Use the already implemented rest-only
   comparison `745f55d2` → `544164f4` in the [scheduler protocol](lookout-light-load.md),
   not another no-helper arm. Flat returns or replacement by costly re-arms
   without >3% savings refute the proposed benefit. Compare timerfd calls,
   sleeps and worker versus auxiliary CPU, not re-arm counts alone.
2. **Callback queue traffic (likely 0–2%, possibly >3% if contended).**
   Skip only the final empty pop after observing the last entry under lock.
   This removes one of three pending acquisitions on the isolated path;
   bursts save at most one per drained batch. Keep publication, fetch gate,
   re-arm before callbacks and helper access to every remaining waker.
   This is the one new arm. A ratio ≥0.97 rejects a material saving; a gain
   accompanied by a change of >3% in sleeps or lookout returns per reply
   does not isolate lock cost. `locks` counts worker locks, not pending.
3. **Empty scheduler passes (0–2%).** Each unsuccessful pop and final
   recheck also republishes length hints. If profiles implicate `Locked::drop`,
   test suppressing unchanged hint stores only, retaining both locked checks.
   Flat store traffic or CPU ratio ≥0.97 rejects a material saving. Defer:
   no store attribution yet, and the [prior ablations](task-core-shards-experiment.md#what-costs-cpu)
   already found 1.001 for no ordinary steals and 1.010 for local-first at
   x64 5k singles, with only 0.00016 moves/reply in the screen. Neither
   changing search order nor weakening sleep synchronization is justified.

## Dispatch and decision

On the measurement tip, use `prototype.yml`: `groups=["lookout"]`,
`runtimes=ritsu,tokio,proto-lazy+544164f4,proto-lazy+544164f4@h32,proto-lazy`,
`only=.*`, `workers=2`, `rounds=5`, `hosts=[1,2,3]`, `window=10000`,
`checks=true`, `runner=ubuntu-24.04`, then `ubuntu-24.04-arm`. The default
haul is 32. `perf/baseline.py:94–111` builds archived controls from the
same server source. No new benchmark switch. Use the eleven cells, stable
1.101.0, separate counter windows and all validity, duplicate, better-reference,
latency, throughput and rescue gates of the [fixed protocol](lookout-light-load.md#protocol).
For this arm replace only the mechanism test: require CPU ratio <0.97 to
unchanged in the primary cell on **both** architectures, with sleeps and
outer returns within 3% (both zero also matches). Report the other cells
as guardrails, not alternate primaries. At least three valid paired rounds
per host, median paired ratio per host then median of three hosts; duplicate
outside 0.97–1.03 on any host or missing data means inconclusive. Never
accept worse p99 against unchanged, lone-child help p99 >1 ms or blocked
socket/timer callback maxima >20 ms. Keep both references and raw rounds.

Separately use `dissect.yml`: `group=threads`, `only=single-5000-64|single-5000|even-paced`,
`runtimes=ritsu,tokio,proto-lazy+544164f4,proto-lazy`, `workers=2`,
`rounds=3`, `hosts=[1,2,3]`, same runners in order. `threads` samples the
middle quarter and divides by replies/4; reject missing traces and treat
rates as estimates. Thread ranks are by CPU, not identities. Use `group=profile`
with `rounds=6` and otherwise identical inputs for symbol attribution.
Neither traced CPU nor local test durations enter a timing verdict.
