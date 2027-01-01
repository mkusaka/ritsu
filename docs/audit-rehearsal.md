# Runtime test handoff at stage 2

The [runtime audit](security-runtime.md) names the original cases. The following
are **not passes on the moved core**. Rehearse after `ritsu` selects that core:
run `cargo +stable test --locked ARGS -- NAME` from the root, substituting the
two columns below. Require one matching test, not just a successful exit. Paths
are relative to `crates/`. Run the ring rows on Linux with a working ring and
`RITSU_REQUIRE_URING=1`. Keep the local executor row until step 4 is decided.

The [step 1 branch](task-core-stage2.md) wires the new core, not the connection
scope. Its focused public tests cover advisory capacity retry and service
beside a blocked poll. They do not close the fixed-driver, native platform,
Miri or full security replay rows.

| File | Name | Args | Why the existing test stays |
| --- | --- | --- | --- |
| `ritsu-compat/src/hyper.rs` | `exhausted_ids_preserve_live_tasks` | `-p ritsu-compat --features hyper --lib` | The adapter allocates IDs above the scheduler. Keep its exhaustion check when worker selection goes away. |
| `ritsu/src/files.rs` | `malformed_count_never_exposes_spare_capacity_as_initialized` | `-p ritsu --lib` | File completion validates the returned count before exposing bytes, independent of task placement. |
| `ritsu/src/io/append.rs` | `no_read_sees_bytes_of_an_earlier_one` | `-p ritsu --lib` | Append storage owns initialization and reuse, not the readiness driver. |
| `ritsu/src/primitives.rs` | `delivery_drop_returns_a_credit_before_exposing_an_owned_permit` | `-p ritsu --lib` | Delivery and owned permits belong to the existing semaphore, not core admission. |
| `ritsu/src/uring/owner.rs` | `lost_reply_cannot_recycle_a_kernel_owned_lease` | `-p ritsu --features uring --lib` | The independent ring owner holds the lease until completion. |
| `ritsu/src/uring/owner.rs` | `native_reaper_closes_descriptor_after_abandoned_reply` | `-p ritsu --features uring --lib` | The ring reaper owns abandoned replies, not the replacement socket driver. |
| `ritsu/src/uring/owner.rs` | `panicking_pool_waiter_cannot_strand_other_flights` | `-p ritsu --features uring --lib` | The ring owner dispatches pool notifications for the outstanding flights. |
| `ritsu/src/uring/owner.rs` | `stale_batch_cannot_retire_a_reused_slot` | `-p ritsu --features uring --lib` | Ring flight IDs and batches are separate from readiness keys. |
| `ritsu/tests/dispatch.rs` | `self_waking_root_and_nested_tick_do_not_starve_peers` | `-p ritsu --test dispatch` | No prototype tick: runtime::enter parks the caller outside the worker, and spawn_local requires a worker. Run this on the stage 2 LocalExecutor; nested block_on is not an equivalent test. |
| `ritsu/tests/fanout.rs` | `stale_watch_input_retires_outside_the_lock_before_retry` | `-p ritsu --test fanout` | The watch channel retains its own lock and retry loop. |
| `ritsu/tests/future_set.rs` | `a_panicking_child_leaves_the_set_usable` | `-p ritsu --test future_set` | FutureSet polls its children itself, outside the task registry. |
| `ritsu/tests/future_set.rs` | `dropping_pending_set_isolates_each_child` | `-p ritsu --test future_set` | FutureSet owns the child destructors even when its parent task moves. |
| `ritsu/tests/observer_order.rs` | `broadcast_wakes_before_eviction` | `-p ritsu --test observer_order` | Broadcast owns eviction and notification order. |
| `ritsu/tests/primitives.rs` | `capacity_boundaries` | `-p ritsu --test primitives` | The semaphore defines zero and maximum capacity. |
| `ritsu/tests/primitives.rs` | `concurrent_grant_and_cancellation_conserve_capacity` | `-p ritsu --test primitives` | The semaphore accounts for grants racing cancelled acquisitions. |
| `ritsu/tests/primitives.rs` | `granted_credit_skips_cancelled_waiters_and_cannot_be_stolen` | `-p ritsu --test primitives` | Semaphore waiter order is independent of runnable order. |
| `ritsu/tests/sync.rs` | `a_forgotten_guard_is_reported_by_every_unlocked_accessor` | `-p ritsu --test sync` | Lock accessors track outstanding guards, not task handles. |
| `ritsu/tests/transfer.rs` | `invalid_and_zero_counts_cannot_advance` | `-p ritsu --test transfer` | Transfer validates byte counts above the changed driver. |

