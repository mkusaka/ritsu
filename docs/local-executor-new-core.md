# Let the caller wait for local I/O

**Keep the experiment in the prototype.** A registered socket can now move while the first caller is idle. The caller drives its FIFO, borrowed root, event queue and deadlines without a worker thread. A blocked poll can still delay work that has not moved, and the no-regression gate is open.

## Who waits today (paths under `crates/`, ee8c8aa9)

* `ritsu/src/executor.rs:83–147,444–460,625–631`: `LocalExecutor::new()` sleeps on a condition variable. Sockets use the process reactor (`io/worker.rs:135,412`), timers a clock thread (`io/time.rs:46,196–234`). Helper wait + caller park/signal means two logical crossings, not necessarily two OS switches. `spawn_local` queues here (491); no `LocalSpawner` type or free `block_on` in this crate.
* `Runtime::block_on` on a plain thread builds a local executor with the configured driver (`runtime.rs:965–972`). With `Worker`, the caller itself waits, as in an explicitly configured local executor (`io/worker.rs:279–344`): typically one epoll/kevent wait, zero crossings, excluding registration, alarm programming and I/O. The reactor still checks for stalled owners and can serve them (31–34,135–189). `tick` alone has no such driver.
* `ritsu-core-proto/src/runtime.rs:347,1751–1787`: free `block_on` parks on a signal. With no worker or outside runtime, `nearest()` fails; no socket driver, and `source.rs:466` expects one for sleep.

## One seat, no peers

