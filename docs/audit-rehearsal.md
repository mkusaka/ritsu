# Runtime test handoff at stage 2

The [runtime audit](security-runtime.md) names the original cases. The following
are **not passes on the moved core**. Rehearse after `ritsu` selects that core:
run `cargo +stable test --locked ARGS -- NAME` from the root, substituting the
two columns below. Require one matching test, not just a successful exit. Paths
are relative to `crates/`. Run the ring rows on Linux with a working ring and
`RITSU_REQUIRE_URING=1`. Keep the local executor row until step 4 is decided.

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
