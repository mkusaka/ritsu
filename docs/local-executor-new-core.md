# Let the caller wait for local I/O

**Use one private event queue per running local executor, not a one-thread pool.** Keep the local FIFO, borrowing root, budget and owner-only destruction. Share the new driver's event and timer code, not its scheduler. **Do not switch yet:** moving a registered socket failed in the trial, and without help a blocked poll can delay someone else's wake indefinitely.

## Who waits today (paths under `crates/`, ee8c8aa9)

* `ritsu/src/executor.rs:83–147,444–460,625–631`: `LocalExecutor::new()` sleeps on a condition variable. Sockets use the process reactor (`io/worker.rs:135,412`), timers a clock thread (`io/time.rs:46,196–234`). Helper wait + caller park/signal means two logical crossings, not necessarily two OS switches. `spawn_local` queues here (491); no `LocalSpawner` type or free `block_on` in this crate.
* `Runtime::block_on` on a plain thread builds a local executor with the configured driver (`runtime.rs:965–972`). With `Worker`, the caller itself waits, as in an explicitly configured local executor (`io/worker.rs:279–344`): typically one epoll/kevent wait, zero crossings, excluding registration, alarm programming and I/O. The reactor still checks for stalled owners and can serve them (31–34,135–189). `tick` alone has no such driver.
* `ritsu-core-proto/src/runtime.rs:347,1751–1787`: free `block_on` parks on a signal. With no worker or outside runtime, `nearest()` fails; no socket driver, and `source.rs:466` expects one for sleep.

## One seat, no peers

* Split `driver.rs:159–273` into queue, registrations, `Timers(1)` and delivery versus worker policy. `duty.rs:175–204,382–402` publishes sleep, rechecks work, claims the sole queue role or uses a private bell, consumes the token and releases the role before delivery. With one owner the role is fixed. No stealing, offers, handovers, watcher, lookout or periodic idle wake. Keep `Scratch` local (macOS events aren't Send). Allocate on first need: one kqueue or epoll + eventfd + timerfd, not also a worker bell.
* Publish Parked under the existing ready lock after checking root and FIFO. Foreign publishers enqueue first, then interrupt that queue (sticky EVFILT_USER/eventfd); an earlier foreign deadline must also interrupt or rearm. Wait until the first deadline, mark running before calling wakers outside locks. Check events nonblocking on entry and periodically during busy turns. Between runs leave work queued, not a sleeping seat owed a ring.
* Stack I/O contexts separately from spawn context, restoring on unwind. Each executor or plain `block_on`, even nested on a runtime worker, waits independently of suspended outer loops. Joining work on the blocked sole worker can still deadlock. Windows keeps async-io socket wakes and `sys/plain.rs:35–63` for notification and deadlines.
* Bind on **poll**. When owners differ, even if both live, move timers and promote shared sockets once to a lazy process fallback. Use it also for foreign polls without a driving loop. Subscribe before retry, invalidate old keys and wake both sides. On drop/thread exit close the driver, wake and allow rebinding. A blocked owner delays unpromoted registrations, including foreign wakers. A 20 ms service guarantee there requires help.

## Throwaway trial (Apple Silicon, release)

Real `LocalExecutor`, one borrowed root. One-byte loopback echo with an external peer, then separately 1 ms sleeps. Median of three processes × 1,000 operations, subtract one zero-operation process. Per operation: **Unix + Mach calls / context switches / thousands of instructions** (`task_info`, `proc_pid_rusage`), then **foreign root wakes per 1,000**. Counts include kernel work and noise, not latency.

| Waiter | TCP | Sleep |
| --- | ---: | ---: |
| Present default | 7.92 / 3.15 / 77.0 · 999 | 5.00 / 3.05 / 51.0 · 1000 |
| Present Worker | 6.01 / 2.01 / 58.9 · 0 | 1.13 / 1.16 / 17.5 · 0 |
| New shared worker, watch off | 7.00 / 3.00 / 72.8 · 1000 | 4.99 / 3.06 / 50.5 · 1000 |
| New caller | 5.00 / 2.00 / 57.8 · 0 | 1.00 / 1.03 / 15.7 · 0 |

The 50-line hook bypassed duty and only drove idle waits. Moving an unused socket worked. After one cancelled pending read, the second executor timed out with the first idle; closing the first gave “the runtime has ended” (`source.rs:140,319`). Retest newer rebinding code. Budget hundreds of lines for context, driver split and migration, not 50. No new unsafe needed. Keep pool proofs unchanged; separately check park versus publish, cancellation, stale edges and close versus rebind, including split readers/writers. No proof, Linux/Windows counts, busy-loop test or no-regression verdict yet.