* Split `driver.rs:159–273` into queue, registrations, `Timers(1)` and delivery versus worker policy. `duty.rs:175–204,382–402` publishes sleep, rechecks work, claims the sole queue role or uses a private bell, consumes the token and releases the role before delivery. With one owner the role is fixed. No stealing, offers, handovers, watcher, lookout or periodic idle wake. Keep `Scratch` local (macOS events aren't Send). Allocate on first need: one kqueue or epoll + eventfd + timerfd, not also a worker bell.
* Publish Parked under the existing ready lock after checking root and FIFO. Foreign publishers enqueue first, then interrupt that queue (sticky EVFILT_USER/eventfd); an earlier foreign deadline must also interrupt or rearm. Wait until the first deadline, mark running before calling wakers outside locks. Check events nonblocking on entry and periodically during busy turns. Between runs leave work queued, not a sleeping seat owed a ring.
* Stack I/O contexts separately from spawn context, restoring on unwind. Each executor or plain `block_on`, even nested on a runtime worker, waits independently of suspended outer loops. Joining work on the blocked sole worker can still deadlock. Windows keeps async-io socket wakes and `sys/plain.rs:35–63` for notification and deadlines.
* Bind on **poll**. When owners differ, even if both live, move timers and promote shared sockets once to a lazy process fallback. Use it also for foreign polls without a driving loop. Subscribe before retry, invalidate old keys and wake both sides. On drop/thread exit close the driver, wake and allow rebinding. A blocked owner delays unpromoted registrations, including foreign wakers. A 20 ms service guarantee there requires help.

## Step 4 experiment: contract and gates

At `c56d5aad`, `local_driver` failed twice with the first queue deliberately unserviced (one occupied worker, watch off). Cancelling removes a ticket, not `Io.place`. `attempt` can subscribe there before it checks for closure; a live but idle driver never delivers the edge. The old closed-driver path alone cannot repair it.

* A borrowed root and local FIFO run on their caller. Only the owner polls or destroys local jobs. Wait in the caller's queue, check it periodically under load, publish before ringing and recheck work before sleep. Restore nested contexts even on unwind. Progress assumes returning polls and wakers, not a 20 ms rescue of blocked user code.
* Keep the original registration. Before sleeping elsewhere use one independent, lazily serviced registration per source, also for foreign executors. Like the process reactor in `ritsu/src/io/worker.rs` at `c56d5aad`, this needs no cooperation from the old loop. A new watch observes existing readiness; a ticket belongs to exactly one readiness table. Keep both keys valid until removal; never reuse a generation. Closing wakes both sides of that driver. Rehome a moved timer at its original deadline.
* Reject stealing the registration (strands a split peer), reopening on every poll (extra kernel calls), and sending every local wait to a helper (two crossings in the trial). A root that never uses I/O should not open a queue.
* Before adoption compare paired release builds on stable Linux, same host, against present default and Worker separately. Per operation for one-byte TCP echo and 1 ms sleep, report process calls and retired instructions, subtract matching zero-work startup, median of five pairs of 1,000; reject any increase against the corresponding control. Count immediate root, spawn/join and foreign waits separately. Missing counters, failed assertions, inconsistent runs or noisy differences are inconclusive. Counts are screens, not speed evidence: also require no slower operation in paired CI timings including cold start and moves. No switch on incomplete evidence.

### What ran

`ritsu_core_proto::runtime::LocalExecutor` drives `run_until`, `spawn_local` and `tick`. Free `block_on` on a plain thread uses it. `Runtime::block_on` retains pool service. A caller reuses single-seat driver initialization but starts no worker, has no private bell and waits without duty arbitration. It looks on entry and every 64 busy turns. The driver context stacks independently of spawn context. A foreign poll without a driver starts a process-lifetime helper on demand. The same helper owns secondary watches, so even a third caller needs no further registration. The first watch stays live; the helper does not drain it. Dropping the source removes both, including when the first driver is live. Timer moves cancel the old alarm before rearming.

On macOS arm64, stable 1.101.0, `cargo +stable test --locked -p ritsu-core-proto --test local_driver --test local_driver_loom --test net --test sockets` passes. The live idle and closed cases use two actual callers; the original reproducer freezes a pool queue. Loom exercises production readiness tables with modeled delivery, cancellation, peer close and first-driver shutdown, plus a model of park versus publish. It rejects waiting on the idle queue and cancelling the same ticket number in the wrong table. These are not proofs: the models do not run the caller loop, kernel or helper. They assume fresh watches observe existing readiness and notifications stick. Shutdown assumes eventual completion of an in-flight enqueue. No guarantee for a blocking waker on the helper, no general blocked-owner rescue, no Linux or Windows result here.

### Linux count job

On a Linux CI runner with stable 1.101.0, `strace` and Valgrind, run `python3 perf/local_driver.py`. With access to hardware counters and `perf`, run `python3 perf/local_driver.py --retired` for the instruction gate. Default Callgrind counts are a user-space proxy only, not retired instructions. Neither tracing run measures latency. The script builds just `local_driver_counts` in release, runs the ignored `sample` in fresh processes, alternates arm order and prints medians and all five differences per operation. The TCP peer runs outside the measured process. The Worker arm asserts that it did not fall back. The foreign arm uses the present default executor with prototype I/O, so compare it to default, not Worker. The ordinary test checks the four fixtures without taking counts. Linux counter results and separate untraced timings are still required.

## Throwaway trial (Apple Silicon, release)

Real `LocalExecutor`, one borrowed root. One-byte loopback echo with an external peer, then separately 1 ms sleeps. Median of three processes × 1,000 operations, subtract one zero-operation process. Per operation: **Unix + Mach calls / context switches / thousands of instructions** (`task_info`, `proc_pid_rusage`), then **foreign root wakes per 1,000**. Counts include kernel work and noise, not latency.

| Waiter | TCP | Sleep |
| --- | ---: | ---: |
| Present default | 7.92 / 3.15 / 77.0 · 999 | 5.00 / 3.05 / 51.0 · 1000 |
| Present Worker | 6.01 / 2.01 / 58.9 · 0 | 1.13 / 1.16 / 17.5 · 0 |
| New shared worker, watch off | 7.00 / 3.00 / 72.8 · 1000 | 4.99 / 3.06 / 50.5 · 1000 |
| New caller | 5.00 / 2.00 / 57.8 · 0 | 1.00 / 1.03 / 15.7 · 0 |

The 50-line hook bypassed duty and only drove idle waits. Moving an unused socket worked. After one cancelled pending read, the second executor timed out with the first idle; closing the first gave “the runtime has ended” (`source.rs:140,319`). Retest newer rebinding code. Budget hundreds of lines for context, driver split and migration, not 50. No new unsafe needed. Keep pool proofs unchanged; separately check park versus publish, cancellation, stale edges and close versus rebind, including split readers/writers. No proof, Linux/Windows counts, busy-loop test or no-regression verdict yet.
