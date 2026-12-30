# Let the caller wait for local I/O

**The prototype now waits on the calling thread.** A moved socket no longer depends on its former executor. This is not a switch of `ritsu`: a blocked poll can still delay a private event until that poll returns or another owner takes over the socket.

## Prototype and limits (2026-12-30)

`ritsu_core_proto::LocalExecutor` uses the present FIFO through an `internals` poller hook, including its signal retirement, result recycler, panic propagation, probing and scoped budget. It does not start a runtime. First use creates the driver's queue, slab and one timer store, without worker bells. The caller owns scratch, waits when empty and, once a queue exists, looks after 32 busy turns or 50 µs, whichever comes first. The elapsed check runs between turns and cannot interrupt a poll. An empty check and publication of Parked share the ready lock. Remote publishers enqueue before ringing the sticky interrupt outside the lock. During delivery the owner is already out of the kernel and rechecks the queue, so its own wakes need no interrupt. The driver closes after local jobs are retired. Nested owners restore the previous I/O context on unwind; standalone tick and nested `block_on` do not borrow a suspended loop.

On a private queue only the owner installs watches, before publishing the place. A losing first installer deletes its own watch. At the first **wait** elsewhere, serialize promotion in the former driver's moves table. Add the same readiness to the process queue before invalidating and deleting the private key, even for a descriptor without aliases. Existing read and write tickets therefore keep their numbers and cancellation still reaches the right table. The fresh watch reports existing readiness; the subscription gate retries an intervening edge. `ritsu/src/io/worker.rs` at `e7844100` instead follows a task once before settling; its default already uses a process queue. Immediate promotion avoids a second idle owner stranding the first owner's other waiters. Old driver storage can remain reachable through a moved socket until it is dropped.

The process queue starts one thread on demand for foreign polls and promotions, not one per executor. A sleep leaving a private owner withdraws and registers at its original absolute deadline. Foreign additions that advance the first alarm ring the process queue. As elsewhere, assume successful queue setup, kernel delivery, advancing time and returning callbacks. There is no watchdog for a stuck private poll or a waker blocking the process thread. A poll from another library inside an active local poll cannot be distinguished by thread context alone. No bound on service time follows.

### Space per source

On stable 1.101.0 with the default features, `4c0f1d2d` grew `Io<TcpStream>` from 40 to 56 bytes and `Sleep` from 56 to 64 (the earlier layout held one pointer instead of a tagged owner). The driver now carries its own kind. A worker runtime allocates its driver once in an `Arc`; a socket or alarm keeps that driver alive without keeping the worker queues. `Sleep` is back to 56 bytes. `Io` is 40, including a separate promotion byte beside the sharing flag. With the standard mutex, readiness takes 56 bytes on Linux and 64 on macOS. A compact mutex saved 8 bytes on macOS but added a dependency and changed the unwind boundary, so we kept the standard mutex on both systems. The [size test](../crates/ritsu-core-proto/tests/readiness.rs) checks 96 bytes on Linux and 104 on macOS, not allocator overhead or throughput.

A chain has zero or more closed worker places and at most one local place: only workers move on close and promotion ends at the permanent queue. The relaxed promotion store follows insertion under the moves lock. A stale false retries under that lock; true needs no map data to wait on the same readiness. Exclusive teardown sees completed stores. The [first key rule](../crates/ritsu-core-proto/src/source/key.rs) keeps a preceding worker key eligible for removal even when a later local key was promoted. Verus checks the rule given its two inputs, not the chain, atomics or map. `promotion_after_shutdown_still_unregisters_the_worker_key` exercises that chain through `into_inner`.

### Counts against `LocalExecutor::new()`

Criterion: no increase in any column for a warmed ready spawn and join, one 1 ms sleep or one pending one-byte Unix stream read. Write the byte on the same thread **after** Pending. Exclude construction, first registration, migration, contention and spurious wakes. Official stable 1.101.0, macOS arm64, debug builds. Numbers are present → prototype, not speed.

