# Public core rehearsal: contracts and replay

This is step 1 only. The fixed core and its evidence remain in the branch
until the [coverage review](task-core-swap-checks.md#coverage-to-carry-over).
The measured implementation is the shared prototype at `a7e91fa6`; matching
its scheduler loop does not establish public per-operation costs.

## Decisions carried into the public API

- [Connection ownership](accept-scope.md): no default scope or hard lifetime
  at accept. Detached work is independent. HTTP/1 `max_connection_age` stays
  one hour and governs reuse, not an active exchange.
- [Reserved seats](task-core-stage2.md#owner-decision-capacity-handoff): the
  existing fallible `spawn` (`try_spawn` in the policy) returns `Full` with
  the original unpolled future if all capacity is occupied or reserved. A
  notified waiter can claim or release only its reservation. The old advisory
  trial is no longer wired; its fixed-core implementation remains as evidence.
- `spawn_on`, `spawn_preferred` and Hyper `on_worker` validate the index but
  otherwise submit to the runtime, not an identified thread. A bad index
  rejects the future (the Hyper adapter counts the rejection).

## Tests and changed assertions

| Fixed evidence | Public or moved successor and changed property |
| --- | --- |
| `process::finished_children_let_the_reactor_stop` | `finished_children_release_their_piped_input`: both children still finish while their handles are alive; check that both input handles have been cleared. Stopping the process-wide reactor is not a contract of the replacement. The separate driver census checks descriptor release. |
| `signal::dropped_listeners_let_the_reactor_stop` | `a_new_listener_receives_after_the_previous_owner_exits`: actually arm the old listener, drop it and its local driver, then receive on a new listener. It no longer checks stopping a process-wide reactor. |
| `transfer::vectored_stream_and_eof_keep_exact_prefix` | Keep the exact vectored read, EOF, progress and prefix assertions under a private driver. `drivers_release_every_descriptor_and_surviving_sockets_can_move` covers the resource assertion formerly made through the fixed reactor stop hook. |
| CI selection: macOS fan-out and H2 pipeline | Cover the retained fixed macOS proof-input path. The proof matcher conservatively follows `mod.rs` through to the H2 test pipeline, so an edit there must select both proof suites. |
| Moved scope `accepted_return_ends_a_detached_child` | Use the shared test crate's `oneshot` import so all-target Clippy can compile the unchanged test in both model shells. |
| `stream`, `time`, `supervisor` cleanup calls | Keep the stream, rate, grace period and result assertions. Poll the manually cancelled stream read under an owned driver. An old test cleanup call is not a test of the new process queue lifetime. |
| `fixed/clock_shutdown.rs::shutdown_and_concurrent_restart` | `private_clock_retirement_preserves_the_primary_panic` retains the exact primary-panic assertion; `concurrent_private_clocks_start_and_finish` checks repeated independent clock life cycles. No stop/refusal protocol exists for the process queue as it did for the fixed timer thread. |
| `fixed/driver_timer_thread.rs::an_owner_needs_no_timer_thread_and_falls_back_to_it` | `shared_runtime_setup_refuses_descriptor_exhaustion_without_leaking`: test timers with both compatibility spellings, `EMFILE` at 0–2 free descriptors, no partially retained descriptor, existing timer service, shutdown and restart. Failure to allocate a runtime queue now reports an error instead of falling back. The signal self-pipe test still checks exactly `EMFILE`. |
| `fixed/io_driver_shutdown.rs::drivers_keep_the_watchdog_and_release_everything` | `drivers_release_every_descriptor_and_surviving_sockets_can_move`: preserve exact before/after equality over 100 lifetimes and the socket exchange after owner exit. There is no fixed watchdog to stop independently. |
| Stress adapter and `runtime::check_capacity` | Require native polling under both driver spellings. Still fill the exact capacity and check refusal through every valid index, now after filling the shared stock. |
| Stress `idle_connections_and_driver_restarts` | Keep the latest-waker, bytes and EOF assertions and parallel seeded workers. Arm the reads in a runtime and shut it down concurrently; exercise transfer out of a closing runtime instead of restarting the fixed process threads. |
| H2 Miri `miri_driver` | Drive the same three pipeline cases under a private local executor for the manual turns, with the same assertions and Miri leak checks. The soak fixture still checks descriptor return and now drops the private executor instead of stopping a watchdog. |
| Fixed `worker_park` blocking vacancy callbacks | `a_blocking_admission_waker_does_not_strand_another_task`: block a notified waiter, verify a remote wake runs the other admitted task before unblocking the callback, then reuse capacity. No assertion about the former pinned target or its OS park token. |
| `shutdown::an_abandoned_worker_is_reported_and_cleans_up_after_its_poll` | `an_abandoned_worker_is_reported_and_its_task_ends_after_its_poll` and `a_blocking_destructor_counts_as_running`: report the actual stuck worker and verify cleanup after release, without assigning its neighbours or assuming exactly three tasks stay on it. |
| Hyper `tasks_stay_on_the_chosen_worker` | `on_worker_uses_the_chosen_runtime_and_rejects_a_bad_index`; check runtime identity for both valid indices and rejection count for the invalid one. Public spawner rejection ownership also remains tested in `every_rejection_returns_the_unstarted_future`. |
| `contracts::default_slots_are_per_worker`, `outstanding::outstanding_tasks_are_counted_per_worker`, fixed `io_driver::workers_poll_by_default_and_a_plain_local_executor_does_not` | `default_slots_are_shared_across_workers` tests the 2,048 seats through one valid index, `indexed_submissions_are_counted_on_the_runtime_rolls` tests detach and exact listing on both rolls, and `both_driver_spellings_use_the_native_queue` tests compatibility spellings and the local driver. Neither index nor the `io_driver` argument isolates or selects a queue. |
| `builder::{thread_name_and_capacity_apply_to_every_worker,workers_do_not_steal_by_default}` and fixed `only_native_worker_drivers_poll_on_workers` | `thread_name_and_capacity_apply_to_the_runtime`, `another_worker_runs_work_queued_by_a_blocked_poll` and `drivers_release_every_descriptor_and_surviving_sockets_can_move`. The limits and event queue are shared; a blocked worker does not pin its neighbours. |
| `runtime::{saturated_owner_accepts_notifications_and_reuses_capacity,blocked_worker_loses_only_movable_jobs_and_regains_capacity,concurrent_movable_submissions_stay_where_they_start}` | `a_full_runtime_services_a_remote_wake_and_readmits_work`, `another_worker_runs_work_queued_by_a_blocked_poll`, `concurrent_submissions_survive_repeated_rescans`. Wakes reuse capacity, another worker helps, and all submitted IDs come back, without per-worker seats or thread affinity. `outside_submission_advances_the_home_cursor_once` checks listing, not where an assigned task executes. |
| `stealing::{a_saturated_worker_does_not_steal,stolen_task_resumes_and_drops_on_the_thief}` | `a_full_runtime_services_a_remote_wake_and_readmits_work` and `pinned_storage_keeps_its_address_until_drop`, plus moved task histories. Full admission cannot stop service; exclusive poll and stable addresses do not imply a permanent destination thread. |
| Fixed `worker_cleanup` variants that used `stolen_poll`, `stolen_pinned_storage_keeps_its_address_until_drop`, `dropping_a_group_retires_both_busy_and_queued_children_on_their_workers`, and `pending_cleanup_returns_capacity_before_the_unstarted_batch` | Their portable counterparts (`an_abort_during_the_last_poll_can_lose_to_ready`, `an_abort_during_a_poll_cleans_up_after_pending`, `a_cleanup_panic_after_an_abort_discards_ready`, `a_withdrawal_after_an_abort_discards_ready`, `a_caught_panic_is_reported_and_the_worker_goes_on`, `a_withdrawn_result_is_destroyed_where_it_ran`, `pinned_storage_keeps_its_address_until_drop`, `dropping_a_group_retires_busy_and_queued_children_once`, `each_cleanup_at_the_end_returns_its_place`) keep the cleanup and result assertions without destination charge or queue order. |
| Fixed spawn `a_slot_wakes_only_waiters_able_to_use_it`, `pinned_waiters_race_movable_ones_and_all_finish_in_place`, `a_steal_wakes_a_waiter_for_the_victim`, `repeated_returns_route_both_saturated_thieves_to_the_blocked_owner` | `waiters_of_every_kind_race_and_all_finish`, `an_immediate_spawn_cannot_take_a_reserved_seat`, `a_released_slot_wakes_the_oldest_waiter_and_a_dropped_one_passes_it_on`. There is one queue for waiting admission, and moving work returns no seat. |
| Fixed spawn `a_thief_stopped_inside_a_vacancy_callback_never_polls_its_new_job`, `abort_during_transfer_leaves_the_refilled_source_untouched`, `withdrawal_during_transfer_drops_the_body_with_an_escaped_abort_handle`, `shutdown_retires_sparse_admission_slots_after_steal_and_reuse` | `immediate_refusal_does_not_allow_another_poll`, `stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat`, `submissions_racing_shutdown_are_accepted_or_returned`, `a_bounded_shutdown_racing_submissions_drops_every_payload`, and the moved retirement checks. No source-refill window opens on a steal. Preserve no cancelled poll, exactly-once disposal and independence of the next seat owner. |
| Advisory `a_failed_attempt_keeps_its_place`, `panic_recovery_skips_a_ticket_rearmed_inside_its_own_callback`, `failed_release_observes_each_rearmed_ticket_once_in_order`, `failed_release_observes_the_latest_binding_inside_its_ticket_limit` | Public `an_immediate_spawn_cannot_take_a_reserved_seat` and `panicking_observers_cannot_strand_the_next_waiter`, plus the same-named moved `retry_tests` for rearm and binding. A failed callback refunds only a still-unclaimed reservation. It cannot advance the next waiter while the seat is held by a live task. |
| `cancelled_group_admission_can_refill_before_the_forwarded_retry` | `cancelled_group_admission_cannot_overtake_its_successor`: the destroyed unsubmitted body's reentrant spawn sees `Full`; the next waiter gets one wake and can claim the exact returned capacity. |
| Callback `a_release_during_registration_forwards_the_selected_retry`, `a_release_callback_can_refill_the_lane_after_the_old_join_settled`, `busy_abort_and_stale_wakes_preserve_the_result_and_refilled_inbox` | The public test now checks that the younger waiter hears of retirement, not a wake for an unavailable seat. Reentrant refills poll the selected submission rather than starting an unrelated one. Preserve result-before-capacity-callback, no stale wake or abort affecting the refill, and exact result/disposal assertions. |
| `busy_abort_and_stale_wakes_during_failed_cleanup` | The old assertion that neither secondary value was disposed by the capacity callback fails on the moving core. The public contract is cleanup of the original future before join, the first panic as the join cause, and exactly-once disposal, not delayed disposal of a secondary panic payload or a superseded ready value. The successor asserts the earlier retirement at the callback and keeps the cause, result, wake and exact lifetime checks. A hostile secondary destructor can delay publication in the replacement; this ordering difference is not a source-equivalent port. |

## Proof boundaries

The fixed executor and JoinSet receipt projections and the borrowed-event
cut still run their original positive and negative checks. Their retained
inputs are under `crates/ritsu/proofs/support/fixed/`. They do not prove the
moving-core adapters. The arena checker also checks the new adapter's
admission and join call sites; the generic `ReadySet` proof and moving task
checks cover separate parts of completion, not a combined public receipt
theorem. Retargeting the token and duty checks uses the source for the
prototype control they already check.

The HTTP/1 chunk round-trip harness timed out twice at 90 seconds when
batched on macOS; the isolated run verified the same 707 checks in 35.08
seconds and rejected its original mutation. The runner isolates only this
macOS harness, keeping the timeout, assertions, and negative control.

The full run also exposed the stale park and seat paths in the GenMC
extractor. It now reads the moved production source, and the extraction
test checks that each old mutation site occurs once. The source checks
list the retained fixed-only files and the exact temporary duplicate
pairs; their global warning and similarity limits are unchanged.

## Production text to remeasure

| Boundary | Public path compared with the measured prototype | Repeat through public `ritsu` |
| --- | --- | --- |
| Immediate submit → roll | `Runtime::spawn` / `Spawner::spawn` use `submit`, not the prototype's `spawn` / `admit` / `start` scope path. Both select a home once, use the same stock debit and allocate with `task::new`. The public path takes the worker lock and tests `is_open` **before** allocating/pinning the task so rejection can return `F`; the prototype allocates, enters an optional scope, then locks and admits the reference. Public headers use `limit: None`. | Spawn and join (outside and inside), burst/contended submit, first request after idle, protocol acceptance, memory/allocator counts and refusal under shutdown. The earlier public adapter incremented the outside home cursor twice; the new cursor regression excludes that layout change. |
| Wait → roll | `wait_with_body` retains one owned future while `retry_seat` acquires the production `Room` ticket; it calls `submit` with that permit, checking close before pinning. Reservation and callback refunds use the prototype bodies. Reentry and rejection instantiate public error/handle mapping. | Waiting submit, cancellation/refund, full-runtime overload and recovery. |
| Roll → first poll | `publish` is the measured tail of `start` split out: write `slot`, gain the probe, push under the queue lock, unlock and offer/tell. `Schedule`, `Shared::work`, `Runnable::run` and the execution right are the matched shared-arm paths. | Source equality does not prove code layout, contention cost under the changed lock extent, or unchanged wake tails. Pair the public burst, quota and help cells. |
| Poll → completion | `Task::finish`, `Running::end`, `Header::finished`, `Room::give_back_at`, and wake delivery are the shared candidate's bodies. The rehearsal's extra advisory fence, deferred wake and queue are gone. The result is installed and capacity returned before its observer sees completion; the join observer is called before capacity callbacks. An unclaimed *detached* result is dropped after those callbacks. | Panicking/blocked destructor and waker regression, cancellation and bounded shutdown. No inheritance of the fixed secondary-payload order. |
| Observing completion | `RemoteTask::poll` wraps `Handle` and maps the internal error to the public one. `JoinSet` uses `ReadySet<RemoteTask>` and a `Completion` waker on a live handle; public task groups keep a deque of the same wrappers. The adapters have different concrete call sites and generic instantiations from the prototype server. | Remote spawn+join, JoinSet and groups, abort/join, protocol handlers and connection drain. Include TCP/TLS/WS and Hyper H2 at their existing public replay gates. |

These are code and test dispositions, not timing verdicts. Use the fixed and
Tokio controls and the unchanged limits from the [gate](task-core-swap-checks.md).

## Public count gate

[Full Checks at `3ae9feab`](https://github.com/mkusaka/ritsu/actions/runs/53172017865/job/164656406434)
ran `counts` against public `ritsu` and failed the existing limits. These are
reported sizes and operation counts, not latency measurements or matched
candidate/control results. Keep the limits and use these cells to locate the
cost before changing the candidate or declaring the replacement ready.

| Cell | Observed | Limit |
| --- | ---: | ---: |
| Sleep future (bytes) | 88 | 80 |
| 1 KiB timeout future (bytes) | 1,088 | 1,080 |
| 1 KiB `spawn_wait` future (bytes) | 1,160 | 1,096 |
| 1 KiB shield future (bytes) | 1,168 | 1,104 |
| Local sleeping task, timer (bytes) | 319.452 | 314 |
| System calls per HTTP request | 7.200 | 6.8 |
| System calls per 1 ms sleep | 4.102 | 2.7 |

### Paired attribution and wrapper repair

Compare the present core at `e27fb6f3` and public Ritsu at `43cf6c08`
on the same four Linux ARM64 VM CPUs, using official Rust 1.101.0 and
separate release builds of `perf/baseline`'s `probe` and `counts` binaries.
Run `counts size` and `counts memory ritsu-local`. The layout dump uses
`RUSTC_BOOTSTRAP=counts cargo +1.101.0 rustc --release --locked --bin counts -- -Zprint-type-sizes`
only to report representation, not to measure time. For each syscall
cell, use the baseline's verified serial client and `probe ritsu sleep N`
or `probe ritsu http N`. Take three 500/1,000 operation differences per arm
and alternate arm order. Use `strace -ff -qq -ttt -yy` to split by worker,
lookout and main; identify the FD kind and match futex sleep/wake addresses.
These are traced calls and live allocations, not latency or CPU measurements.

| Cell | Present | Moving | Compact wrappers | Attribution |
| --- | ---: | ---: | ---: | --- |
| Sleep future, bytes | 80 | 88 | 72 | `Timer` was 48 → 56 bytes: the 40-byte registered alarm and its separate 16-byte deadline coexisted. Reuse the exact deadline already in the alarm key; `Timer` is now 40 bytes. |
| 1 KiB timeout, bytes | 1,080 | 1,088 | 1,072 | Same timer growth in `Limit::Running`. |
| 1 KiB `spawn_wait`, bytes | 1,096 | 1,160 | 1,096 | The indexed validation wrapped an 80-byte `retry_seat` coroutine which in turn suspended on `seat().await`; now suspend directly on the 32-byte room ticket and retain only the spawner reference and state. |
| 1 KiB shield, bytes | 1,104 | 1,168 | 1,104 | `shield` retains the same admission future before joining; its own 8-byte increment is unchanged. |
| Local timer task, live bytes | 311.450 | 319.452 | 303.452 | The sleeping task retains the larger timer future, not a larger waker or a new allocation. Compacting it removes 16 bytes per task. |
| System calls per 1 ms sleep | 2.246 | 4.448 | 4.708 | Local first-alarm attendance hands the event role to the peer: 1.996 worker futex calls, with one waiter and one waker at the same bell address. Both cores program timerfd once and wait once; there are also 0.208 extra worker epoll calls and 0.236 lookout futex calls replacing 0.244 old reactor epoll calls. No repeated timerfd/eventfd read or write. |
| System calls per HTTP request | 6.272 | 6.776 | 6.768 | Same local-alarm attendance induces 1.926 worker futex calls, plus 0.332 lookout futex calls; it replaces about one socket receive and 0.74 epoll waits on this host. One send per reply, no recurrent timerfd or eventfd calls. The x64 CI still missed 6.8 with 7.200. |

The first five rows are wrapper repairs; they do not change the measured
queue, keeper, wake or park cadence. The latter two are scheduler changes,
not a wider limit or a permanent design cost. The separate `exp/sleep-calls`
trial suppresses immediate attendance only for a worker's own alarm when
the adaptive lookout is active; outside calls and deadline rearming remain
unchanged. In a fresh three-round set it reduced sleep from 4.594 to 2.208
and HTTP from 6.692 to 5.352 calls, including worker futex reductions of
1.994 to under 0.01 and 1.948 to 0.042 respectively. The active worker can
park itself; if it stays busy, coverage now relies on the lookout's next
observation. That changes role handoff, CPU-idle behavior and possible
ready-to-poll tails, so blocked-worker, quota and protocol cells need replay.
No stage-1 CPU observation isolates this change. The trial is not part of
`exp/core-switch`.