## Cases already executable on the prototype

For the other 13 of the original 31 use `cargo +stable test --locked -p ritsu-core-proto`
with these selectors. Names match the audit.

- `--lib driver_tests`: five driver tests. Inject queue events at the returned
  batch and resolved route boundaries; these check dispatch, not kernel delivery.
  Reusing a source slot with a different generation must also make old removal
  inert. This does not settle generation wrap or demonstrate a public double removal.
- `--test timers_loom cancellation_or_expiration`: model cancellation against
  expiration in one production timer store, not OS clock progress.
- `--test limit -- abort_idle stale_wakes six_hot` and `--test runtime a_waker_can`:
  one worker, runtime-wide capacity rather than worker seats, and local shutdown.
  There is no compact abort handle in the prototype.
- `--test auto_traits`: the original assertions with LocalTask as Task.
- `--lib process::tests::a_`: the original process module via `#[path]` on Unix;
  run on Linux for the early descriptor case as well as external reaping.

## Resource bounds and shutdown

Each result below is a **test on `ritsu-core-proto`**, stable 1.101.0 on macOS,
not a proof or a run of the moved server. The present runtime has no per-peer
scope. Its closest checks are in HTTP and the blocking pool. The prototype
uses the [test connection owner](research-isolation.md), not a default at
accept. Its automatic cancellation and hard age were [withdrawn as defaults](accept-scope.md).
It accounts for explicit charges, not all allocations. No production limit changed.

Run `cargo +stable test --locked -p ritsu-core-proto` with `--test FILE NAME`
for `FILE: NAME` below, or `--features test-clock --lib NAME` for `lib: NAME`.
Names on the left are in `ritsu` unless marked HTTP. Same-name cases still
exercise different drivers or task storage.

The prototype names below passed again on 2027-01-01 at `a7e91fa6`, shared
queue layout, on macOS with `--features counters,diagnostics,test-clock`. Two
rows show behaviour that the owner did not adopt: detached work is not cancelled
with its connection, and `max_connection_age` stays one hour. "Peer ownership and
disconnect" and "Connection deadline" are therefore not evidence for a default.
The owner also decided that `try_spawn` returns `Full` while free places are
promised to waiters. In the prototype,
`limit: waiting_spawns_are_served_in_order_and_pass_a_place_on` refuses such a
spawn, and `lib: an_idle_receiver_holds_only_its_own_seat` checks the same for
a place.