| Operation | Unix + Mach calls per operation | Instrumented mutex acquisitions | Owner allocations per operation |
| --- | ---: | ---: | ---: |
| Spawn and join | 0 → 0 | 9 → 9 | 1 → 1 |
| Timer | 5.00 → 1 | 11 → 9 | 0 → 0 |
| Socket | 7.00 → 4 | 12 → 9 | 0 → 0 |

`cargo +stable test --locked -p ritsu-core-proto --test task_cost local_wait_costs -- --nocapture` compares the thread-local allocator after four warmups, 32 operations per arm. For calls, repeat that workload in a standalone process per arm, 16 warmups, then difference `task_info(mach_task_self(), TASK_EVENTS_INFO)` fields `syscalls_unix + syscalls_mach` over 512 operations and subtract the empty loop (1). Three pairs, alternating order, net totals: spawn 0 throughout; timers 2521, 2560, 2558 versus 512 each; socket 3519, 3582, 3585 versus 2048 each. Table uses medians. Process counters include helpers and noise; the allocator counts only the caller.

A separate build counted successful acquisitions with relaxed atomic increments at ready, signal, clock, lookup and waiter locks and condition-variable returns. Three pairs of 512 gave 4608, 5632 and 6144 acquisitions on the present paths versus 4608 each on the prototype. Median process call counts repeated at 0/5/7 versus 0/1/4. Spawn has six ready locks (enqueue, root publication, first dispatch, step, result wake, final dispatch) and three signal locks (begin, ready, retirement). A pending root also has six ready acquisitions including the empty step, park and reacquisition. The new timer adds insert, fire and final cancellation; the old clock adds enrollment, withdrawal and three worker reacquisitions (idle wait, timed wait and after wake). The new read adds subscribe, source lookup and detach. The old read adds subscription, two listener polls, lookup and notification of both the borrowed and owned queues. No allocation claim for cold setup or a promoted socket. Linux alarm programming, Windows fallback, throughput and tail latency need independent checks.

### Evidence and remaining cases

Run `cargo +stable test --locked -p ritsu-core-proto --test local_executor --test local_park --test local_compat --test local_initialization --test local_io --test local_tasks --test local_transfer --test threads --test process --test signal --test shutdown_compat --test socket_builder` and `cargo +stable test --locked -p ritsu-core-proto --lib executor:: -- --nocapture`. On a fresh thread `plain_thread_drives_both_waits_without_a_runtime` checks that `runtime::nearest()` fails before and after both waits, sees the private source and timer registrations, and checks the caller identity and release of both registrations. Before promotion, idle and busy missed the wake and dropped passed. Now all three pass; a separate test counts 1 then 0 private sources with another live reader. Loom models the empty check, publication, look and blocking wait with a linearizable sticky token. It does not verify the driver, kernel, migration or callbacks. The production readiness and timer proofs do not extend to this composition.

The local compatibility modules substitute only the executor, not every adapter or remote runtime. `threads`, `process`, `signal`, `shutdown_compat` and `socket_builder` use the shared shim. Additional one-off test targets used the same `extern crate self as ritsu` substitution as `local_compat`, one file per binary for isolation: builder, clock_shutdown, diagnostics, diagnostics_hooks, driver_shutdown, join_set, native_sync, runtime, shared_classes, shutdown, sockets, spawn, stealing, worker_cleanup and blocking_shared. Enable diagnostics; keep subprocess test names at crate root for native_sync and blocking_shared. The latter's ignored child ran through its parent. Remaining files under `ritsu/tests`:

- `driver_timer_thread.rs`, `driver_timers.rs`, `io_driver.rs`, `io_driver_shutdown.rs` and `test_clock.rs` select the old driver with `with_io_driver` or inspect `polls_io`. Separate portable cases from explicit driver controls. The policy test in `time.rs` uses the external test-clock driver.
- `task_properties.rs` requires the property generator absent from the prototype dev dependencies; `join_set_properties.rs` also imports `verus_memory` directly. Run these in the replacement crate with its existing dev dependencies.
- `descriptor.rs` and `cases/uring.rs` require Linux (the latter also the ring feature and kernel); `sockets.rs` ignores `io_path::small_replies` by default because it needs 514 descriptors. Run the controls on an equipped host.

## Original proposal and trial

### Who waited at ee8c8aa9 (paths under `crates/`)

