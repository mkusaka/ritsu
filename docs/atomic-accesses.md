# Atomic access review

`python3 scripts/checkers/atomics.py` compares these rows to
explicit atomic operations and fences in `crates/{ritsu,ritsu-core-proto}/src`
across cfgs, including in-tree test instrumentation. `check.sh affected` runs it
too. Insert `/src/` after the crate name. A row names the innermost function, or
the macro with `!`, and the text of the access, so edits elsewhere in a file do
not touch it. Count says how often that text occurs in functions of that name in
the file. A new, removed or changed access fails with its current line. Rows may
stand in any order; write `|` inside an access as `\|`.
Nested operations have separate rows.
CAS/update lists success then failure. Shared macro bodies count once at the
ordering-bearing call, not per expansion. Initialization, exclusive `get_mut`,
implicit formatting, library internals, examples and external test callers
aren't atomic instructions in this inventory. This is a lexical drift check,
not type inference; review aliases, new methods and macro indirection by hand.
The sequential Kani harnesses (`kani_*.rs`) are not part of any build and are left out.

Tools name the narrowest relevant evidence, not complete path coverage.
iRC11 names a history client; Loom names a bounded test or model family, not
an SC proof. `Loom follow-up` labels native-only evidence where a bounded
schedule check still needs to be added. Miri means sampled test scope (CI), not systematic exploration.
herd7 names a [compiled cut](checkers.md#compiled-memory-checks). GenMC
followed by a case name means a [bounded IR cut](checkers.md#genmc-on-stable-rust-ir)
under RC11 and IMM. Its `seat` is room stock, not herd7's sleeping seat.
The mutex-based one-shot has no explicit production atomic here: GenMC
`oneshot` and Loom `native_sync` check its slot transitions. GenMC results
need independent evidence: the registered `spin-fmutex` counts differ with
new Clang IR. For both herd7 and GenMC, `+handoff`
assumes a separate release/acquire transfer and **does not** justify relying
on a racy hint. `→ GenMC` marks candidates, **not results**.

`GenMC test TYPE +handoff` maps a test access to `test_TYPE_METHOD_ORDER`
in `python3 scripts/checkers/genmc.py sites`. For example, a `Bool` load
with `Acquire` maps to `test_Bool_load_Acquire`. The source supplies the
method and ordering; the reviewed row supplies the atomic type. Identical
operations share a visibility check with representative operands. It does
not check the surrounding test, actual timing or whether a handoff occurs.

| File | Function | Access | Order | Count | Tool | Argument and limit |
| --- | --- | --- | --- | ---: | --- | --- |
| ritsu/blocking/shared.rs | start | `self.refuse.load(std::sync::atomic::Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/blocking/shared.rs | a_failed_resize_preserves_the_backlog_for_retry | `pool.refuse.store(true, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | a_failed_resize_preserves_the_backlog_for_retry | `pool.refuse.store(false, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | a_failed_thread_start_matters_only_without_any_thread | `pool.refuse.store(true, Ordering::Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | a_failed_thread_start_matters_only_without_any_thread | `pool.refuse.store(false, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | jobs_racing_idle_exits_all_run | `live.fetch_add(1, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | jobs_racing_idle_exits_all_run | `ran.fetch_add(1, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | jobs_racing_idle_exits_all_run | `live.fetch_sub(1, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs | jobs_racing_idle_exits_all_run | `ran.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/blocking.rs | failed_worker_sets_error_before_last_drain_wake | `group.failed.load(Ordering::Acquire)` | Acquire | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs | wake | `self.1.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/oneshot.rs | slot_observer_notifies_and_consumes_its_registration | `signal.1.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | The callback and the count assertion run synchronously on the same thread. |
| ritsu/channel/oneshot.rs | exhausted_receiver_defers_a_racing_send_or_close | `signal.1.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs | drop | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/oneshot.rs | discarded_preparation_cannot_interrupt_the_self_wake | `drops.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs | discarded_preparation_cannot_interrupt_the_self_wake | `signal.1.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs | exhausted_empty_receiver_registers_without_spinning | `signal.1.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/rendezvous.rs | exhausted | `signal.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs | send_unlocks_before_retiring_each_unused_clone | `observed.store(other.0 .0.try_lock().is_ok(), Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/rendezvous.rs | send_unlocks_before_retiring_each_unused_clone | `unlocked.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs | retirement | `signal.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs | cancelling_a_deferred_acceptance_transfers_the_offer | `signal.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel.rs | cancelling_a_selected_receive_on_empty_does_not_wake_the_next | `observer.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | The test invokes the wake inline and reads on the same thread, not while it races a callback. |
| ritsu/channel.rs | batch_deferral_keeps_then_passes_the_turn | `next.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | immediate_retry_notifications_cannot_spin_past_the_poll_budget | `signal.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | suspended_retry_preserves_the_resuming_turns_last_unit | `signal.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | first_queued_grant_can_pass_a_writer_turn_before_registration | `count.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | selected_receiver_and_sender_yield_before_committing | `count.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | deferred_close_drains_reserved_payload_and_returns_private_input | `count.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | exhausted_repoll_refreshes_a_blocked_observer_without_spinning | `new.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs | exhausted_repoll_refreshes_a_blocked_observer_without_spinning | `old.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel_hint.rs | probe | `self.misses.load(Ordering::Relaxed)` | Relaxed | 1 | Loom channel_hint; herd7 +handoff | Miss history only tunes bounded spinning; lock decides. |
| ritsu/channel_hint.rs | probe | `self.misses.store(miss_count(misses), Ordering::Relaxed)` | Relaxed | 1 | Loom channel_hint; herd7 +handoff | Miss history only tunes bounded spinning; lock decides. |
| ritsu/channel_hint.rs | probe | `self.misses.store(0, Ordering::Relaxed)` | Relaxed | 1 | Loom channel_hint | Miss history only tunes bounded spinning; lock decides. |
| ritsu/diagnostic_steps.rs | count_poll_event | `counter.fetch_add(1, Relaxed)` | Relaxed | 1 | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs | snapshot | `POLLS.load(Relaxed)` | Relaxed | 1 | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs | snapshot | `BUDGET_YIELDS.load(Relaxed)` | Relaxed | 1 | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs | snapshot | `EXPLICIT_YIELDS.load(Relaxed)` | Relaxed | 1 | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/executor.rs | update | `self.announced.store(true, Ordering::Relaxed)` | Relaxed | 1 | Loom root_probe; herd7 +handoff | Stop spinning early only; recheck queue under lock. |
| ritsu/executor.rs | wait | `self.announced.store(false, Ordering::Relaxed)` | Relaxed | 1 | Loom root_probe | Stop spinning early only; recheck queue under lock. |
| ritsu/executor.rs | wait | `self.announced.load(Ordering::Relaxed)` | Relaxed | 1 | Loom root_probe; herd7 +handoff | Stop spinning early only; recheck queue under lock. |
| ritsu/fs/cursor.rs | share | `self.shared.store(true, Ordering::SeqCst)` | SeqCst | 1 | herd7 cursor | Sharing invalidates private offset optimization; not the cursor lease proof. |
| ritsu/fs/cursor.rs | write | `self.shared.load(Ordering::SeqCst)` | SeqCst | 1 | herd7 cursor | Sharing invalidates private offset optimization; not the cursor lease proof. |
| ritsu/future/gate_steps.rs | exchange_gate | `cell.swap(publish,Ordering::AcqRel)` | AcqRel | 1 | iRC11 future_gate | RMW carries wakes through coalescing and retirement. |
| ritsu/io/deadline_tests.rs | a_sleeping_owner_wakes_for_its_deadline_only | `looks.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/deadline_tests.rs | wake | `self.0.store(true, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/deadline_tests.rs | hostile_wakers_stop_neither_the_owner_nor_other_timers | `called.load(Ordering::SeqCst)` | SeqCst | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/deadline_tests.rs | hostile_wakers_stop_neither_the_owner_nor_other_timers | `called.store(false, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/delayed.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/delayed.rs | delayed_dispatch_cannot_wake_a_reused_descriptor | `count.0.load(Ordering::Relaxed)` | Relaxed | 3 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/edge.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/edge.rs | direct_and_shared_waiters_survive_stale_drop_and_repoll | `first.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/edge.rs | direct_and_shared_waiters_survive_stale_drop_and_repoll | `second.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/interrupt.rs | interrupt_swap! | `cell.swap($pending, Ordering::AcqRel $(, $proof)*)` | AcqRel | 1 | iRC11 interrupt | Chain pending changes through exchange; OS delivery assumed. |
| ritsu/io/kqueue.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/kqueue.rs | one_event_wakes_only_its_descriptor_among_idle_peers | `count.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/kqueue.rs | failed_change_rolls_back_before_a_borrowed_descriptor_is_reused | `deletes.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/kqueue.rs | failed_change_rolls_back_before_a_borrowed_descriptor_is_reused | `deletes.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/kqueue.rs | fatal_wait_detaches_both_directions_and_seals_registration | `count.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/linux.rs | repeated_immediate_edges_spend_the_poll_budget | `count.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs | fatal_wait_detaches_both_directions_and_seals_registration | `count.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs | hostile_callback_cannot_interrupt_failure_broadcast | `old.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs | hostile_callback_cannot_interrupt_failure_broadcast | `live.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs | hostile_callback_cannot_interrupt_failure_broadcast | `count.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/occupancy_access.rs | set | `self.0.store(registered, Ordering::Relaxed)` | Relaxed | 1 | iRC11 driver_occupancy; herd7 +handoff | Owner adds before checking; concurrent removal may cost an extra look. |
| ritsu/io/occupancy_access.rs | vacant | `self.0.load(Ordering::Relaxed)` | Relaxed | 1 | iRC11 driver_occupancy; herd7 +handoff | Owner adds before checking; concurrent removal may cost an extra look. |
| ritsu/io/parker.rs | parked | `self.0.load(Ordering::Acquire)` | Acquire | 1 | Loom io_driver | Acquire the current token before selecting or resuming a wait. |
| ritsu/io/parker.rs | begin | `self.0.store(true, Ordering::SeqCst)` | SeqCst | 1 | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs | begin | `fence(Ordering::SeqCst)` | SeqCst | 1 | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs | begin | `self.0.store(false, Ordering::SeqCst)` | SeqCst | 1 | Loom io_driver | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs | disturb | `fence(Ordering::SeqCst)` | SeqCst | 1 | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs | disturb | `self.0.load(Ordering::SeqCst)` | SeqCst | 1 | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs | announced | `self.0.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/plain.rs | choose | `self.chosen.store(here, Ordering::Relaxed)` | Relaxed | 1 | Loom io_driver; herd7 plain | Park CAS publishes choice to notifying exchange; late wakes may see next choice. |
| ritsu/io/plain.rs | wake | `self.chosen.load(Ordering::Relaxed)` | Relaxed | 1 | Loom io_driver; herd7 plain | Park CAS publishes choice to notifying exchange; late wakes may see next choice. |
| ritsu/io/plain.rs | chosen | `self.chosen.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | generation | `self.reports.fetch_add(0, Ordering::AcqRel)` | AcqRel | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | generation | `self.reports.load(Ordering::Acquire)` | Acquire | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | notify_guarded | `self.reports.update(Ordering::AcqRel, Ordering::Acquire, advance_report)` | AcqRel/Acquire | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | report_read | `self.stream.update(Ordering::AcqRel, Ordering::Acquire, \|word\| { report_read(word, stop) })` | AcqRel/Acquire | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | poll_epoll_stream | `stream.load(Ordering::Acquire)` | Acquire | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | poll_epoll_stream | `stream.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire)` | AcqRel/Acquire | 1 | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs | wake | `self.0.stream.load(Ordering::Acquire)` | Acquire | 1 | GenMC test Usize +handoff | Test observes the stream generation inside the inline notification on the reporting thread. |
| ritsu/io/readiness.rs | short_tcp_read_cannot_consume_a_new_report_or_terminal_state | `stream.load(Ordering::Acquire)` | Acquire | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.1.store(self.0.failure.get() == Some(&Errno::IO), Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | failure_is_visible_to_reentrant_reader | `check.1.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.0.fetch_add(1, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | get | `self.0.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.0.fetch_add(10, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | drop | `self.0.fetch_add(1, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | committed_poll_survives_panicking_observer_retirement | `count.load(Ordering::SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.returned.store(true, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | deferred_observer_withdraws_while_a_detached_callback_runs | `pause.returned.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.completed.store(true, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs | deferred_observer_reenters_before_detached_peer_delivery | `nested.completed.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs | wake | `self.1.store(self.0.generation(false), Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Records the generation the inline wake observes on the test thread. |
| ritsu/io/readiness.rs | the_report_is_visible_to_a_woken_future | `observer.1.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Reads the observation after the inline wake returns on the same thread. |
| ritsu/io/readiness.rs | exhausted_reports_force_a_real_recheck | `source.reports.store(usize::MAX - 1, Ordering::Release)` | Release | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness_steps.rs | publish_stop | `flag.store(true,Ordering::Release)` | Release | 1 | iRC11 driver_stop; herd7 stop | Publish shutdown before stop is observed; not delivery. |
| ritsu/io/readiness_steps.rs | stop_requested | `flag.load(Ordering::Acquire)` | Acquire | 1 | iRC11 driver_stop; herd7 stop | Publish shutdown before stop is observed; not delivery. |
| ritsu/io/test_clock.rs | wake_by_ref | `self.woken.store(true, Ordering::Release)` | Release | 1 | herd7 clock | Exchange consumes published root wake; assumes clock driver service. |
| ritsu/io/test_clock.rs | drive | `root.woken.swap(false, Ordering::AcqRel)` | AcqRel | 1 | herd7 clock | Exchange consumes published root wake; assumes clock driver service. |
| ritsu/io/token_access.rs | token_park! | `cell.compare_exchange(EMPTY, PARKED, Ordering::AcqRel, Ordering::Acquire $(, $proof)*)` | AcqRel/Acquire | 1 | iRC11 driver_token; Loom io_driver; herd7 plain | Single RMW order carries notification and park choice. |
| ritsu/io/token_access.rs | token_swap! | `cell.swap($next, Ordering::AcqRel $(, $proof)*)` | AcqRel | 1 | iRC11 driver_token; Loom io_driver; herd7 plain | Single RMW order carries notification and park choice. |
| ritsu/io/worker.rs | quiet | `self.attended.load(Ordering::SeqCst)` | SeqCst | 1 | herd7 watchdog; GenMC depart | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs | check | `owner.looks.load(Ordering::Acquire)` | Acquire | 1 | herd7 look → GenMC | Look counter publishes a completed look; not proof of timely service. |
| ritsu/io/worker.rs | look | `self.parker.looks.fetch_add(1, Ordering::AcqRel)` | AcqRel | 1 | herd7 look → GenMC | Look counter publishes a completed look; not proof of timely service. |
| ritsu/io/worker.rs | attend | `poller.driver.parker.attended.store(true, Ordering::SeqCst)` | SeqCst | 1 | herd7 watchdog | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs | drop | `parker.attended.store(false, Ordering::SeqCst)` | SeqCst | 1 | GenMC depart | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs | settle | `self.place.load(Ordering::SeqCst)` | SeqCst | 1 | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker.rs | relocate | `self.place.load(Ordering::SeqCst)` | SeqCst | 1 | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker.rs | relocate | `self.place.store(place, Ordering::SeqCst)` | SeqCst | 1 | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker_tests.rs | place | `place.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | wake | `self.0.attended.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | the_watchdog_rests_only_while_all_owners_are_quiet | `parker.attended.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | the_watchdog_rests_only_while_all_owners_are_quiet | `parker.looks.load(Ordering::SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | descriptor_callbacks_run_outside_every_lock | `place.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | turns_look_only_while_a_socket_is_registered | `looks.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs | only_a_sleep_with_sockets_or_timers_takes_an_interrupt | `done.store(true, Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/worker_tests.rs | only_a_sleep_with_sockets_or_timers_takes_an_interrupt | `done.load(Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/occupancy_steps.rs | store_hint | `slot.store(occupied, Ordering::Relaxed)` | Relaxed | 1 | iRC11 channel_hint; herd7 +handoff | Stale occupancy affects probe only; lock rechecks. |
| ritsu/occupancy_steps.rs | load_hint | `slot.load(Ordering::Relaxed)` | Relaxed | 1 | iRC11 channel_hint; herd7 +handoff | Stale occupancy affects probe only; lock rechecks. |
| ritsu/sync/locks.rs | debug_owner | `self.1.store(id, std::sync::atomic::Ordering::Relaxed)` | Relaxed | 1 | Miri native_sync with runtime-debug; FIFO source cuts | Records the last acquisition or clears it under the state mutex; this side word does not grant, publish or release the lock. |
| ritsu/sync/locks.rs | poll | `this.lock.1.load(std::sync::atomic::Ordering::Relaxed)` | Relaxed | 1 | Miri native_sync with runtime-debug; FIFO source cuts | The unlocked pending poll can sample a stale owner or zero; the value only labels a wait and cannot affect admission or wake delivery. |
| ritsu/primitives/park_atomic.rs | claim | `word.fetch_sub(1, Ordering::Acquire)` | Acquire | 1 | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs | waiting | `word.load(Ordering::Acquire)` | Acquire | 1 | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs | finish | `word.swap(IDLE, Ordering::Acquire)` | Acquire | 1 | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs | advertise | `word.swap(SIGNAL, Ordering::Release)` | Release | 1 | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/primitives.rs | failed_retirement_and_peer_wake_still_allow_selected_cancellation | `calls.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/primitives.rs | failed_retirement_and_peer_wake_still_allow_selected_cancellation | `peer.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/primitives.rs | wake | `self.0.store(true, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/primitives.rs | exhausted_notify_waiters_still_register_and_refresh | `flag.0.load(Ordering::Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/reply.rs | wake | `self.0.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/runtime/reply.rs | worker_reuses_then_replaces_and_retires_its_route | `old.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/reply.rs | worker_reuses_then_replaces_and_retires_its_route | `new.0.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/return_handshake.rs | publish_return! | `pending.fetch_add(1, Ordering::Release)` | Release | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs | publish_return! | `parked_full.swap(false, Ordering::AcqRel)` | AcqRel | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs | drain_returns! | `pending.load(Ordering::Acquire)` | Acquire | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs | drain_returns! | `pending.swap(0, Ordering::Acquire)` | Acquire | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs | scan_returns! | `parked_full.swap(true, Ordering::AcqRel)` | AcqRel | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs | scan_returns! | `parked_full.swap(false, Ordering::Release)` | Release | 1 | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/vacancy.rs | update | `self.waiting.store(queue.parked.len(), Ordering::Relaxed)` | Relaxed | 1 | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs | released | `fence(Ordering::SeqCst)` | SeqCst | 1 | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs | released | `self.waiting.load(Ordering::Relaxed)` | Relaxed | 1 | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs | offered | `self.waiting.load(Ordering::Relaxed)` | Relaxed | 1 | Loom vacancy; herd7 offered | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs | is_empty | `self.waiting.load(Ordering::Relaxed)` | Relaxed | 1 | Loom vacancy | Exact only after taking all relevant inbox locks. |
| ritsu/runtime/vacancy.rs | register | `fence(Ordering::SeqCst)` | SeqCst | 1 | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime.rs | set | `self.0[id / WORD].fetch_or(1 << (id % WORD), Ordering::SeqCst)` | SeqCst | 1 | herd7 discovery; GenMC claim | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs | set | `fence(Ordering::SeqCst)` | SeqCst | 1 | herd7 discovery | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs | clear | `self.0[id / WORD].fetch_and(!bit, Ordering::SeqCst)` | SeqCst | 1 | GenMC claim | Claim one bit only; stale hint does not transfer work. |
| ritsu/runtime.rs | peers | `self.0[index].load(Ordering::SeqCst)` | SeqCst | 1 | herd7 discovery | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs | spawn_observed | `self.cursor.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC cursor | Round-robin start only; no task publication. |
| ritsu/sim/completion.rs | prepare | `NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, \|id\| id.checked_add(1))` | Relaxed/Relaxed | 1 | Miri completion_wins_before_cancel | Checked RMW allocates identity only; no reuse on exhaustion. |
| ritsu/stdio.rs | panicking_source_releases_the_read_slot | `first.swap(false, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/supervisor.rs | submit | `self.next.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | Miri supervisor | Ticket identity only; uniqueness requires no wrap. |
| ritsu/sync/token_steps.rs | set_token | `flag.swap(true,Ordering::AcqRel)` | AcqRel | 1 | iRC11 token | Sticky cancellation carries prior writes to observer. |
| ritsu/sync/token_steps.rs | read_token | `flag.load(Ordering::Acquire)` | Acquire | 1 | iRC11 token | Sticky cancellation carries prior writes to observer. |
| ritsu/timed/condvar.rs | wait_timeout | `self.timed.store(true, Ordering::Relaxed)` | Relaxed | 1 | Loom timed; herd7 +handoff | Condition lock orders choice; late notification may end another wait early. |
| ritsu/timed/condvar.rs | wait_timeout | `self.timed.store(false, Ordering::Relaxed)` | Relaxed | 1 | Loom timed | Condition lock orders choice; late notification may end another wait early. |
| ritsu/timed/condvar.rs | notify_one | `self.timed.load(Ordering::Relaxed)` | Relaxed | 1 | Loom timed; herd7 +handoff | Condition lock orders choice; late notification may end another wait early. |
| ritsu/uring/owner.rs | reap_window | `hide_first_drain.swap(false, std::sync::atomic::Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs | defer | `hide_first_drain.load(std::sync::atomic::Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs | wake | `self.1.store(matches!(result, Poll::Ready(Err(e)) if e.kind()==io::ErrorKind::WouldBlock), Ordering::Release)` | Release | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs | pool_callback_cannot_await_its_own_retirement | `probe.1.load(Ordering::Acquire)` | Acquire | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs | failed_thread_creation_keeps_ownership_on_caller | `probe.fetch_add(1, Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs | failed_thread_creation_keeps_ownership_on_caller | `count.load(Ordering::Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs | stalled_with | `monitor.0.hide_first_drain.store(matches!(fault, Fault::DoubleLoss \| Fault::Exhausted), std::sync::atomic::Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs | stalled_with | `hide_first_drain.load(std::sync::atomic::Ordering::SeqCst)` | SeqCst | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/wake.rs | arm | `self.0.store(true, Ordering::SeqCst)` | SeqCst | 1 | Loom uring | Arm then locked inbox recheck or notifier takes the flag. |
| ritsu/uring/wake.rs | take | `self.0.swap(false, Ordering::SeqCst)` | SeqCst | 1 | Loom uring | Arm then locked inbox recheck or notifier takes the flag. |
| ritsu/uring_transition.rs | apply | `self.state.load(LOAD)` | Acquire | 1 | Loom uring | CAS arbitrates dispatch and cancellation; retry uses observed phase. |
| ritsu/uring_transition.rs | apply | `self.state.compare_exchange(before,next,SUCCESS,FAILURE)` | AcqRel/Acquire | 1 | Loom uring | CAS arbitrates dispatch and cancellation; retry uses observed phase. |
| ritsu/worker_error_steps.rs | depart | `flag.store(true,Ordering::Release)` | Release | 1 | iRC11 worker_error; herd7 failure | Publish failure before finishing; observer acquires it. |
| ritsu/worker_error_steps.rs | failed_worker | `flag.load(Ordering::Acquire)` | Acquire | 1 | iRC11 worker_error; herd7 failure | Publish failure before finishing; observer acquires it. |
| ritsu-core-proto/driver.rs | lookout_calling | `self.lookout_calling.store(calling, sys::sync::atomic::Ordering::Release)` | Release | 1 | Loom and Shuttle | Publish callback entry under the gate and clear on return. |
| ritsu-core-proto/driver.rs | lookout_calling | `fence(SeqCst)` | SeqCst | 1 | Loom and Shuttle | Order entry before checking the role and search. Ungated SC ordering assumed. |
| ritsu-core-proto/driver.rs | attend_if_calling | `self.lookout_calling.load(SeqCst)` | SeqCst | 1 | Loom and Shuttle | Check after role or search release, before user code. |
| ritsu-core-proto/driver.rs | add_with_limit | `self.closed.load(SeqCst)` | SeqCst | 1 | herd7 driver | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs | is_closed | `self.closed.load(SeqCst)` | SeqCst | 1 | GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs | close | `self.closed.store(true, SeqCst)` | SeqCst | 1 | herd7 driver; GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs | wake | `self.0.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/driver.rs | a_closed_driver_leaves_no_waker_in_a_source | `waiter.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/metrics.rs | add | `slot.store(slot.load(Relaxed).wrapping_add(by), Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | add | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | sum | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | workers | `block.0[i].load(Relaxed)` | Relaxed | 1 | GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | begin | `self.previous.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | begin | `self.previous.store(worker + 1, Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | publish | `self.publisher.store(publisher, Relaxed)` | Relaxed | 1 | GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | publish | `self.ready.store(ready, Relaxed)` | Relaxed | 1 | GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | start | `self.ready.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | start | `self.publisher.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | end_turn | `block.2[at].store(sample_word::complete(pair, ns), Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | turns | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs | check_pair | `stamp.ready.store(now(), Relaxed)` | Relaxed | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/metrics.rs | check_pair | `stamp.publisher.store(2, Relaxed)` | Relaxed | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/inspect.rs | metrics | `worker.queued.load(Relaxed)` | Relaxed | 1 | GenMC queued +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs | metrics | `worker.pinned.load(Relaxed)` | Relaxed | 1 | GenMC pinned +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs | report | `worker.turns.load(SeqCst)` | SeqCst | 1 | GenMC report +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs | turns | `turn.load(SeqCst)` | SeqCst | 1 | GenMC turns +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/lookout.rs | enter_owner | `self.parked_owners.store(self.parked_owners.load(Relaxed) \| (1 << worker), Relaxed)` | Relaxed | 1 | Loom follow-up | Owned parked-bit updates are serialized by the lookout state mutex; the bit does not publish socket data. |
| ritsu-core-proto/runtime/lookout.rs | enter_owner | `self.parked_owners.load(Relaxed)` | Relaxed | 1 | Loom follow-up | Read-modify-store uses the state mutex; native lookout tests exercise this path, not all interleavings. |
| ritsu-core-proto/runtime/lookout.rs | leave_owner | `self.parked_owners.store(self.parked_owners.load(Relaxed) & !(1 << worker), Relaxed)` | Relaxed | 1 | Loom follow-up | Owned parked-bit updates are serialized by the lookout state mutex; the bit does not publish socket data. |
| ritsu-core-proto/runtime/lookout.rs | leave_owner | `self.parked_owners.load(Relaxed)` | Relaxed | 1 | Loom follow-up | Read-modify-store uses the state mutex; native lookout tests exercise this path, not all interleavings. |
| ritsu-core-proto/runtime/lookout.rs | keep_watch | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom lookout (model) | Turn changes adjust sampling cadence only, not evidence of service. |
| ritsu-core-proto/runtime/lookout.rs | keep_watch | `parked_owners.load(Relaxed)` | Relaxed | 1 | Loom follow-up | Snapshot under the lookout state mutex; a parked owner can service its own queue. |
| ritsu-core-proto/runtime/lookout.rs | keep_watch | `movable.load(Relaxed)` | Relaxed | 1 | Loom follow-up | Only a scheduling hint; a thief still rechecks work under the owner queue lock. |
| ritsu-core-proto/runtime/lookout.rs | keep_watch | `worker.movable.load(Relaxed)` | Relaxed | 1 | herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime/lookout.rs | a_second_call_helps_when_the_first_helper_runs_pinned_work | `turns.load(Relaxed)` | Relaxed | 1 | Loom follow-up | Native fixture only: samples fixed turns after parking or blocking each worker; the channels arrange the order. |
| ritsu/core/runtime/self_wait.rs | defer_alarm | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom follow-up | A hint to try the checked park, not a substitute for its locked queue recheck. |
| ritsu/core/runtime/self_wait.rs | defer_alarm | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom follow-up | The owner rechecks its pinned work before parking; this sample only predicts an idle turn. |
| ritsu-core-proto/runtime/model_tests.rs | system_model_handoff | `replacement.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs | concurrent_home_selection_returns_a_home_of_the_same_runtime | `turn.store(usize::MAX - 1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs | held | `slot.store(place, SeqCst)` | SeqCst | 1 | GenMC test U32 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs | unlocking_a_queue_publishes_its_updated_hints | `worker.queued.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs | unlocking_a_queue_publishes_its_updated_hints | `worker.movable.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs | is_left_at_the_deadline | `count.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs | is_left_at_the_deadline | `gone.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs | a_shutdown_waits_for_the_thread_that_destroys_the_last_task | `count.fetch_add(1, SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs | a_shutdown_waits_for_the_thread_that_destroys_the_last_task | `gone.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs | wake | `self.0.fetch_add(1, SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retry_tests.rs | calls | `self.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs | a_refund_during_waker_replacement_cannot_lose_the_retry | `calls.0.load(SeqCst)` | SeqCst | 3 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs | drop | `self.1.fetch_add(self.0.get(), SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retry_tests.rs | busy_abort_and_stale_wakes_during_failed_cleanup | `disposed.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs | a_scope_observer_cannot_strand_the_admission_during_waker_replacement | `replacement.0.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime.rs | nearest_for | `shared.turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs | list_pinned | `slot.store(slot, Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs | push_pinned | `count.store(pinned.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | pop_pinned | `count.store(pinned.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | drop | `self.worker.movable.store(self.queue.movable(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | drop | `self.worker.queued.store(self.queue.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC queued +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | aborted | `self.slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs | unlist | `self.slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs | wait | `queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | registration | `self.next_source.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom follow-up | Native foreign-shard registration exercises the cursor. Relaxed rotation does not publish a registration or grant ownership. |
| ritsu-core-proto/runtime.rs | distribute | `self.turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs | place | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | place | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | place | `slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs | give_surplus | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | give_surplus | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | note_turns | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | measure | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | measure | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | patrol | `turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | level | `movable.load(Relaxed)` | Relaxed | 2 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | has_work | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | work | `worker.turns.store(turn, Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC turns, report +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | work | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | work | `worker.movable.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | retire | `turns.store(worker.turns.load(Relaxed).wrapping_add(1), Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | retire | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs | next_home | `turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs | start | `slot.store(slot, Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/source/attempt_tests.rs | wake | `self.0.store(true, Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/source/attempt_tests.rs | pending | `target.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | remove_after_edge | `target.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | remove_after_edge | `other.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | cold_attempt | `current.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | replay | `io.promoted.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | replay | `old.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | replay | `current.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | report_between_observation_and_clear_forces_another_read | `target.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | promotion_keeps_current_waiters_only | `io.promoted.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | promotion_keeps_current_waiters_only | `current.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | promotion_keeps_current_waiters_only | `other.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | promotion_keeps_current_waiters_only | `old.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs | promotion_keeps_current_waiters_only | `cancelled.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source.rs | exposed_descriptor_survives_registration_migration | `socket.shared.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source.rs | expose | `self.shared.store(true, Relaxed)` | Relaxed | 1 | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu-core-proto/source.rs | promote | `self.promoted.store(true, Relaxed)` | Relaxed | 1 | herd7 +handoff; GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu-core-proto/source.rs | leave | `self.shared.load(Relaxed)` | Relaxed | 1 | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu-core-proto/source.rs | unregister | `self.promoted.load(Relaxed)` | Relaxed | 1 | GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu/core/closing.rs | drop | `self.1.store(bell.0.try_lock().is_ok(), Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/closing.rs | now | `self.0.load(SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri | Monotone phase; only now acquires, stale seems_open cannot grant admission. |
| ritsu/core/closing.rs | replacing_a_shutdown_waker_drops_it_after_unlocking_the_bell | `unlocked.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/closing.rs | seems_open | `self.0.load(Relaxed)` | Relaxed | 1 | Loom publication_loom; Miri | Monotone phase; only now acquires, stale seems_open cannot grant admission. |
| ritsu/core/closing_steps.rs | raise_phase | `word.fetch_max(to as u8, SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri | Monotone phase; only now acquires, stale seems_open cannot grant admission. |
| ritsu/core/driver.rs | a_closed_driver_leaves_no_waker_in_a_source | `waiter.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/driver.rs | lookout_calling | `self.lookout_calling.store(calling, sys::sync::atomic::Ordering::Release)` | Release | 1 | Loom and Shuttle | Same gate and callback cut as the prototype. |
| ritsu/core/driver.rs | lookout_calling | `fence(SeqCst)` | SeqCst | 1 | Loom and Shuttle | Order entry before checking the role and search. Ungated SC ordering assumed. |
| ritsu/core/driver.rs | attend_if_calling | `self.lookout_calling.load(SeqCst)` | SeqCst | 1 | Loom and Shuttle | Check after role or search release, before user code. |
| ritsu/core/driver.rs | add_with_limit | `self.closed.load(SeqCst)` | SeqCst | 1 | herd7 driver | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu/core/driver.rs | close | `self.closed.store(true, SeqCst)` | SeqCst | 1 | herd7 driver; GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu/core/driver.rs | is_closed | `self.closed.load(SeqCst)` | SeqCst | 1 | GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu/core/driver.rs | wake | `self.0.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/mark_steps.rs | mark_add | `word.fetch_add(1, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_claim | `word.compare_exchange(0, worker + 1, SeqCst, SeqCst)` | SeqCst/SeqCst | 1 | Loom call_loom; herd7 alarm | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_clear | `word.store(0, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_clear_bit | `bits.fetch_and(!(1 << worker), SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_rest | `word.store(worker + 1, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_set_bit | `bits.fetch_or(1 << worker, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_sub | `word.fetch_sub(1, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_take_rest | `word.swap(0, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/mark_steps.rs | mark_try_sub | `word.compare_exchange(seen, seen - 1, SeqCst, SeqCst)` | SeqCst/SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | are_asleep | `self.asleep.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | asleep | `self.asleep.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | counted | `self.limited.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | deep | `self.deep.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | has_use | `self.used.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | is_offered | `self.offered.0.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu/core/marks.rs | is_resting | `self.resting.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | is_searched | `self.searching.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | is_searching | `self.searching.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | is_taken | `self.role.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Exclusive event role; order claim and release against registration and scan. |
| ritsu/core/marks.rs | is_used | `self.used.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | is_waited_for | `self.role.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Exclusive event role; order claim and release against registration and scan. |
| ritsu/core/marks.rs | is_watched | `self.watcher.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | offer | `self.offered.0.fetch_or(1 << pile.worker, SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu/core/marks.rs | offers | `self.offered.0.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu/core/marks.rs | see_offer | `self.offered.0.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu/core/marks.rs | sleepers | `self.asleep.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/marks.rs | waiter | `self.role.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC; herd7 alarm | Exclusive event role; order claim and release against registration and scan. |
| ritsu/core/marks.rs | withdraw | `self.offered.0.fetch_and(!(1 << empty.worker), SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu/core/metrics.rs | add | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | add | `slot.store(slot.load(Relaxed).wrapping_add(by), Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | begin | `self.previous.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | begin | `self.previous.store(worker + 1, Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | check_pair | `stamp.publisher.store(2, Relaxed)` | Relaxed | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/metrics.rs | check_pair | `stamp.ready.store(now(), Relaxed)` | Relaxed | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/metrics.rs | end_turn | `block.2[at].store(sample_word::complete(pair, ns), Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | publish | `self.publisher.store(publisher, Relaxed)` | Relaxed | 1 | GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | publish | `self.ready.store(ready, Relaxed)` | Relaxed | 1 | GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | start | `self.publisher.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | start | `self.ready.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations; GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | sum | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | turns | `slot.load(Relaxed)` | Relaxed | 1 | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/metrics.rs | workers | `block.0[i].load(Relaxed)` | Relaxed | 1 | GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu/core/probe.rs | drop | `self.1.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/probe.rs | gained | `self.turns.busy.fetch_add(1, SeqCst)` | SeqCst | 1 | herd7 busy | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu/core/probe.rs | idle_waker_drop_can_reenter_and_panic | `dropped.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/probe.rs | is_busy | `self.turns.busy.load(SeqCst)` | SeqCst | 1 | herd7 busy; GenMC idle | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu/core/probe.rs | turn | `self.turns.busy.fetch_sub(1, SeqCst)` | SeqCst | 1 | GenMC idle | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu/core/readiness.rs | change | `self.word(side).compare_exchange(seen, next, SeqCst, SeqCst)` | SeqCst/SeqCst | 1 | Loom publication_loom; Miri; → GenMC | Edge CAS publishes to ready reader. Version wrap and OS reports outside cut. |
| ritsu/core/readiness.rs | read | `self.word(side).load(SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri; → GenMC | Edge CAS publishes to ready reader. Version wrap and OS reports outside cut. |
| ritsu/core/room.rs | a_delayed_refill_at_the_low_field_limit_keeps_every_credit | `0.store(UNITS, std::sync::atomic::Ordering::Release)` | Release | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/room.rs | a_return_at_the_low_field_limit_does_not_stop_the_part | `0.store(UNITS, std::sync::atomic::Ordering::Release)` | Release | 1 | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/room.rs | change | `self.0.compare_exchange(word, new, AcqRel, Acquire)` | AcqRel/Acquire | 1 | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu/core/room.rs | change | `self.0.load(Acquire)` | Acquire | 1 | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu/core/room.rs | close_includes_both_the_line_and_observers | `line.0.load(Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/room.rs | close_includes_both_the_line_and_observers | `watch.0.load(Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/room.rs | go_on | `part.0.fetch_and(RESTART, AcqRel)` | AcqRel | 1 | Loom room_loom; → GenMC | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu/core/room.rs | look | `self.0.fetch_or(0, AcqRel)` | AcqRel | 1 | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu/core/room.rs | wake | `self.0.fetch_add(1, Relaxed)` | Relaxed | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/room/stock_word.rs | cache_credit | `word.compare_exchange(seen, next, AcqRel, Acquire)` | AcqRel/Acquire | 1 | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. No retry; a failed attempt transfers nothing. |
| ritsu/core/room/stock_word.rs | cache_credit | `word.load(Acquire)` | Acquire | 1 | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. No retry; a failed attempt transfers nothing. |
| ritsu/core/runtime.rs | aborted | `self.slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu/core/runtime.rs | distribute | `self.turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu/core/runtime.rs | drop | `self.worker.movable.store(self.queue.movable(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | drop | `self.worker.queued.store(self.queue.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC queued +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | give_surplus | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | give_surplus | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | has_work | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | level | `movable.load(Relaxed)` | Relaxed | 2 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | list_pinned | `slot.store(slot, Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu/core/runtime.rs | measure | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | measure | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | nearest_for | `shared.turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu/core/runtime.rs | next_home | `turn.fetch_add(1, Relaxed)` | Relaxed | 1 | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu/core/runtime.rs | note_turns | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | patrol | `turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | place | `slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu/core/runtime.rs | place | `worker.pinned.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | place | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | pop_pinned | `count.store(pinned.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | publish | `slot.store(slot, Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu/core/runtime.rs | push_pinned | `count.store(pinned.len(), Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | retire | `turns.store(worker.turns.load(Relaxed).wrapping_add(1), Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | retire | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | unlist | `self.slot.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu/core/runtime.rs | wait | `queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | work | `worker.movable.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | work | `worker.queued.load(Relaxed)` | Relaxed | 1 | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime.rs | work | `worker.turns.store(turn, Relaxed)` | Relaxed | 1 | Loom runtime_loom; herd7 +handoff; GenMC turns, report +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime/inspect.rs | metrics | `worker.pinned.load(Relaxed)` | Relaxed | 1 | GenMC pinned +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu/core/runtime/inspect.rs | metrics | `worker.queued.load(Relaxed)` | Relaxed | 1 | GenMC queued +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu/core/runtime/inspect.rs | report | `worker.turns.load(SeqCst)` | SeqCst | 1 | GenMC report +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu/core/runtime/inspect.rs | turns | `turn.load(SeqCst)` | SeqCst | 1 | GenMC turns +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu/core/runtime/lookout.rs | keep_watch | `worker.movable.load(Relaxed)` | Relaxed | 1 | herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu/core/runtime/lookout.rs | keep_watch | `worker.turns.load(Relaxed)` | Relaxed | 1 | Loom lookout (model) | Turn changes adjust sampling cadence only, not evidence of service. |
| ritsu/core/runtime/model_tests.rs | system_model_handoff | `replacement.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retirement.rs | a_shutdown_waits_for_the_thread_that_destroys_the_last_task | `count.fetch_add(1, SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/runtime/retirement.rs | a_shutdown_waits_for_the_thread_that_destroys_the_last_task | `gone.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retirement.rs | concurrent_home_selection_returns_a_home_of_the_same_runtime | `turn.store(usize::MAX - 1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/runtime/retirement.rs | held | `slot.store(place, SeqCst)` | SeqCst | 1 | GenMC test U32 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/runtime/retirement.rs | is_left_at_the_deadline | `count.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/runtime/retirement.rs | is_left_at_the_deadline | `gone.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retirement.rs | unlocking_a_queue_publishes_its_updated_hints | `worker.movable.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retirement.rs | unlocking_a_queue_publishes_its_updated_hints | `worker.queued.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retry_tests.rs | a_refund_during_waker_replacement_cannot_lose_the_retry | `calls.0.load(SeqCst)` | SeqCst | 3 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retry_tests.rs | a_scope_observer_cannot_strand_the_admission_during_waker_replacement | `replacement.0.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retry_tests.rs | busy_abort_and_stale_wakes_during_failed_cleanup | `disposed.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retry_tests.rs | calls | `self.0.load(SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/runtime/retry_tests.rs | drop | `self.1.fetch_add(self.0.get(), SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/runtime/retry_tests.rs | wake | `self.0.fetch_add(1, SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/seat.rs | parked | `token.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu/core/sleep.rs | find | `bed.load(SeqCst)` | SeqCst | 1 | Loom call_loom; herd7 seat; GenMC park | Choice before PARKED; notifier reads after claiming that seat. |
| ritsu/core/sleep.rs | make_bed | `bed.store(in_queue, SeqCst)` | SeqCst | 1 | Loom call_loom; herd7 seat; GenMC park | Choice before PARKED; notifier reads after claiming that seat. |
| ritsu/core/source.rs | expose | `self.shared.store(true, Relaxed)` | Relaxed | 1 | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu/core/source.rs | exposed_descriptor_survives_registration_migration | `socket.shared.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source.rs | leave | `self.shared.load(Relaxed)` | Relaxed | 1 | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu/core/source.rs | promote | `self.promoted.store(true, Relaxed)` | Relaxed | 1 | herd7 +handoff; GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu/core/source.rs | unregister | `self.promoted.load(Relaxed)` | Relaxed | 1 | GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu/core/source/attempt.rs | attempt | `self.promoted.load(Relaxed)` | Relaxed | 1 | herd7 +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu/core/source/attempt_tests.rs | cold_attempt | `current.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | pending | `target.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | check_waiters_after_promotion | `cancelled.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | check_waiters_after_promotion | `current.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | check_waiters_after_promotion | `io.promoted.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | check_waiters_after_promotion | `old.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | check_waiters_after_promotion | `other.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | remove_after_edge | `other.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | remove_after_edge | `target.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | replay | `current.0.load(Relaxed)` | Relaxed | 2 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | replay | `io.promoted.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | replay | `old.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | report_between_observation_and_clear_forces_another_read | `target.0.load(Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/source/attempt_tests.rs | wake | `self.0.store(true, Relaxed)` | Relaxed | 1 | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/task/word.rs | apply | `self.bits.fetch_add(bits, SeqCst)` | SeqCst | 1 | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu/core/task/word.rs | apply | `self.bits.fetch_and(!bits, SeqCst)` | SeqCst | 1 | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu/core/task/word.rs | apply | `self.bits.fetch_or(bits, SeqCst)` | SeqCst | 1 | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu/core/task/word.rs | load | `self.bits.load(SeqCst)` | SeqCst | 1 | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu/core/task/word.rs | try_apply | `self.bits.compare_exchange_weak(old, new, SeqCst, SeqCst)` | SeqCst/SeqCst | 1 | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu/core/term.rs | drop | `self.1.fetch_add(1, SeqCst)` | SeqCst | 1 | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/core/term.rs | end | `self.over.store(true, SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri; herd7 term | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu/core/term.rs | is_over | `self.over.load(SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri; herd7 term | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu/core/term.rs | poll | `this.term.over.load(SeqCst)` | SeqCst | 1 | Loom publication_loom; Miri | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu/core/term.rs | replacement_and_withdrawal_release_the_waker_outside_the_lock | `released.load(SeqCst)` | SeqCst | 2 | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/core/timers.rs | read | `self.slot.load(SeqCst)` | SeqCst | 1 | Loom alarm_loom; → GenMC | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu/core/timers.rs | read_first | `self.first.load(SeqCst)` | SeqCst | 1 | Loom alarm_loom; → GenMC; herd7 alarm | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu/core/timers.rs | write | `self.slot.store(value, SeqCst)` | SeqCst | 1 | Loom alarm_loom; → GenMC; herd7 alarm | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu/core/token.rs | arm | `bits.fetch_or(1 << worker, SeqCst)` | SeqCst | 1 | Loom call_loom; GenMC park | Order arming, observation and claim against competing publication. |
| ritsu/core/token.rs | claim | `bits.fetch_and(!(1 << worker), SeqCst)` | SeqCst | 1 | Loom call_loom; GenMC park | Order arming, observation and claim against competing publication. |
| ritsu/core/token.rs | sees | `bits.load(SeqCst)` | SeqCst | 1 | Loom call_loom; → GenMC | Order arming, observation and claim against competing publication. |
| ritsu/core/token.rs | set | `word.swap(NOTIFIED, SeqCst)` | SeqCst | 1 | Loom call_loom; iRC11 core_token; herd7 seat; GenMC park | One seat RMW order links park, notification and consumption. |
| ritsu/core/token.rs | take | `word.swap(EMPTY, SeqCst)` | SeqCst | 1 | Loom call_loom; iRC11 core_token; GenMC park | One seat RMW order links park, notification and consumption. |
| ritsu/core/token.rs | try_park | `word.compare_exchange(EMPTY, PARKED, SeqCst, SeqCst)` | SeqCst/SeqCst | 1 | Loom call_loom; herd7 seat; GenMC park | One seat RMW order links park, notification and consumption. |
