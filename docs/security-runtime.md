# Known bugs of other runtimes, checked against Ritsu

Do the security bugs that Tokio, smol and their dependencies fixed exist in
Ritsu? This page answers that for `ritsu`, `ritsu-core-proto` (the new core,
`proto` below, not published) and `ritsu-compat`.

The [two-year follow-up](upstream-fixes.md#runtime) adds changelog cases,
including the blocking pool hangs in Tokio #8057 and #8408. Counts below
refer to the original comparison.

## Summary

158 entries were compared on 2026-12-29: 63 advisories, 93 fixes from
changelogs that have no advisory, and 2 bug classes found on the way.

| Verdict | Entries | Meaning |
| --- | --- | --- |
| not applicable | 71 | Ritsu has no such code, or the bug is in a dependency whose locked version is fixed |
| covered | 70 | The named test or code prevents it |
| fixed here | 14 | Ritsu had it. The named test failed before the fix |
| open | 3 | See below |

The entries with the verdict "fixed here" come from four defects. All were in `proto`:

- A late handle of a local task could take the output of the next task
  ([decision 0201](decisions.md)). Commit "Keep a late handle of a local task
  away from the next task".
- A time too long for `Instant` caused a panic ([decision 0202](decisions.md)).
  Commit "Accept a time that no Instant can express on the new core".
- The waker of a forgotten waiter was dropped under the lock of its source.
  Commit "Drop no waker under the lock of a source on the new core".
- Using up all source numbers caused a panic under a lock. Commit "Report used
  up source numbers as an error on the new core". The numbers now start again
  instead ([decision 0219](decisions.md)).

Open:

- **Inherited descriptors on macOS.** The system has no call that creates a
  socket or a kqueue with close-on-exec. A child process that another thread
  starts between the two calls keeps the descriptor.
- **Forgotten waiters.** `mem::forget` on a waiting acquire keeps its place in
  the queue. The permit it is given is lost.

## Rows checked again on the new core

The [audit record at `bd583d05`](https://github.com/mkusaka/ritsu/blob/bd583d05786533377bc9c1cb0219226a22c8854c8ef778ba21fc88c07e740e3c/docs/security-runtime.md)
rechecked 33 runtime rows affected by the shared prototype at `a7e91fa6`.
32 held at their stated scope; descriptor inheritance on macOS remains open.
The tests used macOS ARM64 and the Linux stable/Ohm jobs; this was not a
Windows or public-runtime audit. The moving core is not selected by `ritsu`
on `main`. Repeat the audit on the exact public replacement.

- **Code review and verification:** no memory safety defect was found in
  the reviewed task path. Its `Sync`, mutable access and pin projection
  still depend on exclusive rights, allocation lifetime and in-place drop.
  Verus checks the rights under sequential consistency with a cell/atomic
  model; the Kani pin case covers one owner, two polls and one drop, not
  cross-worker transfer or unwind. Local routing is tested, not proved.
  A listed-task index also assumes fewer than `u32::MAX` entries per worker.
- **Executable tests:** Both Miri borrow models passed the selected task,
  readiness and limit cases including a self-borrow across workers. The
  expanded audit selection skips unsupported native calls (including urgent
  event registration, process operations and parts of socket setup), tests
  that depend on real time, and cases with process-wide threads still live.
  One deliberate-forget case disables leak checking. These runs do not
  establish native kernel delivery or universal pin safety.
- **Protocol and design:** at `bd583d05`, two compatibility cases for HTTP
  reuse and WebSocket over TLS passed on prototype tasks and streams; neither
  reaches a limit. Of the 14 protocol rows sensitive to the runtime, three
  were already open and the other 11 need public-core replays. Preserve
  detached lifetimes and shipped admission limits and deadlines; the
  prototype's opt-in scope tests do not establish public defaults.
- **Deep checks follow-up:** `25ac8038` rejudged the seven `a7e91fa6` parts.
  Of 64 unlisted outcomes, the scanner import accounted for 28; the other
  36 had 22 behavioral rejections, four source guards, four executable
  Verus controls and six equivalence arguments. The first Linux swap replay
  did not reach the swaps because the owned-sleep test lacked a model
  context; moved into Loom, the reversed order failed and the original
  passed. The fixed replay completed 348 swaps; the sole unlisted result
  moved the optional counter across an internal wake. With its disposition,
  the 14 archived artifacts had no new unlisted survivors. The shared
  Shuttle test still did not distinguish offer-before-delivery; a source
  guard did. These tests and guards are not a native queue proof.
- **Stalls seed `20819000142`:** at `a7e91fa6`, the lazy-role workload
  consumed all ten simulated naps before the parent queued its child.
  The assertion measured publication delay, not failure to rescue queued
  work. `25ac8038` records the repaired test: wait for publication, then
  count naps. The seed and 400-seed workload passed under both layouts
  tested; a separate late-publication control failed with watching disabled.
  No production scheduler repair follows from this seed.

## Entries

Paths are relative to `crates/`. A test in the column "In Ritsu" exercises the
mechanism. Write each test as `name` followed by its file in parentheses;
separate names in the same file with commas. A plain path means that the
code was read and no test is named. The
crates deny `unsafe_code`; the few exceptions are in
[unsafe-sites.txt](unsafe-sites.txt).

### Tasks and wakers

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| tokio [2021-0072](https://rustsec.org/advisories/RUSTSEC-2021-0072.html) | Abort drops a thread-bound future on the calling thread | `ritsu`: only the owner drops, `abort_idle_task_drops_payload_on_owner_even_when_full` (ritsu/tests/runtime.rs). `proto`: `a_local_future_is_dropped_on_its_worker` (ritsu-core-proto/tests/runtime.rs) for the end of the runtime. `LocalTask` is not `Send`, but its abort handle is, and the worker still destroys the future: `a_local_task_aborted_from_another_thread_ends_on_its_worker` (ritsu-core-proto/tests/runtime.rs). **New core:** `a_local_future_is_dropped_on_its_worker`, `a_local_task_aborted_from_another_thread_ends_on_its_worker` (ritsu-core-proto/tests/runtime.rs), `abort_idle_task_drops_payload_on_owner_even_when_full` (ritsu-core-proto/tests/limit.rs). A movable task has no owner: its future is `Send`, so any worker may drop it | covered |
| [tokio#3967](https://github.com/tokio-rs/tokio/pull/3967), [tokio#8867](https://github.com/tokio-rs/tokio/pull/8867), [tokio#8868](https://github.com/tokio-rs/tokio/pull/8868), [tokio#8869](https://github.com/tokio-rs/tokio/pull/8869), [tokio#8870](https://github.com/tokio-rs/tokio/pull/8870), [tokio#8880](https://github.com/tokio-rs/tokio/pull/8880), [tokio#8932](https://github.com/tokio-rs/tokio/pull/8932), [async-task#114](https://github.com/smol-rs/async-task/pull/114), [async-task#118](https://github.com/smol-rs/async-task/pull/118), [async-task#119](https://github.com/smol-rs/async-task/pull/119) | A panic in a destructor, a payload or a waker leaves a task half finished | `ritsu`: `notification_and_payload_panics_do_not_kill_worker` (ritsu/tests/blocking.rs), `a_panicking_child_leaves_the_set_usable` (ritsu/tests/future_set.rs). `proto`: ritsu-core-proto/src/task.rs runs user code under `call` and `discard`. See `a_panic_ends_one_task_only`, `the_panic_of_the_poll_is_reported_and_not_that_of_the_destructor` (ritsu-core-proto/tests/runtime.rs). **New core:** `a_panic_ends_one_task_only`, `the_panic_of_the_poll_is_reported_and_not_that_of_the_destructor`, `a_local_task_may_panic_in_its_poll_and_in_its_destructors` (ritsu-core-proto/tests/runtime.rs), `a_destructor_and_join_waker_can_reenter_and_panic_during_shutdown` (ritsu-core-proto/tests/shutdown.rs), `a_socket_waker_that_panics_stops_neither_the_next_waiter_nor_the_runtime`, `a_timer_waker_that_panics_does_not_stop_the_runtime` (ritsu-core-proto/tests/hostile_wakers.rs) | covered |
| [async-task#111](https://github.com/smol-rs/async-task/pull/111), [async-task#117](https://github.com/smol-rs/async-task/pull/117), [async-executor#164](https://github.com/smol-rs/async-executor/pull/164) | A task or waker outlives the executor, or a detached task leaks | `a_waker_can_fire_while_and_after_its_executor_is_dropped` (ritsu/tests/executor.rs), `dropping_the_runtime_destroys_every_future_once` (ritsu-core-proto/tests/runtime.rs). **New core:** `a_waker_can_fire_while_and_after_its_executor_is_dropped`, `dropping_the_runtime_destroys_every_future_once` (ritsu-core-proto/tests/runtime.rs), `a_task_that_a_thread_outside_keeps_is_an_error_at_the_deadline` (ritsu-core-proto/src/runtime/retirement.rs) | covered |
| [async-task#108](https://github.com/smol-rs/async-task/pull/108) | A waker is cloned with another vtable, so `will_wake` fails | No hand-written vtable outside of a test. Wakers are `Wake` for `Arc`. **New core:** Read again: a task is its own waker through `Wake` for `Arc`, see ritsu-core-proto/src/task.rs. The one raw vtable in the crate is in a test of ritsu-core-proto/src/room.rs | not applicable |
| [async-task#116](https://github.com/smol-rs/async-task/pull/116), [tokio#3089](https://github.com/tokio-rs/tokio/pull/3089) | Missing `Send` bound on a spawn function or its metadata | `spawn` asks for `F: Send` and `F::Output: Send`: ritsu/src/runtime.rs and ritsu-core-proto/src/task.rs `new`. **New core:** Read again: `new` of task.rs and both `spawn` of runtime.rs ask for `Send`, although started tasks move. The `Sync` of a task's cell asks for `T: Send` (ritsu-core-proto/src/task/cell.rs). `a_right_to_a_value_of_this_thread_stays_here` (ritsu-core-proto/tests/rights.rs) | covered |
| futures-task [2020-0060](https://rustsec.org/advisories/RUSTSEC-2020-0060.html), futures-task [2020-0061](https://rustsec.org/advisories/RUSTSEC-2020-0061.html) | Waker over data that is not `'static`, or over thread-local data | No unsafe waker in the crates, `Waker::noop` is that of std. **New core:** Read again: the waker of a task owns an `Arc` of it, and `new` asks for `'static`. A local task on a worker holds a number into a table of its thread (ritsu-core-proto/src/local.rs). The number names no thread: what keeps the task there is that the runtime queues, polls and destroys it on its worker only (`schedule` of runtime.rs). `local_tasks_stay_on_their_worker`, `a_local_task_aborted_from_another_thread_ends_on_its_worker` (ritsu-core-proto/tests/runtime.rs) | not applicable |
| futures-util [2020-0062](https://rustsec.org/advisories/RUSTSEC-2020-0062.html) | `FuturesUnordered` is `Sync` with an unsynchronized list | `FutureSet` has no `unsafe impl`: `guards_and_handles_are_shared_only_as_far_as_their_values` (ritsu/tests/auto_traits.rs) | covered |
| unicycle [2020-0116](https://rustsec.org/advisories/RUSTSEC-2020-0116.html), unicycle [2026-0298](https://rustsec.org/advisories/RUSTSEC-2026-0298.html) | `Send` without bounds, and use after free when a child panics in drop | The same test, and `dropping_pending_set_isolates_each_child` (ritsu/tests/future_set.rs) | covered |
| slot reuse, the class of `DelayQueue` and slab keys | A late handle acts on the next owner of a slot | `proto`: a late handle of a local task could take the output of the next one. Entries now have a number: `a_late_handle_leaves_the_next_local_task_alone` (ritsu-core-proto/tests/runtime.rs). `ritsu`: `stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat` (ritsu/tests/spawn.rs). **New core:** `stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat` (ritsu-core-proto/tests/limit.rs), `escaped_waker_and_stale_abort_leave_successor_live`, `finish_during_a_scan_keeps_the_exact_generation` (ritsu-core-proto/tests/groups.rs). A model: `a_late_abort_handle_does_nothing` (ritsu-core-proto/tests/task_loom.rs) | fixed here |

### Locks and channels

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| lock_api [2020-0070](https://rustsec.org/advisories/RUSTSEC-2020-0070.html), futures-intrusive [2020-0072](https://rustsec.org/advisories/RUSTSEC-2020-0072.html), std [CVE-2017-20004](https://nvd.nist.gov/vuln/detail/CVE-2017-20004), [tokio#4359](https://github.com/tokio-rs/tokio/pull/4359) | A guard is `Sync` or `Send` for a value that is not | `guards_and_handles_are_shared_only_as_far_as_their_values` (ritsu/tests/auto_traits.rs). `proto` has no lock for users. **New core:** Read: `Permit` and `Charge` of ritsu-core-proto/src/scope.rs are guards of places and bytes and hold no value of a program | covered |
| futures-util [2020-0059](https://rustsec.org/advisories/RUSTSEC-2020-0059.html), parking_lot [changelog](https://github.com/Amanieu/parking_lot/blob/master/CHANGELOG.md), `MappedRwLockWriteGuard::downgrade` | A mapped or downgraded guard has wrong bounds or access | Guards in ritsu/src/sync/locks.rs have neither `map` nor `downgrade` | not applicable |
| [async-lock#50](https://github.com/smol-rs/async-lock/pull/50) | A guard gives out its source, so the value drops on another thread | No such accessor. `Mutex<T>` is `Send` only if `T` is, see the same test | not applicable |
| tokio [2025-0023](https://rustsec.org/advisories/RUSTSEC-2025-0023.html) | Broadcast clones a value in parallel without `Sync` | Receivers share an `Arc<T>` and nothing clones `T`. `Send` needs `T: Sync`, same test | covered |
| tokio [2021-0124](https://rustsec.org/advisories/RUSTSEC-2021-0124.html), oneshot [2026-0005](https://rustsec.org/advisories/RUSTSEC-2026-0005.html) | Oneshot: send, close and cancelled receive race | Value and waker are behind one `Mutex` (ritsu/src/channel/oneshot.rs, `Shared`), without unsafe code | covered |
| crossbeam [2018-0009](https://rustsec.org/advisories/RUSTSEC-2018-0009.html), crossbeam [2022-0020](https://rustsec.org/advisories/RUSTSEC-2022-0020.html), crossbeam [2022-0029](https://rustsec.org/advisories/RUSTSEC-2022-0029.html), crossbeam-channel [2020-0052](https://rustsec.org/advisories/RUSTSEC-2020-0052.html), crossbeam-channel [2022-0019](https://rustsec.org/advisories/RUSTSEC-2022-0019.html), crossbeam-channel [2025-0024](https://rustsec.org/advisories/RUSTSEC-2025-0024.html), crossbeam-queue [2022-0021](https://rustsec.org/advisories/RUSTSEC-2022-0021.html), crossbeam-deque [2021-0093](https://rustsec.org/advisories/RUSTSEC-2021-0093.html), ringbuf [2026-0293](https://rustsec.org/advisories/RUSTSEC-2026-0293.html), heapless [2026-0577](https://rustsec.org/advisories/RUSTSEC-2026-0577.html), [crossbeam#1295](https://github.com/crossbeam-rs/crossbeam/pull/1295) | Queue over raw memory: double drop, zeroed values, weak orderings | `unsafe_code` is denied, and none of the [exceptions](unsafe-sites.txt) is a queue of values. None of these crates is in a lock file. **New core:** Read again: run queues are `VecDeque` under a lock. The cell of a task holds one future or output behind an exclusive right: `there_is_one_right_at_a_time`, `only_the_rights_make_an_access` (ritsu-core-proto/tests/rights.rs), `histories_agree_with_the_model` (ritsu-core-proto/tests/task_history.rs). Models of the orderings: `a_wake_makes_its_data_visible_and_the_handle_gets_the_output`, `abort_races_with_the_last_wake` (ritsu-core-proto/tests/task_loom.rs). task/rights.rs and task/word.rs were read on 2027-01-02, see [unsafe code of the task path](#unsafe-code-of-the-task-path-in-the-new-core) | not applicable |
| spin [2019-0013](https://rustsec.org/advisories/RUSTSEC-2019-0013.html), spin [2023-0031](https://rustsec.org/advisories/RUSTSEC-2023-0031.html), once_cell [2019-0017](https://rustsec.org/advisories/RUSTSEC-2019-0017.html) | Lock or once cell: weak ordering, or a panic in the initializer | `OnceCell` stores into `std::sync::OnceLock` after the initializer has ended (ritsu/src/sync/initialization.rs) | not applicable |
| [tokio#8542](https://github.com/tokio-rs/tokio/pull/8542) | Semaphore: use after free and lost permit on a panic | `delivery_drop_returns_a_credit_before_exposing_an_owned_permit` (ritsu/src/primitives.rs) | covered |
| [tokio#1898](https://github.com/tokio-rs/tokio/pull/1898), [tokio#3652](https://github.com/tokio-rs/tokio/pull/3652), [tokio#2135](https://github.com/tokio-rs/tokio/pull/2135), [async-lock#42](https://github.com/smol-rs/async-lock/pull/42) | A cancelled waiter keeps the permit or the notification | `granted_credit_skips_cancelled_waiters_and_cannot_be_stolen`, `concurrent_grant_and_cancellation_conserve_capacity` (ritsu/tests/primitives.rs) | covered |
| [tokio#8935](https://github.com/tokio-rs/tokio/pull/8935) | Closing a semaphore while an acquire is polled loses permits | `Semaphore` has no `close` | not applicable |
| [tokio#3188](https://github.com/tokio-rs/tokio/pull/3188) | `add_permits` overflows | No `add_permits`. `capacity_boundaries` (ritsu/tests/primitives.rs) | not applicable |
| [crossbeam#1301](https://github.com/crossbeam-rs/crossbeam/pull/1301) | Capacity of a bounded channel overflows | ritsu/src/channel.rs asserts `0 < capacity < usize::MAX`, and storage grows with use | covered |
| [tokio#3644](https://github.com/tokio-rs/tokio/pull/3644) | Too many readers overflow the count of an `RwLock` | Readers are counted in a `usize`, and each holds memory (ritsu/src/sync/locks.rs) | not applicable |
| [async-channel#49](https://github.com/smol-rs/async-channel/pull/49) | A forgotten waiter blocks all others | A forgotten guard is documented and reported: `a_forgotten_guard_is_reported_by_every_unlocked_accessor` (ritsu/tests/sync.rs). A forgotten acquire that waits keeps its place and is then given the permit (seen in a temporary test) | open |
| [tokio#5578](https://github.com/tokio-rs/tokio/pull/5578), [tokio#8554](https://github.com/tokio-rs/tokio/pull/8554), [tokio#8618](https://github.com/tokio-rs/tokio/pull/8618), [tokio#8979](https://github.com/tokio-rs/tokio/pull/8979) | A waker or value of a user runs under a lock | `stale_watch_input_retires_outside_the_lock_before_retry` (ritsu/tests/fanout.rs), `broadcast_wakes_before_eviction` (ritsu/tests/observer_order.rs) | covered |
| event-listener [2026-0221](https://rustsec.org/advisories/RUSTSEC-2026-0221.html) | Listener on the stack is `Send` for a tag that is not | `Listener` has no tag and no `unsafe impl` | not applicable |
| [tokio#6558](https://github.com/tokio-rs/tokio/pull/6558), [tokio#7094](https://github.com/tokio-rs/tokio/pull/7094), [tokio#7886](https://github.com/tokio-rs/tokio/pull/7886), [tokio#8910](https://github.com/tokio-rs/tokio/pull/8910) | Oneshot or mpsc keeps a value or waker after a drop, or loses values when one panics | ritsu/src/channel/oneshot.rs: both `Drop` impls empty the slot and the waker, then run them after unlocking | covered |
| tokio-util [#4652](https://github.com/tokio-rs/tokio/pull/4652), tokio-util [#5561](https://github.com/tokio-rs/tokio/pull/5561), tokio-util [#8556](https://github.com/tokio-rs/tokio/pull/8556) | A tree of cancellation tokens leaks or deadlocks | `CancellationToken` has no children, and wakes after unlocking (ritsu/src/sync.rs) | not applicable |
| tokio-stream [#8216](https://github.com/tokio-rs/tokio/pull/8216) | `size_hint` overflows | No `size_hint` in the crates | not applicable |

### Descriptors and readiness

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| mio [2024-0019](https://rustsec.org/advisories/RUSTSEC-2024-0019.html), [tokio#3019](https://github.com/tokio-rs/tokio/pull/3019) | An event of a closed source reaches a new one | `ritsu`: `stale_native_batch_cannot_wake_reregistered_readers` (ritsu/tests/support/readiness_batch.rs), `delayed_dispatch_cannot_wake_a_reused_descriptor` (ritsu/src/io/delayed.rs). `proto`: `a_duplicate_of_a_dropped_source_wakes_nobody` (ritsu-core-proto/tests/counters.rs). **New core:** `stale_native_batch_cannot_wake_reregistered_readers`, `delayed_dispatch_cannot_wake_a_reused_descriptor` (ritsu-core-proto/src/driver_tests.rs) | covered |
| [tokio#8706](https://github.com/tokio-rs/tokio/pull/8706) | A replaced waker is dropped under the lock of the driver | `proto`: so was the waker of a forgotten waiter: `a_forgotten_waiter_that_fails_does_not_poison_the_lock` (ritsu-core-proto/tests/readiness.rs). `ritsu` drops them after unlocking (ritsu/src/io/edge.rs). **New core:** The `proto` test named here passes | fixed here |
| tokio [2026-0386](https://rustsec.org/advisories/RUSTSEC-2026-0386.html), [async-io#142](https://github.com/smol-rs/async-io/pull/142), [polling#123](https://github.com/smol-rs/polling/pull/123) | Safe constructor takes a raw descriptor; a late drop removes the next one | Constructors ask for `AsFd`. `an_evicted_wrapper_cannot_remove_the_next_owner` (ritsu/src/io/worker_tests.rs), `a_descriptor_that_lives_on_can_be_watched_again` (ritsu-core-proto/tests/sockets.rs). **New core:** `Async::new` asks for `AsFd`. `an_evicted_wrapper_cannot_remove_the_next_owner` (ritsu-core-proto/src/driver_tests.rs), `registering_the_same_descriptor_cannot_redirect_a_waiter` (ritsu-core-proto/tests/sockets.rs) | covered |
| [tokio#6329](https://github.com/tokio-rs/tokio/pull/6329), [tokio#6134](https://github.com/tokio-rs/tokio/pull/6134) | A failed registration leaves an entry | `ritsu` publishes after the call to the kernel succeeded (ritsu/src/io/linux.rs `insert`), `proto` removes the entry (ritsu-core-proto/src/driver.rs `add`). **New core:** Read: `add` of ritsu-core-proto/src/driver.rs removes the entry if the registration fails. `a_source_that_cannot_be_watched_is_an_error`, `a_waker_that_panics_at_a_refused_source_harms_nobody_else` (ritsu-core-proto/tests/sockets.rs) show that the source and others stay usable | covered |
| used up token numbers | Running out of numbers poisons the driver | `proto`: numbers start again, `sources_can_be_added_after_the_last_number` (ritsu-core-proto/src/driver.rs). `ritsu`: `epoll token exhaustion` in ritsu/src/io/linux.rs is an error. **New core:** The tests named here pass, and `a_source_without_a_slot_is_an_error` (ritsu-core-proto/src/driver.rs) | fixed here |
| tokio [2023-0005](https://rustsec.org/advisories/RUSTSEC-2023-0005.html) | `unsplit` joins halves and breaks `Pin` | Halves belong to sockets, nothing is pinned. `reunite` compares with `Arc::ptr_eq`. **New core:** Read again: `reunite` of ritsu-core-proto/src/split.rs compares with `Arc::ptr_eq`. `reunite_and_forget_keep_writes_open` (ritsu-core-proto/tests/split.rs) | not applicable |
| mio [2020-0081](https://rustsec.org/advisories/RUSTSEC-2020-0081.html), miow [2020-0080](https://rustsec.org/advisories/RUSTSEC-2020-0080.html), net2 [2020-0078](https://rustsec.org/advisories/RUSTSEC-2020-0078.html), socket2 [2020-0079](https://rustsec.org/advisories/RUSTSEC-2020-0079.html) | `SocketAddr` is cast to `sockaddr` | Addresses go through std and rustix, no cast in the crates. Locked mio 1.2.6 and socket2 0.6.7 are fixed. **New core:** Read again: no cast of an address in the sources of `proto` | not applicable |
| tokio [2023-0001](https://rustsec.org/advisories/RUSTSEC-2023-0001.html), mio [changelog](https://github.com/tokio-rs/mio/blob/master/CHANGELOG.md), named pipe use after free | Named pipes on Windows: remote clients, use after free | No named pipe API. **New core:** Read again: no named pipe in `proto` | not applicable |
| [mio#1497](https://github.com/tokio-rs/mio/pull/1497), signal-hook [changelog](https://github.com/vorner/signal-hook/blob/master/CHANGELOG.md), `pipe::register_raw` close-on-exec | A child process inherits a descriptor | Linux sets `CLOEXEC` in the creating call. macOS needs a second call for sockets and kqueue, so a process that starts in between inherits it (ritsu/src/io/kqueue.rs `socket`, ritsu-core-proto/src/unix.rs `stream`). **New core:** Still open: ritsu-core-proto/src/unix.rs `stream` and the event queue of ritsu-core-proto/src/sys/kqueue.rs set the flag in a second call | open |
| mio [changelog](https://github.com/tokio-rs/mio/blob/master/CHANGELOG.md), `WSA_FLAG_NO_HANDLE_INHERIT` | A child process inherits a socket on Windows | Sockets on Windows come from std and async-io. **New core:** `proto` uses the sockets of `ritsu` on Windows | not applicable |

### Buffers and io_uring

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| rio [2020-0021](https://rustsec.org/advisories/RUSTSEC-2020-0021.html), [tokio#7983](https://github.com/tokio-rs/tokio/pull/7983) | The kernel writes to a buffer, or keeps a file, after cancellation | The operation owns both until its completion: `lost_reply_cannot_recycle_a_kernel_owned_lease`, `native_reaper_closes_descriptor_after_abandoned_reply`, `stale_batch_cannot_retire_a_reused_slot` (ritsu/src/uring/owner.rs). `proto` has no io_uring. **New core:** Read: the feature `uring` of `proto` only turns on that of `ritsu` | covered |
| [tokio#8566](https://github.com/tokio-rs/tokio/pull/8566), [tokio#8779](https://github.com/tokio-rs/tokio/pull/8779) | A waker that panics breaks the io_uring driver | `panicking_pool_waiter_cannot_strand_other_flights` (ritsu/src/uring/owner.rs), `callback_panics_cannot_abort_later_file_receipts` (ritsu/tests/files.rs) | covered |
| std [CVE-2021-28875](https://nvd.nist.gov/vuln/detail/CVE-2021-28875), [tokio#3428](https://github.com/tokio-rs/tokio/pull/3428) | A reader reports more bytes than it wrote | `malformed_count_never_exposes_spare_capacity_as_initialized` (ritsu/src/files.rs), `no_read_sees_bytes_of_an_earlier_one` (ritsu/src/io/append.rs), `invalid_and_zero_counts_cannot_advance` (ritsu/tests/transfer.rs) | covered |
| [mio#747](https://github.com/tokio-rs/mio/pull/747) | Vectored buffer type is unsound | Vectored calls take `IoSlice` of std | not applicable |
| [tokio#4428](https://github.com/tokio-rs/tokio/pull/4428), [tokio#6080](https://github.com/tokio-rs/tokio/pull/6080), [tokio#8574](https://github.com/tokio-rs/tokio/pull/8574) | `take` trusts the inner reader or overflows, a relative seek over a buffer overflows | No `take` adapter, and `BufReader` cannot seek | not applicable |
| [tokio#8494](https://github.com/tokio-rs/tokio/pull/8494) | A buffer of capacity 0 looks like the end of the stream | `BufReader::with_capacity` returns an error (ritsu/src/io/buffered.rs) | covered |
| [tokio#8277](https://github.com/tokio-rs/tokio/pull/8277) | The completion queue overflows | The ring gets new entries only up to `depth` unfinished ones (ritsu/src/uring/refill.rs `fill`), and it has at least `depth` entries (ritsu/src/uring.rs). The kernel makes the completion queue twice as large. Read, no test | covered |

### Time

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| tokio [2026-0384](https://rustsec.org/advisories/RUSTSEC-2026-0384.html), [tokio#3229](https://github.com/tokio-rs/tokio/pull/3229), [tokio#8252](https://github.com/tokio-rs/tokio/pull/8252), [tokio#8550](https://github.com/tokio-rs/tokio/pull/8550) | Cancelling a timer races with firing it | `ritsu`: `Interval` makes a new `Timer` for each tick, and timers are removed under the lock that fires them: `cancellation_or_expiration_owns_the_observer_once` (ritsu/loom/tests/deadline.rs) (model of the queue). `proto`: `a_timer_is_fired_or_cancelled_and_leaves_no_count` (ritsu-core-proto/tests/timers_loom.rs) (model of the timer store). **New core:** The `proto` test named here passes | covered |
| [tokio#8552](https://github.com/tokio-rs/tokio/pull/8552) | A waker is dropped under the lock of the timers | `ritsu`: `hostile_wakers_stop_neither_the_owner_nor_other_timers` (ritsu/src/io/deadline_tests.rs). `proto`: ritsu-core-proto/src/timers.rs drops wakers after unlocking. **New core:** A model: `dropping_a_waker_can_cancel_another_timer` (ritsu-core-proto/tests/timers_loom.rs). `hostile_wakers_stop_neither_the_owner_nor_other_timers` (ritsu-core-proto/src/driver_tests.rs) | covered |
| [tokio#3551](https://github.com/tokio-rs/tokio/pull/3551), [tokio#4495](https://github.com/tokio-rs/tokio/pull/4495), [tokio#6487](https://github.com/tokio-rs/tokio/pull/6487), [tokio#6612](https://github.com/tokio-rs/tokio/pull/6612), [tokio#8385](https://github.com/tokio-rs/tokio/pull/8385), [tokio#8497](https://github.com/tokio-rs/tokio/pull/8497), [async-io#87](https://github.com/smol-rs/async-io/pull/87), [polling#71](https://github.com/smol-rs/polling/pull/71), [crossbeam#798](https://github.com/crossbeam-rs/crossbeam/pull/798), [parking_lot#111](https://github.com/Amanieu/parking_lot/pull/111), mio [changelog](https://github.com/tokio-rs/mio/blob/master/CHANGELOG.md), `Duration::MAX` | A long duration overflows and panics | `ritsu`: `the_farthest_deadline_neither_fires_nor_delays_others` (ritsu/tests/timer_edges.rs). `proto`: `sleep`, `Scope`, alarms and the watchdog panicked: `a_time_without_an_end_is_no_failure` (ritsu-core-proto/tests/runtime.rs). **New core:** `the_farthest_deadline_neither_fires_nor_delays_others` (ritsu-core-proto/src/driver_tests.rs), `a_timeout_near_the_last_instant_saturates` (ritsu-core-proto/src/time.rs) | fixed here |
| [tokio#3069](https://github.com/tokio-rs/tokio/pull/3069) | A short sleep is lost or early | `timers_never_fire_early_and_none_is_forgotten` (ritsu-core-proto/tests/ritsu_sockets.rs). `ritsu`: `the_farthest_deadline_neither_fires_nor_delays_others` (ritsu/tests/timer_edges.rs) waits for a short timer next to far ones. **New core:** The `proto` test named here passes, and `many_timers_fire_in_time` (ritsu-core-proto/tests/net.rs) | covered |
| tokio-util [#6752](https://github.com/tokio-rs/tokio/pull/6752), tokio-util [#8274](https://github.com/tokio-rs/tokio/pull/8274), tokio-util [#8320](https://github.com/tokio-rs/tokio/pull/8320) | `DelayQueue` misses a wake | No such queue. **New core:** Read again: `proto` has no such queue | not applicable |

### Processes, signals and files

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| std [CVE-2024-24576](https://nvd.nist.gov/vuln/detail/CVE-2024-24576), std [CVE-2024-43402](https://nvd.nist.gov/vuln/detail/CVE-2024-43402) | Arguments of batch files are not escaped on Windows | The process API is only built on Unix, and it wraps `std::process::Command`. **New core:** `proto` builds the same ritsu/src/process.rs, on Unix only | not applicable |
| [tokio#2823](https://github.com/tokio-rs/tokio/pull/2823) | A killed child stays a zombie | `many_dropped_children_are_all_reaped` (ritsu/tests/cases/process.rs). A child reaped elsewhere gets no signal: `a_child_reaped_elsewhere_is_never_signalled` (ritsu/src/process.rs). **New core:** Both tests also run on `proto`, which builds the same files (ritsu-core-proto/tests/process.rs) | covered |
| [tokio#7494](https://github.com/tokio-rs/tokio/pull/7494) | A pidfd that is ready too early causes a panic | `a_descriptor_is_used_and_replaced_if_it_reports_too_early` (ritsu/src/process.rs), Linux only. **New core:** The same test runs on `proto`, in the Linux job | covered |
| [tokio#4315](https://github.com/tokio-rs/tokio/pull/4315) | The output pipe closes before the child has ended | ritsu/src/process.rs `wait_with_limited_output` closes stdin, reads both pipes at once to their end, then waits for the exit. **New core:** Read again: `proto` builds the same file | covered |
| [signal-hook#148](https://github.com/vorner/signal-hook/pull/148), [signal-hook#200](https://github.com/vorner/signal-hook/pull/200) | Signal pipe closed twice, or a race at its end | Bug inside the dependency. Locked signal-hook 0.4.6 is newer than both fixes. **New core:** `proto` builds ritsu/src/signal.rs with the same locked signal-hook | not applicable |
| std [CVE-2022-21658](https://nvd.nist.gov/vuln/detail/CVE-2022-21658), remove_dir_all [2023-0018](https://rustsec.org/advisories/RUSTSEC-2023-0018.html), tempfile [changelog](https://github.com/Stebalien/tempfile/blob/master/CHANGELOG.md), race, `remove_dir_all` | Recursive delete or a temporary file follows a planted link | No recursive delete and no temporary file API. **New core:** Read again: no such API in `proto` | not applicable |
| std [CVE-2025-11233](https://nvd.nist.gov/vuln/detail/CVE-2025-11233) | Path separators on Cygwin | Cygwin is not a [supported platform](platforms.md). **New core:** Not a matter of the core | not applicable |

### Starvation and resources

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| [tokio#4624](https://github.com/tokio-rs/tokio/pull/4624), [tokio#5686](https://github.com/tokio-rs/tokio/pull/5686), [tokio#5712](https://github.com/tokio-rs/tokio/pull/5712), [tokio#1905](https://github.com/tokio-rs/tokio/pull/1905) | A task or branch that is always ready starves others | `six_hot_peers_do_not_starve_a_new_task_or_revive_retired_wakers` (ritsu/tests/stealing.rs), `self_waking_root_and_nested_tick_do_not_starve_peers` (ritsu/tests/dispatch.rs), `a_stream_that_is_always_ready_leaves_a_turn_to_the_neighbour` (ritsu-core-proto/tests/budget.rs). **New core:** `a_stream_that_is_always_ready_leaves_a_turn_to_the_neighbour` (ritsu-core-proto/tests/budget.rs), `six_hot_peers_do_not_starve_a_new_task_or_revive_retired_wakers` (ritsu-core-proto/tests/limit.rs), `a_task_queued_during_a_long_poll_is_rescued` (ritsu-core-proto/tests/runtime.rs). `self_waking_root_and_nested_tick_do_not_starve_peers` also passes on the `LocalExecutor` of `proto`, in ritsu-core-proto/tests/local_compat.rs. Every use of a source takes a unit of the budget (ritsu-core-proto/src/source.rs), read; no test floods an accept loop | covered |
| [tokio#8532](https://github.com/tokio-rs/tokio/pull/8532) | A shard of the blocking queue starves | One queue for each class, first in, first out (ritsu/src/blocking/elastic_steps.rs `take_job`) | not applicable |
| [tokio#8562](https://github.com/tokio-rs/tokio/pull/8562) | A rejected job of the blocking pool is dropped under the lock | The job is dropped after the guard of the state (ritsu/src/blocking/shared.rs `admit`). Read, no test | covered |
| tokio-rustls [2020-0019](https://rustsec.org/advisories/RUSTSEC-2020-0019.html) | TLS buffers input without a limit | Outside the three crates, read in ritsu-tls: `Session::feed` processes each read of at most 18 KiB, and the stream reads again only after the plaintext is taken (ritsu-tls/src/stream.rs, wire.rs). No test | covered |
| async-std [2025-0052](https://rustsec.org/advisories/RUSTSEC-2025-0052.html) | Unmaintained | Not a dependency | not applicable |

### Dependencies and std

| Source | Mechanism | In Ritsu | Verdict |
| --- | --- | --- | --- |
| bytes [2026-0007](https://rustsec.org/advisories/RUSTSEC-2026-0007.html), slab [2025-0047](https://rustsec.org/advisories/RUSTSEC-2025-0047.html), crossbeam-utils [2022-0041](https://rustsec.org/advisories/RUSTSEC-2022-0041.html) | Overflow in `reserve`, wrong bounds check, alignment of 64-bit atomics | Locked bytes 1.12.2, slab 0.4.12 and crossbeam-utils 0.8.23 are fixed | not applicable |
| crossbeam-epoch [2026-0204](https://rustsec.org/advisories/RUSTSEC-2026-0204.html) | Formatting a null pointer reads it | Not in a lock file | not applicable |
| rustix [2026-0486](https://rustsec.org/advisories/RUSTSEC-2026-0486.html), rustix [GHSA-c827-hfw6-qwvm](https://github.com/bytecodealliance/rustix/security/advisories/GHSA-c827-hfw6-qwvm), rustix [GHSA-f5c4-f93f-qm56](https://github.com/bytecodealliance/rustix/security/advisories/GHSA-f5c4-f93f-qm56), rustix [GHSA-86qc-xh4f-cmm7](https://github.com/bytecodealliance/rustix/security/advisories/GHSA-86qc-xh4f-cmm7), rustix [GHSA-2q8x-hw2c-gjj5](https://github.com/bytecodealliance/rustix/security/advisories/GHSA-2q8x-hw2c-gjj5) | Extended attributes, `Dir`, fd sets, clocks and futex wrappers | Locked rustix 1.1.7 has all fixes | not applicable |
| std [CVE-2018-25008](https://nvd.nist.gov/vuln/detail/CVE-2018-25008), std [CVE-2020-36317](https://nvd.nist.gov/vuln/detail/CVE-2020-36317), std [CVE-2020-36318](https://nvd.nist.gov/vuln/detail/CVE-2020-36318), std [CVE-2021-28876](https://nvd.nist.gov/vuln/detail/CVE-2021-28876), std [CVE-2021-28877](https://nvd.nist.gov/vuln/detail/CVE-2021-28877), std [CVE-2021-28878](https://nvd.nist.gov/vuln/detail/CVE-2021-28878), std [CVE-2021-28879](https://nvd.nist.gov/vuln/detail/CVE-2021-28879), std [CVE-2021-31162](https://nvd.nist.gov/vuln/detail/CVE-2021-31162), std [CVE-2015-20001](https://nvd.nist.gov/vuln/detail/CVE-2015-20001) | Unsound or panic-unsafe std collections | Fixed in std. The measured toolchain is Rust 1.101, the manifests state no minimum version | not applicable |

## Unsafe code of the task path in the new core

Read on 2027-01-02 at `b9519326`: `task.rs`, `task/`, `state.rs`, `local.rs`, `slab.rs`,
`runtime.rs` without its builder, `runtime/queue.rs`, `runtime/lookout.rs`,
`runtime/patrol.rs`, `closing.rs`, `closing_steps.rs`, the task limit in
`scope.rs` and the choice of a queue in `place.rs`. No memory safety defect was
found. The [later review](#changes-from-b9519326-to-b49c2505) covers what
changed since. The scheduler has no unsafe code. The path has three unsafe places, and
none rests on reading alone.

| Place | Needs | Who keeps it | Checked by |
| --- | --- | --- | --- |
| `unsafe impl<T: Send> Sync for Cell<T>` (task/cell.rs) | At most one `Owned` for a cell at a time | task/rights.rs makes each one right after the operation on the word that hands the cell over, and gives it up before the next | [task_rights](../crates/ritsu-core-proto/proofs/task_rights.rs) proof, under sequential consistency and with a model of the cell and the atomic; `scripts/rights-proof.py`; tests/rights.rs, tests/task_loom.rs, tests/task_history.rs; Miri |
| `&mut *value` in `Owned::with` (task/cell.rs) | The same, and the cell outlives the access | `with` borrows the right exclusively, and the right borrows the cell | The same |
| `Pin::new_unchecked` (task.rs) | The future is never moved, and is dropped where it is | `clear_future` assigns over it; `take` moves a stage only once it holds an output; no reference to the future leaves the closure | [Kani harness](../crates/ritsu-core-proto/src/task/kani_pin.rs) for one owner, two polls and one drop, without a handoff or a panic. A handoff between workers and a panicking destructor are only sampled, by Miri on tests/runtime.rs, among them `a_future_that_borrows_from_itself_moves_between_workers`. No proof covers them |

Outside this path the crate has one more unsafe call, `kevent` in
sys/kqueue.rs, which has native tests and review only, and a raw waker in a test
of room.rs.

The other questions of the review:

- **A right used twice.** `begin` takes the right with a compare and swap, and a
  `Runnable` cannot be copied. A state that should not be ends the process.
- **Wrap of a counter.** The word of a task holds bits and no count. A late
  wake of a finished task finds DONE. One limit is not checked: a list of tasks
  numbers them with `u32`, where `u32::MAX` also means "not listed", and the
  proofs of `admit` and `pin_member` ask for fewer entries than that. It takes
  2^32 live tasks of one worker.
- **A panic.** The future is destroyed under `catch_unwind`, and the assignment
  still leaves an empty stage. The callback `finished` of the scheduler runs no
  code of a user. Reading only: a panic there is a fault of this crate.
- **Memory order.** Every operation on the word of a task is SeqCst. The number
  of a task in its list is Relaxed and reaches a worker through the lock of its
  queue.
- **Pinned tasks.** Only their worker runs and destroys them, which the number
  of a local task in `local.rs` relies on. No proof covers the routing; tests in
  tests/runtime.rs and tests/limit.rs do.

## Changes from `b9519326` to `b49c2505`

A second reader, who wrote none of it, read the change of
`ritsu-core-proto/src`: the alarm look (`runtime/alarm_look.rs`,
`runtime/lookout.rs`, `driver.rs`), the removal of the held call
(`runtime.rs`, `duty.rs`, `marks.rs`), the reused steal buffer (`runtime.rs`,
`runtime/queue.rs`), and comments and tests elsewhere.

No unsafe block and no atomic operation of the product code is new or changed.
Apart from the finding below, reading found no memory safety defect, double
poll, use after retirement or new queue that a peer can grow without limit.
These are readings, not proofs.

### The alarm look

**Open: a timer can wait although a worker sleeps.** Medium. The lookout keeps
the next deadline as covered also while it does not wait, for example while it
calls a timer waker. A later timer then calls no sleeper. The record must be
stale: its timer was cancelled, or fired without an event wait taking the cover
over. The first version of the test left that timer armed, and the third timer
fired: the event wait for the second one had replaced the record. If the waker
blocks and the worker that added the later timer stays in a long turn, the other workers
sleep on and the timer does not fire. At `b9519326` every first timer of a
store called one. It lasts until the waker returns or a worker parks, and a
long batch of wakers opens the same window for its duration. It needs a program
whose waker is slow or blocks; a remote peer cannot choose that.
`a_blocked_alarm_callback_keeps_later_timers_from_calling_a_sleeper`
(ritsu-core-proto/tests/lookout.rs) shows it with the shared event queue and the
adaptive lookout: the timer of 20 ms had not fired after 1 s, and had fired
without the pending deadline. With the call restored in `Driver::alarm` for a
run, the first case fired too. A repair is not part of this review. The record
should count as cover only while the lookout waits for it.

### Open, not shown by a test

- **Timer batches in a row.** Schedule: every worker is in a turn; the lookout
  takes a due deadline and calls its wakers, which run past the next deadline;
  it takes that one before it checks whether its look is due. While each batch
  outlasts the gap to the next armed timer there is no look. It ends when the
  live timers run out or a worker takes the event role. One long batch is
  recorded by `a_due_timer_batch_delays_shared_help_beyond_one_callback_budget`
  (ritsu-core-proto/src/runtime/lookout.rs); batches in a row are not tested.
- **Detach under the lookout gate.** Schedule: many timers share a deadline;
  the lookout, or a worker at the end of its event wait, detaches them all
  under the gate, and every event wait and first timer of a store waits for it.
  The length is the number of live timers. Not measured.

### Dropped suspicions

- A later timer of a store calls nobody: `Timers::add` takes a place in the
  count only for an empty store, and such a timer is the first one.
- A second event wait trips the assertion of `begin_event_wait`: a wait in the
  shared queue needs the event role.
- Wakers that the end of a wait collects are left: `has_events` counts them.
- A waker that panics ends the lookout: `task::deliver` contains each call.
- A deadline that only the lookout knows is lost at its stop: it stops after
  every worker has left, or closes the drivers, which wakes their timers. A
  pending request is [not an obligation across shutdown](task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base).
- The reused steal buffer changes the counts: the `keep` of the locked queue,
  like its `haul`, adds to the queue and drops the same mark, and the guard
  writes both lengths when it is released. The queue proof states that `half`
  with `take_into` keeps the same tasks.
- `deliver` finds no current worker and panics: only the loops of a worker
  call it, before `run_worker` clears the slot. A nested `block_on` that
  clears it for a while runs no such loop.

Of the tests and proofs that changed, the removed lines were read: assertions
moved with the removed code or shrank only under Miri. Added tests were not
reviewed.

### What a later change makes stale

The Git blob of each file names what was read:

| Area | Files and blobs | Read again after |
| --- | --- | --- |
| Alarm look and event wait | `runtime/lookout.rs` b04c1a1a, `runtime/alarm_look.rs` 4d8ea783, `driver.rs` cedb6097 | any change of the sleep path; the finding too |
| Wake, offer, steal, queues | `runtime.rs` 671d650f, `runtime/queue.rs` ba9ec5f6, `duty.rs` 4daaf997, `marks.rs` 8a4aa542 | any change of the task, queue or readiness path; the dropped suspicions about sleeping too if the park changes |
| Unsafe code of the task path | `task.rs` 6a38a542, `task/cell.rs` 9d8135ec | only a change of these files or of `task/` |

Not covered: the Linux split wait (`few-cpus`) and epoll ran no test here, and
Miri and loom run in CI only.

## Miri

`scripts/check.sh miri-proto` runs both borrow models. Since 2027-01-02 it also
runs the unit tests of the crate, tests/limit.rs, tests/readiness.rs,
tests/readiness_check.rs, and from the files with sockets the tests that pass.
One of them forgets two futures and runs without the leak check. Reduced counts under `cfg(miri)` are
in the tests. Left out, as seen with the nightly of 2026-12-28 on the Linux
target:

| Left out | Why |
| --- | --- |
| Unit tests `source::polling::attempt_tests` (9) | Miri does not support the `EPOLLPRI` flag of `epoll_ctl` |
| Unit tests `process::tests` (3) | No `posix_spawn_file_actions_adddup2` or `waitpid` |
| Unit test `unix::receiver_pressure_is_not_a_sender_drain` | `socketpair` of datagrams is unsupported |
| Unit test `io::socket_builder`, all of tests/socket_builder.rs and most of tests/split.rs | Miri does not accept an `ioctl` call that they make |
| The other socket tests of tests/sockets.rs, net.rs, split.rs, hostile_wakers.rs and inspect.rs | The `EPOLLPRI` flag, that `ioctl`, or Unix sockets |
| Two tests of tests/ritsu_sockets.rs with connections | No `ppoll` |
| Two tests of tests/ritsu_sockets.rs that end a runtime with waiting sockets | Threads of `ritsu` are still there when the test process ends |
| `a_waker_that_blocks_does_not_hold_a_ready_task`, `a_waker_that_blocks_does_not_hide_other_tasks` (ritsu-core-proto/tests/net.rs) | They judge real durations, and fail on the clock of Miri |
| `shutdown_drains_tasks_but_not_the_bytes_of_a_queued_job` | The idle threads of the shared pool outlive the test |

So Miri runs two tests that open a socket, both about errors. Readiness from
the kernel, connections and child processes have no Miri run. Test files that
`miri-proto` does not name were not tried here.

## Limits

- This is a comparison with known bugs, not a search for new ones. Tests show
  the cases they run, not the absence of a race.
- Not read in full: `pipe`, `priority`, `actor`, `many` and `fair` channels,
  `sync/groups.rs`, `sync/phaser.rs`, `supervisor.rs`, `join_set.rs`, `sim`, the
  fallback backend on Windows, and in `proto` `duty.rs` and `marks.rs`. The
  recheck of the new core also read `source/key.rs` and the registration in
  `driver.rs`; the [task path](#unsafe-code-of-the-task-path-in-the-new-core)
  was read later.
- The changelogs of io-uring and tokio-uring were not read.
- Fixes of hangs without a described mechanism have no verdict, for example
  tokio #1892, #4867, #8057 and #8408, event-listener #139, async-executor #136
  and #147, and the fixes in the changelog of blocking.
- `ritsu-compat` has no unsafe code and no queue or timer of its own. Its
  counter of tasks ends with an error:
  `exhausted_ids_preserve_live_tasks` (ritsu-compat/src/hyper.rs).
- In `proto`, with 2^24 live sources, adding another returns an I/O error
  until a slot is freed. A source number repeats after 2^40 others, so an event
  that a worker keeps for that long can cause a try for nothing. 2^27 events
  during one attempt look like none.
- A program can still choose unbounded memory: `channel::unbounded`,
  `Command::output`, or a timer for each peer. Limits for each client are
  [planned](plan.md).

The [design review](security-design.md) lists the defects of `proto` found after this
comparison, and what a program has to do itself.

## Repeat the search

Advisories, at commit `a55cc7fefab101e5223852f9110e3f61692a139b`:

```sh
git clone https://github.com/rustsec/advisory-db
cd advisory-db
ls crates | grep -E '^(tokio|mio|bytes|async-|smol|blocking|polling|event-l|concurrent-|crossbeam)'
ls crates | grep -E '^(futures|parking_lot|lock_api|slab|socket2|net2|io-uring|rio|signal-|tempfile|rustix)'
grep -rlE 'use-after-free|thread-safety|double.free' crates rust
```

GitHub advisories, for each repository of the crates above:

```sh
gh api repos/tokio-rs/tokio/security-advisories --paginate
```

Changelogs, each `CHANGELOG.md` or `NEWS` of the default branch, read where a line matches:

```sh
grep -niE 'sound|race|use.after|lost|wake|deadlock|hang|leak|overflow|panic|double|stale|starv|unbounded|cloexec|inherit|uninit|drop' CHANGELOG.md
```

The seven lock files (216 packages) were compared with the same commit of the
database and none has an affected version. CI repeats that with cargo-deny, see
[scripts/deny.sh](../scripts/deny.sh).