* `ritsu/src/executor.rs:83–147,444–460,625–631`: `LocalExecutor::new()` sleeps on a condition variable. Sockets use the process reactor (`io/worker.rs:135,412`), timers a clock thread (`io/time.rs:46,196–234`). Helper wait + caller park/signal means two logical crossings, not necessarily two OS switches. `spawn_local` queues here (491); no `LocalSpawner` type or free `block_on` in this crate.
* `Runtime::block_on` on a plain thread builds a local executor with the configured driver (`runtime.rs:965–972`). With `Worker`, the caller itself waits, as in an explicitly configured local executor (`io/worker.rs:279–344`): typically one epoll/kevent wait, zero crossings, excluding registration, alarm programming and I/O. The reactor still checks for stalled owners and can serve them (31–34,135–189). `tick` alone has no such driver.
* `ritsu-core-proto/src/runtime.rs:347,1751–1787`: free `block_on` parks on a signal. With no worker or outside runtime, `nearest()` fails; no socket driver, and `source.rs:466` expects one for sleep.

### One seat, no peers

* Split `driver.rs:159–273` into queue, registrations, `Timers(1)` and delivery versus worker policy. `duty.rs:175–204,382–402` publishes sleep, rechecks work, claims the sole queue role or uses a private bell, consumes the token and releases the role before delivery. With one owner the role is fixed. No stealing, offers, handovers, watcher, lookout or periodic idle wake. Keep `Scratch` local (macOS events aren't Send). Allocate on first need: one kqueue or epoll + eventfd + timerfd, not also a worker bell.
* Publish Parked under the existing ready lock after checking root and FIFO. Foreign publishers enqueue first, then interrupt that queue (sticky EVFILT_USER/eventfd); an earlier foreign deadline must also interrupt or rearm. Wait until the first deadline, mark running before calling wakers outside locks. Check events nonblocking on entry and periodically during busy turns. Between runs leave work queued, not a sleeping seat owed a ring.
* Stack I/O contexts separately from spawn context, restoring on unwind. Each executor or plain `block_on`, even nested on a runtime worker, waits independently of suspended outer loops. Joining work on the blocked sole worker can still deadlock. Windows keeps async-io socket wakes and `sys/plain.rs:35–63` for notification and deadlines.
* Bind on **poll**. When owners differ, even if both live, move timers and promote shared sockets once to a lazy process fallback. Use it also for foreign polls without a driving loop. Subscribe before retry, invalidate old keys and wake both sides. On drop/thread exit close the driver, wake and allow rebinding. A blocked owner delays unpromoted registrations, including foreign wakers. A 20 ms service guarantee there requires help.

### Throwaway trial (Apple Silicon, release)

Real `LocalExecutor`, one borrowed root. One-byte loopback echo with an external peer, then separately 1 ms sleeps. Median of three processes × 1,000 operations, subtract one zero-operation process. Per operation: **Unix + Mach calls / context switches / thousands of instructions** (`task_info`, `proc_pid_rusage`), then **foreign root wakes per 1,000**. Counts include kernel work and noise, not latency.

| Waiter | TCP | Sleep |
| --- | ---: | ---: |
| Present default | 7.92 / 3.15 / 77.0 · 999 | 5.00 / 3.05 / 51.0 · 1000 |
| Present Worker | 6.01 / 2.01 / 58.9 · 0 | 1.13 / 1.16 / 17.5 · 0 |
| New shared worker, watch off | 7.00 / 3.00 / 72.8 · 1000 | 4.99 / 3.06 / 50.5 · 1000 |
| New caller | 5.00 / 2.00 / 57.8 · 0 | 1.00 / 1.03 / 15.7 · 0 |

The 50-line hook bypassed duty and only drove idle waits. Moving an unused socket worked. After one cancelled pending read, the second executor timed out with the first idle; closing the first gave “the runtime has ended” (`source.rs:140,319`). Retest newer rebinding code. Budget hundreds of lines for context, driver split and migration, not 50. No new unsafe needed. Keep pool proofs unchanged; separately check park versus publish, cancellation, stale edges and close versus rebind, including split readers/writers. No proof, Linux/Windows counts, busy-loop test or no-regression verdict yet.
