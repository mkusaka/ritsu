# Plan: the new core replaces the present one

Replace the core in one go, without a public release with two backends.
**Preparation has started; keep the present runtime until the
[replacement conditions](task-core.md#conditions-for-replacing-the-present-core)
pass on the exact candidate.** The [replacement](#the-replacement) is already
authorized on those terms; unresolved changes of public contracts and
existing defaults still require approval. The earlier plan, both cores
behind a feature, is in the history of this page.
What its [trial](#what-the-trial-showed) found still holds.

On `main` the public runtime has not switched. On the step 1 rehearsal
branch it selects the shared candidate, and `LocalExecutor` drives its own
lazy queue. The [public switch rehearsal](task-core-swap-checks.md#public-switch-counts-and-coverage)
at `912316a0` documents misses, partial repairs and successors; it does not
qualify the replacement. Fixed sources and the prototype remain available
for the [coverage review](task-core-swap-checks.md#coverage-to-carry-over).

## Conditions

**The limits for p99, CPU and throughput, and how they are measured, are in [task-core.md](task-core.md).** They have been changed several times, so this page
does not repeat them.

| The others | State on 2026-12-30 |
| --- | --- |
| Sockets and timers are served within 20 ms while all workers are blocked | The earlier Linux sample used the experimental driver, not the shared queue that failed rehearsal. The [small lookout](task-core-blocked.md#part-1-a-lookout-for-sockets-and-timers) now passes bounded shared-queue cases with 1, 2 and 8 workers. Repeat on the replacement and both Linux architectures; a blocking waker can still stall delivery. |
| The shutdown is proved | In part. Roll decisions, creation of the retirement token after output installation, registration, scan and the zero test for the listed counts are verified. Matching tokens to slots is reviewed. [Worker exit, locks and wake delivery](task-core-shutdown.md) are reviewed and tested only |
| [Repeat both security audits](#security-at-rehearsal) | Open. No replacement while any row below is open |
| The [long soak](core-soak.md) has passed | Both 9,000 s runs passed on `5884675d`, before the scheduler changes of 29 December. **It counts for the version that replaces,** so it is repeated after the last change of the scheduler |
| Windows, macOS and Linux | The prototype runs on all three. Timers on Windows are [later](platforms.md#the-new-core-on-windows) |

### Security at rehearsal

Repeat the [runtime](security-runtime.md) and [protocol](security-protocols.md) audits on the replacement candidate. Record the evidence in each row before deleting tests, including those marked “Present core only”. The [design review](security-design.md#replacement-of-the-task-core) adds three points.

| Required evidence | State |
| --- | --- |
| Every named runtime test passes on the moved core, or the audit names its successor and that test passes. The [list of missing counterparts](audit-gaps.txt) is empty | Open |
| Recheck each verdict that relied on the present core, including code readings and “not applicable”. Resolve open findings | Open |
| Preserve shipped connection admission limits, phase deadlines and detached lifetimes. Recheck them on the exact candidate | Open. [Prototype scope tests](audit-rehearsal.md#resource-bounds-and-shutdown) are evidence for opt-in limits, not a default scope or a hard lifetime requirement. See [connection ownership](#connection-ownership-at-accept). |
| Miri passes on the new core itself, including its unsafe task paths | Open |
| Settle the [shutdown obligations](task-core-shutdown.md) and the source, waiter and event counter findings. Record regression tests for exhaustion and reuse | [Shutdown, exhaustion and reuse tests passed](audit-rehearsal.md#resource-bounds-and-shutdown) on macOS. Open beyond the [generation windows](core-readiness-proof.md) and for the remaining proof obligations. |

`python3 scripts/audit-tests.py` checks runtime test names against their files. It counts same-name tests in `ritsu-core-proto`, shared tests (including `#[path]` modules) and individually named [rehearsal commands and reasons](audit-rehearsal.md), not just another test in the same audit row. An empty gap list means all cases have a disposition; the execution gate above stays open until rehearsal. This is a source check, not evidence of execution or equivalence. Review the diff after `python3 scripts/audit-tests.py --write`. At the move, point the check at the moved core and update citations to the tests that remain.

## Connection ownership at accept

**Settled 2027-01-01: preserve the existing lifetimes at the switch.** Work a
handler detaches outlives the connection. Keep the one-hour HTTP/1.1 reuse
policy and no HTTP age limit on WebSockets. Native HTTP/2 must drain at the
same age before it becomes public, not as part of the core switch. The
[accept-scope decision](accept-scope.md) explains the rejected 900 s cutoff,
the remaining unbounded work, and which prototype limits could be opt-in.

## Before it, each step green on main

None of these changes what a user of `ritsu` gets. Steps 1 to 4 do not depend on each other.

| Step | What | Done when |
| --- | --- | --- |
| 1. Tests that name no worker | Tests use ordinary submission and total counts unless they check a placement API or the present scheduler or driver. [Present-core cases](#what-the-trial-showed) stay beside portable checks. | Run the portable tests through the prototype shim. It currently includes only selected files, not the whole runtime suite. |
| 2. Callers use what both cores offer | The demo uses the runtime defaults for I/O and stealing. HTTP `serve` already uses `JoinSet::spawn_wait`. Only `HyperExecutor::on_worker` still needs `spawn_on`; it becomes plain `spawn` at replacement. | No other application caller selects a worker or an `IoDriver`. The stress and duplex tests still exercise both drivers, and measuring programs keep their controls. |
| 3. Shutdown and sockets in the prototype | Both shutdown forms already exist. Unix descriptors now have `PollState`, `into_inner` and `SocketBuilder` | Shared [shutdown](../crates/ritsu-core-proto/tests/shutdown_compat.rs) and [socket cases](../crates/ritsu-core-proto/tests/socket_builder.rs) pass through the shim. See [rules and remaining checks](task-core-prototype.md#descriptor-waits-at-shutdown) |
| 4. `LocalExecutor` and foreign `block_on` | [Implemented in the prototype](#open-a-thread-without-a-runtime); native counts and tests below | No operation there is slower than on the present core; check other platforms and blocked-owner service too |
| 5. Move the files | `ritsu-core-proto/src` goes to `ritsu/src/core`, 9,200 lines. `ritsu` does not name them yet. The old crate stays as a [shell](#what-moves) that compiles them for its tests, Loom and Shuttle | Paths only. No proof, count or test changes |
| 6. Rehearsal on a branch | The replacement, with all of CI, Windows and macOS, the soak and the baseline through `ritsu`. It is not merged, and it is rebased until the conditions are met | Its list of changed tests is read by somebody else |

### Second rehearsal: placement and capacity tests to replace

Keep these 25 tests on the present core until the switch. Each row names the
assumption that changes and what to check instead. The [step 1 ledger](task-core-step1.md)
records the actual ports and their limits. `HyperExecutor::on_worker` and the
indexed spawn methods validate but do not choose a worker. Ordinary submissions share a
runtime limit (workers × capacity); neither a successful submission nor the
first poll promises a particular thread. Moving a task must not move its pinned
future in memory.

| Target and tests | Present assumption → replacement |
| --- | --- |
| compat hyper `tasks_stay_on_the_chosen_worker` | Indexed executor → submit normally and check the task runs in the chosen runtime, not on a chosen worker. |
| builder `thread_name_and_capacity_apply_to_every_worker`, `workers_do_not_steal_by_default` | Indexed names, separate limits and no default stealing → check the name prefix and total limit (`thread_name_and_capacity_apply_to_the_runtime`); ordinary work can progress beside a blocked poll. |
| runtime `saturated_owner_accepts_notifications_and_reuses_capacity`, `blocked_worker_loses_only_movable_jobs_and_regains_capacity` | A full owner and a transfer returning its place → fill the runtime, wake without admission, and reuse each completed charge exactly once. No distinction between pinned and movable submissions. |
| runtime `concurrent_movable_submissions_stay_where_they_start` | Same thread on resumption → `concurrent_submissions_survive_repeated_rescans` checks completion across suspensions. |
| shutdown `an_abandoned_worker_is_reported_and_cleans_up_after_its_poll` | Predetermined abandoned index → `an_abandoned_worker_is_reported_and_its_task_ends_after_its_poll` checks the actual blocked worker and eventual cleanup. |
| spawn `pinned_waiters_race_movable_ones_and_all_finish_in_place` | Indexed waiters → `waiters_of_every_kind_race_and_all_finish` without affinity. |
| spawn `a_steal_wakes_a_waiter_for_the_victim`, `repeated_returns_route_both_saturated_thieves_to_the_blocked_owner` | A steal creates a vacancy on the victim → moving work frees no global place; completion must notify eligible waiters, including across repeated refills. |
| spawn `a_thief_stopped_inside_a_vacancy_callback_never_polls_its_new_job`, `abort_during_transfer_leaves_the_refilled_source_untouched`, `withdrawal_during_transfer_drops_the_body_with_an_escaped_abort_handle` | Source refill before installation on another worker → race shutdown, abort and withdrawal against unstarted work; require no cancelled poll, one drop and no effect of stale handles on reused capacity. |
| spawn `shutdown_retires_sparse_admission_slots_after_steal_and_reuse` | Sparse per-worker charges → match every accepted body to cleanup and check zero total charges at shutdown. |
| stealing `a_saturated_worker_does_not_steal`, `saturated_thief_retries_after_abort_and_shutdown_releases_payloads` | A full destination cannot take a job → saturation rejects new work, not service of admitted work. Abort returns capacity; shutdown releases all payloads. |
| stealing `stolen_task_resumes_and_drops_on_the_thief` | Permanent destination → check exclusive resumption and one drop, not thread identity. |
| worker_cleanup `abort_after_cancel_check_can_lose_to_ready`, `abort_during_a_stolen_poll_cleans_up_after_pending` | Destination occupancy → `an_abort_during_the_last_poll_can_lose_to_ready` and `an_abort_during_a_poll_cleans_up_after_pending` check both poll outcomes. |
| worker_cleanup `cleanup_panic_after_abort_discards_ready_on_the_destination`, `withdrawal_after_abort_discards_ready_on_the_destination` | Destination cleanup → `a_cleanup_panic_after_an_abort_discards_ready` and `a_withdrawal_after_an_abort_discards_ready` check disposal. |
| worker_cleanup `caught_panic_releases_destination_before_observation`, `withdrawn_result_is_destroyed_on_destination` | Destination charge and thread → `a_caught_panic_is_reported_and_the_worker_goes_on` and `a_withdrawn_result_is_destroyed_where_it_ran` check recovery and disposal. |
| worker_cleanup `stolen_pinned_storage_keeps_its_address_until_drop`, `dropping_a_group_retires_both_busy_and_queued_children_on_their_workers` | Specific destination → `pinned_storage_keeps_its_address_until_drop` and `dropping_a_group_retires_busy_and_queued_children_once` check address stability and retirement. |

The [fixed cases](../crates/ritsu/tests/fixed) still run in their original
binaries. They check driver selection and thread lifetime, separate waiter
lines, targeted parking and shutdown order. Keep the [portable shutdown
cases](../crates/ritsu/tests/cases/shutdown_io.rs) when retiring those modules.
Retry notification and forwarding must not be retired with the worker lines.

### Open: a thread without a runtime

The [owner loop, handoff tests and counts](local-executor-new-core.md) cover a borrowing root, local tasks and foreign waits. The three warmed operation counts on macOS are no higher than with the present default. These are not latency results.

| Form | State |
| --- | --- |
| Owner waits in its private event queue | One lazy driver and no worker. An independent Loom model checks publication against sleep, not the kernel or the whole loop. A blocked poll still delays private events. |
| Foreign poll or shared socket | A lazy process queue without a scheduler. The first cross-owner wait transfers the watch, not the waiter rows. Tested with the first owner idle, busy and dropped. Timers move on repoll. |

## The replacement

One range of commits, pushed together, green at its end. `git revert` of the range takes it back.

| Commit | What | Size |
| --- | --- | --- |
| 1. The switch, **the one to read** | `Runtime`, `Spawner`, handles, `Timer` and `Async` over the moved core. The signatures stay as they are | Some hundred lines. The [trial](#what-the-trial-showed) needed fewer than 800 with the choice between two cores |
| 2. Delete the present core | Files that nobody names any more | 8,300 lines, no line changed |
| 3. Its proofs, scripts, CI suites and measuring programs | See [what goes](#what-goes-with-it) | Mostly deleted. Those that read a deleted and a kept file are cut |
| 4. Pages | runtime.md, io.md, time.md, platforms.md, the guide, the decision log | |

- **Directly before it the last commit gets the tag `fixed-core`.** The tag is pushed at that time and not earlier.
- **After it `ritsu` and its crates have version 0.2.0.** That is needed for the [comparison](#old-against-new-afterwards), not for a release.
- Taking it back is simple while nothing is built on it. So for the first week changes of the public API wait.

**After it,** one at a time: `spawn` returns the handle and no `Result`, scopes and limits become public, the names `spawn_on`, `spawn_preferred`, `on_worker`,
`work_stealing` and `io_driver` go, and the shell keeps only the model builds.

## What moves

| Now | Then |
| --- | --- |
| `ritsu-core-proto/src/*` | `ritsu/src/core/*`. `crate::` becomes `crate::core::` |
| Paths in its proofs, their scripts, concurrent-types.txt and the lists of CI | New ones |
| base.rs | One file in each crate with the same names. In `ritsu` its paths begin with `crate::` |
| net.rs, udp.rs, unix.rs, split.rs, io.rs, supervise.rs | Not needed: the types of `ritsu` wait in the new driver |
| The crate `ritsu-core-proto` | A shell. The simulated event queue is in `ritsu-check`, which depends on `ritsu`, and Cargo allows no cycle |

## What goes with it

The [step 2 deletion ledger](task-core-step2-deletion.md) inventories the
current files, mixed cuts, successor checks and gaps. The estimates below
precede the public rehearsal and are not deletion totals for this tree.

| Part | Goes | Lines |
| --- | --- | ---: |
| Scheduler and tasks | runtime.rs, and of `runtime/` reply, vacancy, returns, cleanup, shutdown, context | 2,255 |
| `LocalExecutor` | Its use of the driver, and more or less of the rest by the form that is chosen | A part of 1,229 |
| Driver on Linux and macOS | kqueue, linux, parked, parker, edge, readiness, worker, deadlines, the thread for timers. 1,021 are unit tests | 4,843 |
| Proofs | Of 403 files 42 read a deleted one, 9,989 lines. 21 of them read nothing else and go. **The other 21 need a look each,** as some are about buffers, files and permits | 5,787 at least |
| Scripts | vacancy-proof.py, drive-proof.py, driver-token.py, subscription.py, dispatch-cuts.py, shutdown-proof.py. Parts of temporal.sh, e2e.sh, sync-control.sh, buffer-control.sh, slot-control.sh | |
| Suites of CI | One of stress-worker or stress-thread, plus worker-stress and worker-tcp. Keep demo-2 and demo-4: they vary server size, not driver | |
| Features | `inline-readiness` | |
| Tests | Eight files about drivers and stealing, 38 tests, and all others that say "Present core only" | |
| Measuring programs in `perf` | Those that compare drivers, stealing or affinity. Their results stay | |

Kept: `JoinSet`, groups, supervisor, channels, locks, files, io_uring, the blocking pool, processes, signals, the test clock, async-io for Windows and other systems.

## What changes for a program

| Public behaviour | |
| --- | --- |
| A task can go on in another thread after each `await` | Its future was already `Send`. A library that keeps something of the thread across an `await` needs `spawn_local` |
| A blocked worker does not stop the tasks beside it | Programs that relied on the order of one worker lose it |
| `capacity` | One [limit for the runtime](task-core-prototype.md#a-limit-for-the-runtime), workers times capacity, set or default. No limit only by a name |
| `spawn_on`, `spawn_preferred` | As `spawn`, until they go. A wrong index is still an error |
| `work_stealing`, `io_driver` | Ignored, until they go |
| More than 64 workers | An error from `build`. The default stops at 64 |
| `outstanding_tasks`, `outstanding_on` | Tasks that live, by the worker that has listed them |
| The order of two sources, or of a source and a time limit | Do not infer event chronology from which future wakes or returns first. A source is ready once its driver has seen the event; code that promises more rechecks the system, as [signal.rs](../crates/ritsu/src/signal.rs) does. |
| `Full` and queued admissions | Match `SpawnErrorKind::Full`, not its message. A notified waiter now owns a reservation; immediate submission cannot take it. A rejected future is still returned unpolled. |
| Join wake, drop, cancellation and shutdown | Do not infer a global wake order from one job. Join stays pending until future cleanup, cancellation keeps its typed error, and a panicked poll preserves its cause. Unbounded shutdown joins runtime workers, not an unrelated thread already holding cleanup. Use explicit `shutdown_timeout` when that cleanup must be accounted for. |
| CPU and p99 | No worse than now where the [conditions](#conditions) look. Other loads can be, see the [report](task-core-report.md) |

The fixed and switched builds run the same [public lifecycle probe](../crates/ritsu/tests/public_rehearsal.rs).
In [the paired run](https://github.com/mkusaka/ritsu/actions/runs/53213787130/job/164788454638),
the fixed and shared builds both notified join before capacity in that
schedule and passed panic-cause, cancelled-join, handle-drop and external
shutdown assertions. Two differences were observed:

| Difference | Migration advice |
| --- | --- |
| After notifying the waiter, the fixed core accepted an immediate submit; the shared core returned `Full`. | Await the queued submission or handle backpressure; a vacancy wake now carries a reservation. |
| The `Full` message changed from worker capacity to occupied or reserved seats. | Downcast or match `SpawnErrorKind::Full`; do not parse the message. |

The probe does not generalize wake order to independent I/O or to every
callback. The workload check also runs the demo, file and process work, and
both Mini-Redis backends in CI; a soak is not a timing comparison.

### Owner decision: capacity handoff

**Settled 2027-01-01, effective at replacement:** `try_spawn` returns `Full`
when all free seats are already promised to waiting submissions. The
[present core](../crates/ritsu/src/runtime/vacancy.rs) only notifies a waiter;
an immediate submission can still take the slot before the waiter polls.
The new rule reserves only the assigned seats: a waiter that is neither
polled nor dropped can hold its seat indefinitely, but other free seats
stay usable. The [FIFO bound](core-park-proof.md#retry-admission) does not
depend on immediate traffic. The [failed trial and repair](progress.md#capacity-handoff-during-waker-replacement)
are prototype evidence; verify the behavior on the exact public candidate.

Source comparison checked 2027-01-01; dates are commit dates:

- Go `x/sync` (2026-02-23): [`semaphore.TryAcquire`](https://github.com/golang/sync/blob/ec11c4a93de22cde2abe2bf74d70791033c2464c/semaphore/semaphore.go#L109-L119)
  requires enough capacity and no queued waiters. With a positive group limit,
  [`errgroup.TryGo`](https://github.com/golang/sync/blob/ec11c4a93de22cde2abe2bf74d70791033c2464c/errgroup/errgroup.go#L104-L126)
  tries a nonblocking send to the [buffered token channel](https://github.com/golang/sync/blob/ec11c4a93de22cde2abe2bf74d70791033c2464c/errgroup/errgroup.go#L134-L150).
  When a receive frees a slot in a full buffer, the [Go runtime (2026-02-10)](https://github.com/golang/go/blob/d90b98e65320778f3b1f99a6951ab20f04d218b3/src/runtime/chan.go#L688-L739)
  moves a waiting sender's token into that slot under the channel lock, before
  a `TryGo` can take it.
- Tokio (2026-12-20): [`batch_semaphore`](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/sync/batch_semaphore.rs#L329-L384)
  assigns released permits to queued waiters first; [`try_acquire`](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/sync/batch_semaphore.rs#L294-L323)
  can take only the available stock.
- Plain [`go`](https://github.com/golang/go/blob/d90b98e65320778f3b1f99a6951ab20f04d218b3/src/runtime/proc.go#L5290-L5308)
  and [`tokio::spawn`](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/task/spawn.rs#L174-L202)
  have no task-count admission limit, so there is no last seat to hand off.

## What falls away from the earlier plan

- The type over both cores and its branch in each handle, the feature `moving-core`, `RITSU_CORE`.
- The choice of the driver for each socket. It took 16 bytes for each and 127 instructions more for a read that has to wait.
- The second run of all tests: 9 minutes for a push and 26 a day, by estimate.
- Two forms of `JoinSet` behind one name.

**Try first stays as an idea.** The new core already tries an operation before it registers a new source. An operation that looks at its place only when it has
to wait took 489 instructions in the trial against 521 for a write and a read that succeed at once.

What is lost: going back by a switch, and a time in which a user can compare both cores without another checkout.

## Old against new afterwards

`perf/baseline` builds both into one program: the new one by its path, the old one from a checkout of the tag, as
`fixed = { package = "ritsu", path = "…" }`. So they still run in the same job on the same host, next to Tokio.

**Tried on 2026-12-29** with `ritsu` and ritsu-http of two commits:

| Way | Result |
| --- | --- |
| Checkout and different version numbers | Both runtimes run in one program |
| Checkout and the same version number | Cargo refuses: a lock file cannot tell the two apart |
| A Git dependency on the tag | Cargo refuses: this repository has SHA-256 names, which its Git library does not know |

The tests of the old core are not run again after the replacement. Its last complete run is that of the tag.

## What the trial showed

**Keep the present core.** The [third rehearsal](progress.md#2026-12-31--third-public-core-rehearsal)
exercised the repaired FIFO through public `ritsu`. The failed-waker progress
regression passed, but that does not decide the assigned-seat contract above.
macOS results do not replace native Linux ring, Windows fallback, audit or
shutdown evidence on the final candidate. Retire fixed-only assertions only
after a portable test covers the obligation that survives; indexed runtime
and Hyper placement must be retired together, not silently turned into
no-op shims.

The follow-up at `cd8a5dda` ran four portable admission tests on both cores
on macOS: aggregate default capacity, a remote wake at full capacity,
release during waker replacement, and withdrawal from a selected group
admission. The fixed-only tests stayed intact. On both cores the supervision
example needed an explicit unsupported result on non-Unix systems instead
of importing Unix-only APIs. Windows cross-Clippy passed after that repair.
The [native rehearsal](https://github.com/mkusaka/ritsu/actions/runs/52843564602)
at `cd8a5dda` then passed portable TCP, UDP, timer and admission cases on
Windows and all 71 doctests; 37 old-core assertions still failed. Linux x64
and ARM64 each passed strict ring/direct mode, both public blocked-worker
regressions and both scripted peer replays. Their full suites still had 42
and 40 failures, respectively. This is bounded rehearsal evidence, not a
pass of the final candidate or a service-latency result.

The extra x64 descriptor census failure counted an epoll/eventfd/timerfd
trio while the prior executor's final wake could still hold the queue.
Snapshots returned to baseline after quiescence and showed no extra socket.
The fixture at `0773a8c0` keeps one executor across the samples and also
checks exact teardown, without a sleep, retry or weaker equality test.
The copy on main also runs a runtime before the one it measures. With the present
core the first one leaves two event queues of the process on macOS: that of the
shared reactor and that of the `ritsu-timers` thread, which its first timed wait
creates. Later runtimes add none.
Repeat the unfiltered suites and the separately named portable checks in
`rehearsal/new-core-4`; do not hide old-core failures or treat them as
migration requirements.

### Second trial (historical)

The second rehearsal on macOS passed 1,403 of 1,442 executed tests across `ritsu`, HTTP, TLS, WebSocket and compat after adjusting the driver fixture. Both blocked-worker cases passed. Ten failures concern capacity waits: a wake reserves a place instead of inviting a retry, so a panicking waker can strand the next waiter. The other 29 concern fixed-scheduler internals or [contracts that change](#second-rehearsal-placement-and-capacity-tests-to-replace). Three skipped tests are not counted.

### First trial (historical)

Tasks, timers and sockets ran on the new core behind the names of `ritsu`, in a throwaway copy, first with the choice between both cores.

| Tests on the new core | Passed |
| --- | ---: |
| `ritsu`, macOS | 872 of 900 |
| http, ws, tls, compat, demo, stress, macOS, first form | 406 of 409 |
| `ritsu` with io_uring, http, ws, tls, compat, Linux | 1,186 of 1,216 |

- **28 of `ritsu` expected the old core.** Those that check more than the place have a second form since. The others say "Present core only" and why.
- Two failed because all workers were blocked. Both now have [prototype regressions](../crates/ritsu-core-proto/tests/lookout.rs); the originals passed in the second rehearsal, but the [conditions](#conditions) still require Linux runs. Two count the capacity of one worker, and one expects the name of a stuck task.
- **Rule for the switch: the runtime refuses new tasks before it cancels the old ones.** Otherwise a spawn that waits can get the place of a cancelled task, and
  does not return its future.
- `ShutdownTimeout` takes the names of stuck tasks from `Stuck::task_names`. The trial dropped them, and two tests show that.
- **A wrapper around the tasks can hide a fault of the core.** So the tests of cleanup, stealing and shutdown also ran straight on the prototype, which found three more
  gaps, all fixed.
- http, ws, tls and compat needed no change to compile or run.
- One text compiles in `ritsu`, the shell and its Loom and Shuttle builds. The proofs of readiness and task state pass on the moved text. That of the rights
  of a task needs a module around the file. **That of the sleep was not finished.**