| Row | Present check | Prototype counterpart and result |
| --- | --- | --- |
| Peer ownership and disconnect | HTTP `the_connection_limit_holds_and_a_full_runtime_loses_nothing`, `d1_cancel_both_ways_and_hold_permits_until_join` | **Pass** `lib: connection_disconnect_reaches_detached_children`, `runtime: a_scope_limits_its_tasks_and_their_children`. Task 129 refused; disconnect drains the detached child. Closing admission alone does not. |
| Task limit, rejection and shutdown | `saturated_owner_accepts_notifications_and_reuses_capacity`, `every_rejection_returns_the_unstarted_future`, `shutdown_returns_every_waiting_future` | **Pass** `limit: there_are_never_more_tasks_than_the_limit_and_no_place_is_lost`, `limit: a_task_without_a_place_is_dropped_or_comes_back`, `limit: the_end_of_a_scope_stops_all_its_tasks_in_a_full_runtime`, `shutdown: a_scope_gives_the_future_back_once_the_runtime_refuses`. Runtime-wide seats, not placement or retry policy. |
| Queued and running jobs | `queue_waiter_cancels_before_admission_and_retries_after_drain`, `a_runtime_does_not_wait_for_the_shared_pool` | **Pass** `threads: queue_waiter_cancels_before_admission_and_retries_after_drain`, `scopes: jobs_never_exceed_the_limit`, `lib: connection_refuses_jobs_and_keeps_the_charge_through_disconnect`, `threads: shutdown_does_not_wait_for_a_job_and_its_late_result_harms_nothing`. Second job refused; a running job keeps its charge. |
| Retained and queued bytes | HTTP `d3_charge_one_hundred_full_heads_and_refuse_at_both_limits`, `d6_reset_returns_queued_capacity_immediately` | **Pass** `scopes: bytes_are_charged_until_they_are_dropped`, `lib: shutdown_drains_tasks_but_not_the_bytes_of_a_queued_job`. One extra byte refused at 16 MiB; another peer can still charge. Shutdown drains tasks, not the queued job's bytes; after disconnect the pool drops it without running it. |
| Connection deadline | HTTP `slow_but_steady_bodies_hit_the_total_and_rate_limits` (request, not peer age) | **Pass** `lib: the_connection_age_ends_admission_and_cancels_existing_work`: open at 899 virtual seconds, task late and all three resources refused at 901. `scopes: the_end_of_the_runtime_is_not_the_end_of_the_time` checks shutdown separately. |
| Extreme and outstanding timers | `the_farthest_deadline_neither_fires_nor_delays_others`, `a_runtime_stops_with_timers_pending` | **Pass** `lib: the_farthest_deadline_neither_fires_nor_delays_others`, `runtime: a_time_without_an_end_is_no_failure`, `shutdown: a_runtime_stops_with_timers_pending`, `lookout: a_worker_left_by_a_shutdown_still_gets_its_timer`. No reset on `Sleep`: repoll one of 16 escaped registrations elsewhere, then cancel it. |
| Task and group generations | `stale_wakes_and_abort_handles_cannot_reclaim_a_reused_seat`, `escaped_waker_and_stale_abort_leave_successor_live`, `abort_all_and_shutdown_deliver_each_member_once` | **Pass** same names in `limit`, `groups`, `groups` respectively; also `runtime: a_late_handle_leaves_the_next_local_task_alone`. |
| Source slots and descriptor reuse | `delayed_dispatch_cannot_wake_a_reused_descriptor`, `an_evicted_wrapper_cannot_remove_the_next_owner`, `stale_native_batch_cannot_wake_reregistered_readers` | **Pass** same names in `lib`, plus `lib: sources_can_be_added_after_the_last_number`, `lib: a_source_without_a_slot_is_an_error`, `sockets: a_descriptor_that_lives_on_can_be_watched_again`, `lib: a_closed_driver_leaves_no_waker_in_a_source`. |
| Waiter and event counters | `exhausted_generation_never_wraps`, `direct_and_shared_waiters_survive_stale_drop_and_repoll` | **Pass** `lib: an_old_number_never_names_a_later_waiter` (short ticket boundary), `readiness: an_old_ticket_does_not_take_out_one_that_waits_alone`, `lib: report_between_observation_and_clear_forces_another_read` (intervening report). Not exhaustion of the wide ticket or a full event period; see [counter limits](core-readiness-proof.md#which-reports-can-a-clear-consume). |
| Descriptor exhaustion | `an_owner_needs_no_timer_thread_and_falls_back_to_it` | **Pass** `descriptor_limit: a_full_descriptor_table_refuses_setup_but_not_shutdown`. Child limit 32, zero to two free. Unlike the present fallback, setup returns `EMFILE`, returns partial allocations, and an existing runtime serves a timer and shuts down. A fresh build succeeds after release. |
| Thread exhaustion | `a_failed_thread_start_matters_only_without_any_thread` (pool) | **Pass** `lib: a_failed_worker_or_lookout_start_unwinds_the_partial_runtime`, `lib: a_failed_notification_thread_returns_the_batch_to_the_closer`. Inject `WouldBlock` at each start in a two-worker build and at shutdown notification. No worker retained; the closer notifies once. Not host-wide thread exhaustion. |
| Panic in poll, payload or timer delivery | `panicking_poll_does_not_retire_worker`, `notification_and_payload_panics_do_not_kill_worker`, `hostile_wakers_stop_neither_the_owner_nor_other_timers` | **Pass** `runtime: a_panic_ends_one_task_only`, `runtime: the_panic_of_the_poll_is_reported_and_not_that_of_the_destructor`, `threads: notification_and_payload_panics_do_not_kill_worker`, `lib: hostile_wakers_stop_neither_the_owner_nor_other_timers`. |
| Callback reentry and shutdown | `parent_wake_can_unwind_after_publication`, `a_blocking_destructor_counts_as_running`, `a_waker_that_blocks_does_not_hold_up_a_bounded_shutdown` | **Pass** `lib: idle_waker_drop_can_reenter_and_panic`, `shutdown: a_destructor_and_join_waker_can_reenter_and_panic_during_shutdown`, `shutdown: a_worker_inside_the_destructor_of_a_cancelled_task_is_reported`, `shutdown_compat: a_waker_that_blocks_does_not_hold_up_a_bounded_shutdown`. Both callbacks see closed admission before panicking; a peer still cancels. |
