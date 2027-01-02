# Correctness fixes in other async libraries, 2024-12-30 to 2026-12-30

One regression required a runtime fix: an empty borrowed file read now
returns zero without waiting for a blocking worker (Tokio #7139). This
supplements the [runtime comparison](security-runtime.md) and [protocol
comparison](security-protocols.md). Their verdict counts have not changed.
In particular, Tokio #8057 and #8408 are different blocking-pool failures:
stranded work after sharding and counting a scheduler as a blocking worker.

Versions below identify a release containing the fix, not necessarily the
first backport. Numbers are pull requests in the linked repository unless
marked as issues. Follow the numbers in the changelog for the patches and
linked reports. Rows sharing a mechanism across releases use the same
witness. The right column names Rust tests (search `git grep 'fn NAME('`),
except where marked proof, dependency or absent. A test exercises a schedule
or input, not all schedules. A proof covers only its stated model or function.
No inference about speed or about other versions of dependencies follows.

## Runtime

[Tokio 1.43.0–1.55.1](https://github.com/tokio-rs/tokio/blob/tokio-1.55.1/tokio/CHANGELOG.md),
including maintenance releases and the 1.38.2 and 1.42.1 broadcast backports. Paths below are in `crates/ritsu` unless
marked core (`ritsu-core-proto`). See also the earlier [task and waker
rows](security-runtime.md#tasks-and-wakers) for destructor panics.

| Release and failure | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.43 #6986 join observer retained | Join completion takes its observer | `no_waker_stays_behind_after_the_end` (core), `shutdown_resolves_only_the_latest_observer_once` |
| 1.44.1 #7216 deferred wake inside blocking code | No `block_in_place` context; blocking work has separate threads | `blocking_workers_receive_independently_and_drain_after_panic` |
| 1.46 #7372 blocking a local task set during poll or destruction | No blocking-in-place API; a nested tick cannot take the outer task | `pending_job_keeps_its_slot_across_reentrant_dispatch_and_growth` |
| 1.47.2 #7622 coalesced wake lost publication | Wake still synchronizes with poll; see [memory contracts](memory.md) | `notification_before_pending_survives_and_coalesces`, `only_a_runtime_wake_can_bypass_publication` (core) |
| 1.50 #7835 parking despite deferred work | Owner checks notifications on return to park | `remote_wakes_race_with_parking` |
| 1.50 #7879 blocking before deferred wakes | No pre-block deferred list | `parked_root_handles_timer_socket_and_external_wakes` |
| 1.50 #7910/#7918/#7922 counting idle threads twice on shutdown | Elastic pool changes the idle count under its state lock | `jobs_racing_idle_exits_all_run`, [blocking proof](blocking-proof.md) |
| 1.52.1 [#8057](https://github.com/tokio-rs/tokio/pull/8057), [issue #8056](https://github.com/tokio-rs/tokio/issues/8056) sharded blocking queue (#7757) hangs; 1.55 #8532 shard starves | One FIFO per class, not per worker | `a_full_queue_makes_submitters_wait_and_the_limit_holds` |
| 1.52.4 #8222 hook scheduling work skips driver | No before-park hook; busy roots still service I/O | `local_fifo_services_busy_timer_external_and_socket_peers` |
| 1.52 #8029 local overflow displaces older work | Admission refuses excess instead of moving half a queue | `capacity_is_exact_and_one_worker_starts_tasks_in_order` |
| 1.53 #8078 zero RNG seed never changes | No random seed for inbox selection; directory wraps deterministically | `directory_wraps_across_words_and_excludes_self` |
| 1.53 #8093 constructor overflows stack with inline timer wheel | No array of wheel levels on constructor stack | `defaults_start_and_invalid_options_are_refused` |
| 1.53.2 #8562 rejected job destructors under lock | `Elastic::admit` releases state before job captures | `a_failed_thread_start_matters_only_without_any_thread` checks `try_lock` in drop |
| 1.54 [#8408](https://github.com/tokio-rs/tokio/pull/8408), [issue #8406](https://github.com/tokio-rs/tokio/issues/8406) first blocking thread refused | Elastic counts only its own workers and returns `NoThread` | `a_failed_thread_start_matters_only_without_any_thread` |
| 1.54.2 #8867 join wake panic escapes task harness | `reply::resolve` publishes before isolating the wake | `join_observer_panics_cannot_lose_the_result` |
| 1.54.2 #8868 replaced join waker panics | Replacement commits before retiring the old observer | `join_observer_panics_cannot_lose_the_result` |
| 1.54.2 #8869 panic payload destructor panics | Secondary failures isolated in task cleanup | `hostile_secondary_payload_cannot_interrupt_a_detached_batch`, `a_panic_ends_one_task_only` (core) |
| 1.54.2 #8870 local wake panic loses task | Wake and retirement are distinct | `a_terminal_self_wake_cannot_strand_clones_or_hide_the_original_panic` |
| 1.54.2 #8880 current-thread driver lost during park | Driver failure wakes remaining listeners | `hostile_callback_cannot_interrupt_failure_broadcast` |
| 1.55 #8752/#8836 rejected blocking job runs later (including sharded queues) | Failed first start returns the job and place | `a_failed_thread_start_matters_only_without_any_thread` |
| 1.55 #8752 worker creation panic; #8766/#8854 temporary OS refusal | `Runtime::start` returns `io::Result`; no Windows commitment-limit retry contract | `defaults_start_and_invalid_options_are_refused`; prototype worker refusal tested in `a_failed_worker_or_lookout_start_unwinds_the_partial_runtime` |
| 1.55 #8819 cloned wakers compare unequal | Standard `Arc` wakers, not separate hand-written clone vtables | `root_and_join_set_child_recognize_their_own_waker_clones` |
| 1.55 #8852 injected work waits for a busy worker | Publication races parking, thieves can serve other owners | `publish_before_during_or_after_park` (core model), `a_blocked_owner_loses_unstarted_jobs_to_parked_thieves` |
| 1.55 #8926 deferred wakes lost on hook panic or return | No deferred hook queue; instrumentation failures disconnect | `remote_hook_failure_disconnects_without_failing_user_poll` |
| 1.55 #8932 panic interrupts deferred wakes | Detached batches finish callbacks | `broadcast_completes_other_callbacks_before_propagating_panic` |
| 1.55.1 [#8961](https://github.com/tokio-rs/tokio/pull/8961) nested caller steals outer parker wake | Parker is an explicit object, not a cached thread-global permit | `park_consumes_one_buffered_or_remote_wake`, `nested_polls_preserve_outer_leases` |

### Channels and synchronization

| Tokio failure | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.44 [#7094](https://github.com/tokio-rs/tokio/pull/7094) panic while dropping queued messages leaks the rest | Detached values have separate unwind scopes | `detached_channel_values_have_independent_unwind_scopes` |
| 1.44.2 #7232 concurrent cloning in broadcast | Share immutable `Arc` values, require appropriate auto traits | `guards_and_handles_are_shared_only_as_far_as_their_values` |
| 1.47.2 #7629 sender with no receivers appears open | Broadcast tracks live cursors | `receiver_boundaries_match_the_live_cursor_set_after_mixed_operations` |
| 1.48 #7587 incorrect try-lock path | Reader and writer exclusion in `sync/locks.rs` | `only_last_reader_wakes_the_latest_writer_observer` |
| 1.49 #7686 closed receiver reports empty | Channel close distinguishes queue drain from temporary emptiness | `bounded_fifo_matches_retries` |
| 1.50 #7886 oneshot retains abandoned reader | `Receiver::drop` takes the observer while sender lives | `dropping_a_waiting_receiver_releases_its_waker_before_send` |
| 1.51 #7991 closed batch receive with nonempty output panics | `recv_many` counts appended entries only | `closing_and_writer_chain` |
| 1.51 #7996 earlier broadcast consumes later single notification | Broadcast `Event` and single-credit notification are separate primitives | `broadcast_snapshots_only_current_listeners`, `notify_preserves_distinct_waiters_and_merges_unused_redelivery` |
| 1.52.3 #8062 queue length underflow | Queue and count inspected together | `bounded_fifo_matches_retries` |
| 1.52.3 #8074 disconnect with outstanding reservation | No channel permit handed to callers; admission commits with enqueue | `spsc_mpsc_fifo_and_drain` |
| 1.52.3 #8075 reservation release fails to notify | Blocked send cancellation transfers its turn | `cancelled_send_receive_and_disconnect_drop_once` |
| 1.53 #8095 dropped receiver retains registered waker | Waiting receive owns registration | `repoll_replaces_observer_and_drop_unregisters_before_broadcast` |
| 1.53 #8260 partial reservation cancellation misses receiver | No multi-place reservation; queued writers take one place | `closing_and_writer_chain` |
| 1.53.2 #8542 permit leaked on panic | Grant has an owner during delivery | `delivery_drop_returns_a_credit_before_exposing_an_owned_permit` |
| 1.53.2 #8546 mpsc block reclamation wraps | No wrapping block-index reclamation in the FIFO | `fifo_holes_across_nodes_keep_replacement_ownership` |
| 1.53.2 #8548 impossible permit request | One credit per acquire | `capacity_boundaries` |
| 1.53.2 #8554 JoinSet observer drop under lock | `Next` retires the parent after unlocking | `join_set_retires_the_parent_outside_the_ready_lock` checks replacement and cancellation |
| 1.53.2 #8558 last receiver wakes under broadcast lock | No sender-side closed waiter; receiver delivery follows publication | `broadcast_wakes_before_eviction` |
| 1.53.2 #8560 permit returned twice on panic during send | Commit precedes callbacks | `committed_value_and_turn_survive_failing_callbacks` |
| 1.53.3 #8618 duplex wakers dropped under lock | Pipe retires observers after unlocking | `pipe_replacement_unlocks_before_retiring` |
| 1.54 #8371 exhausted budget breaks lock FIFO | Contended locks register even without budget | `blocked_locks_join_the_fifo_on_the_first_exhausted_poll` |
| 1.54 #8405 merged count truncated | No merge or split; semaphore uses `usize` | `capacity_boundaries` |
| 1.55 #8645 barrier wakes before resetting generation | Round identity changes before old waits retire | `old_round_cannot_join_or_cancel_a_later_barrier` |
| 1.55 #8654 accepted unbounded send invisible at close | Acceptance and publication under one channel lock | `an_unbounded_send_is_visible_when_its_wake_closes_the_channel` |
| 1.55 #8910 sender close waker kept after send | No oneshot sender `closed` future; receiver observer consumed on send | `sender_callback_can_finish_after_a_repoll_and_receiver_drop` |
| 1.55.1 #8979 broadcast destructor under mutex | Detached history reclaimed outside lock | `reclaimed_broadcast_prefix_runs_destructors_outside_the_history_lock` |

No semaphore close, forget or configurable maximum reader count here
(#8021, #8529, #8935, #8076). Do not infer fairness for a forgotten acquire;
see the [open runtime items](security-runtime.md#summary).

### Time, descriptors and transfers

Also checked [mio 1.0.4–1.2.6](https://github.com/tokio-rs/mio/blob/master/CHANGELOG.md),
[polling 3.8.0–3.12.0](https://github.com/smol-rs/polling/blob/master/CHANGELOG.md)
and [async-io 2.4.1–2.7.0](https://github.com/smol-rs/async-io/blob/master/CHANGELOG.md).
Async-io reports build, dependency and API changes, not a separate runtime
fix. The fallback locks async-io 2.7.0 and polling 3.12.0. Native paths do
not use their poller. No Windows named pipe, peer credential, WASI parking,
raw event-vector append or task dump API. No conversion of Unix socket
addresses from raw lengths; `UnixListener::accept` returns just the stream.

| Failure (Tokio unless named) | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.53 #8169 reset changes timer runtime | Clock associated with timer | `a_timer_keeps_its_clock_on_other_threads` |
| 1.53.1 #8252 insertion races cancellation | Timer removal serialized with firing | `a_timer_is_fired_or_cancelled_and_leaves_no_count` (core model) |
| 1.53.2 #8550 cancellation retains waker | Timer drop removes registration | `a_dropped_clock_and_timer_release_their_wakers` |
| 1.53.2 #8552 timer drops waker under lock | Deadline observers detached first | `hostile_wakers_stop_neither_the_owner_nor_other_timers` |
| 1.53.2 #8570 shutdown rotates through distant deadlines | No wheel walk to end of time | `a_runtime_stops_with_timers_pending` |
| 1.53.3 #8595 paused time jumps despite ready I/O | Automatic advance sees runnable tasks, not sockets; [hold the clock](time.md#order-and-limits) during external I/O | `a_hold_keeps_a_socket_wake_ahead_of_virtual_timeout`, `idle_executor_visits_deadlines_in_order` |
| 1.54 #8334 wrapped top wheel slot expires incorrectly | Ordered deadlines, no wheel slot reuse | `absolute_deadlines_past_the_tick_range_stay_pending` |
| 1.54 #8385 interval deadline overflow | Checked phase advance | `skip_exact_boundary_and_exhaustion` |
| 1.54 #8497 shutdown timeout overflow | Checked far times | `a_time_without_an_end_is_no_failure` (core) |
| 1.54.1 #8692 timer reset races old firing | Each interval tick uses a new timer | `other_threads_reset_move_and_drop_timers`, `cancellation_or_expiration_owns_the_observer_once` (model) |
| 1.55 #8679 fractional tick oversleep | Test clock uses deadlines, not a millisecond wheel | `a_fractional_advance_is_not_counted_again_when_parking` starts 900 µs into a tick |
| 1.55 #8699 manual clock change leaves driver asleep | Clock resumes pending timer | `one_resume_wakes_an_existing_timer_without_a_repoll` |
| mio 1.1 #1895 peek after WouldBlock stops getting events | Socket peek uses readiness retry | `peek_leaves_data_for_the_next_read`, `data_before_or_after_subscription_is_never_lost` |
| mio 1.2.1 #1948 long epoll timeout changes sign | Far deadline must not suppress a nearer one | `the_farthest_deadline_neither_fires_nor_delays_others` |
| mio 1.2.3 #1998 Unix accept not rearmed | Subscribe again after draining the listener | `unix_accept_rearms_after_each_empty_queue` connects after two separate Pending polls |
| mio 1.2.5 #2027 user event lacks read flag | Wake routed by interrupt identity, not user socket flags | `parked_root_handles_timer_socket_and_external_wakes` |
| mio 1.2.6 #2068 accepted address too long | No accepted address conversion | `unix_addresses_and_datagrams_by_path` |
| mio 1.2.6 #2069 abstract address shortened | No raw abstract-name encoder | Absent; std owns socket addresses |
| polling 3.8 #230 event list cleared instead of appended | Native batch consumed once, never promises append | `sparse_native_batch_delivers_every_live_callback_once` |
| polling 3.12 #250 stale timerfd work on indefinite wait | Native owner tracks alarms separately | `an_owner_with_only_the_farthest_deadline_can_sleep` |
| polling 3.12 #260 deleting unknown source returns inconsistent errors | Removal tied to the original registration | `an_evicted_wrapper_cannot_remove_the_next_owner` |
| polling 3.12 #270 spurious WouldBlock on poll backend | Native retry checks before sleeping | `readiness_recheck_consumes_edge_before_subscription`; fallback dependency fixed |
| 1.44 [#7166](https://github.com/tokio-rs/tokio/pull/7166) importing a blocking socket stalls the executor | `from_std` sets nonblocking mode through `Async::new` | `std_sockets_convert_both_ways` |
| 1.46 #7290 TCP shutdown after peer close | `close_write` normalizes NotConnected, raw shutdown exposes OS result | `cancelled_writer_task_sends_eof_and_peer_close_is_harmless` |
| 1.48 #7604 UDP peek loses sender or mishandles errors | Socket `peek_from` returns address and original packet remains | `peek_leaves_data_for_the_next_read` |
| 1.50 #7872 short write drains readiness incorrectly | No short-write drain inference | `cancelled_writer_resumes_after_confirmed_prefix` |
| 1.50 #7773 / 1.53.2 #8540 failed deregistration and late events | Identity not a reusable bare fd | `delayed_dispatch_cannot_wake_a_reused_descriptor`, `failed_change_rolls_back_before_a_borrowed_descriptor_is_reused` |
| 1.51.1 #8001 UDP receive misses pending error | Linux dispatch passes ERR as end to both directions | `directions` in [readiness proof](../crates/ritsu/proofs/readiness.rs) |
| 1.54 #8331 readiness generation truncated | Full-width latch checked against new report | `short_tcp_read_cannot_consume_a_new_report_or_terminal_state` |
| 1.54 #8435 readiness clear loses shutdown | Stop makes latch terminal | `drained_waiters_wake_on_half_or_full_close` |
| 1.54 #8511 oversized backlog becomes negative | `SocketBuilder::listen` saturates at signed maximum | `a_backlog_above_the_signed_range_still_accepts_connections` (OS may also clamp) |
| 1.54 #8526 Unix half-close returns NotConnected | Shared split close helper | `close_write_reaches_every_stream_and_wrapper` |
| 1.55 #8593 short pipe read treated as drained | TCP-only shortcut; Unix rechecks | `unix_short_boundary_with_queued_bytes_is_not_a_drain`, `output_drains_both_pipes_beyond_their_capacity` |
| 1.55 #8706 observer dropped under driver lock | Registration retirement outside lock | `a_forgotten_waiter_that_fails_does_not_poison_the_lock` (core) |
| 1.55 #8924 partial write clears readiness | Writes wait only on WouldBlock | `cancelled_writer_resumes_after_confirmed_prefix` |
| 1.55 #8931 capped read clears readiness | `drain_read` requires request below 1 GiB | [Executable predicate proof](../crates/ritsu/proofs/readiness.rs), not a kernel proof |
| 1.43 #7054 exposing uninitialized blocking input | File buffers expose confirmed extent only | `malformed_count_never_exposes_spare_capacity_as_initialized` |
| 1.53 #8251 zero request mistaken for EOF | No chain adapter; empty stream read does not consume | `an_empty_buffer_reads_zero_at_once` |
| 1.54 #8323 empty operation blocks | Memory pipe short-circuits empty buffers | `wraparound_partial_prefix_and_drain_after_close` |
| 1.54 #8397 zero capacity pipe never advances | `channel::pipe::pipe` asserts positive capacity | `a_pipe_cannot_start_without_room_for_a_byte` |
| 1.54 #8400 error loses partial UTF-8 input | Buffered delimiter reads append bytes | `a_partial_character_survives_an_input_error` |
| 1.54 #8417/#8432/#8448/#8453/#8455/#8460 interrupted operations stop early | Checked transfer retries interruption; listener recheck cannot park on it | `one_checked_read_repeats_interruptions_and_refuses_impossible_counts`, `interrupted_stream_recheck_is_not_an_idle_wait` |
| 1.54 #8424 stalled copy leaves bytes unflushed | `CopyState::run` explicitly does not flush; protocol owns flush | `continue_reaches_a_waiting_peer_on_a_buffered_stream` |
| 1.54 #8494 zero capacity reader looks ended | `BufReader::with_capacity` rejects zero | `limit_failure_and_overconsumption_preserve_prefix_and_suffix` |
| 1.55.1 #8948 copy reads again after EOF | Copy keeps terminal state | `copy_cancellation_preserves_loan_suffix_and_terminal_state` |

### Files, subprocesses and completion I/O

| Tokio failure | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.44 [#7139](https://github.com/tokio-rs/tokio/pull/7139) empty file read queues blocking work | `File::read` returns zero before acquiring the cursor or submitting a job | `an_empty_file_read_does_not_wait_for_a_worker` failed with the only worker occupied before the early return |
| 1.44 [#7160](https://github.com/tokio-rs/tokio/pull/7160) kill after wait fails | Reaped child has no active PID | `a_cancelled_wait_can_be_repeated_until_killed` repeats both kill calls after wait |
| 1.47.1 #7494 early pidfd wake panics | Recheck exit and replace watcher | `a_descriptor_is_used_and_replaced_if_it_reports_too_early` |
| 1.47.2 #7672 process wait after runtime change depends on error text | `Child::wait` retries by state, not a formatted shutdown message | `a_cancelled_wait_can_be_repeated_until_killed` |
| 1.49 #7724 ring denied by policy | Strict setup preserves errno; automatic selection can use blocking I/O | `a_filter_keeps_its_reason`, `automatic_setup` |
| 1.49 #7786 interrupted ring write loses progress | `FileSystem::write` uses std, not a ring write loop; single ring receipts preserve errno | `completion_status_preserves_extent_or_errno`, `tree_round_trip_and_missing_path` |
| 1.50 #7815 unsupported ring opcode | Probe required operations before accepting work | `an_old_kernel_and_a_missing_operation_are_unsupported` |
| 1.51.1 #7983 abandoned open leaks fd | Owner retains outstanding resources | `native_reaper_closes_descriptor_after_abandoned_reply` |
| 1.53 #8277 completion queue overflow | Refill limited by unfinished slots, CQ at least as large as depth | `first_vacancy`, `receipts_preserve_live_credits`; kernel queue sizing assumed |
| 1.53.2 #8566 completion wake panic loses ring | Isolate completion callbacks | `panicking_pool_waiter_cannot_strand_other_flights` |
| 1.53.2 #8572 read length truncates to u32 | Submission rejects above signed completion range | `submission_uses_only_the_initialized_extent` |
| 1.53.3 #8185 failed submit after push releases live data | Distinguish consumed prefix and unentered tail | `native_loss_with_unentered_tail_never_replays_writes` |
| 1.54 #8165 ring used without a driver | Automatic selection falls back at setup, before admission | `a_missing_operation_ends_the_setup_and_automatic_choice_falls_back` |
| 1.54 #8291 file left busy after failure | Cursor loan returned on error | `cursor_loan_survives_short_read_eof_and_syscall_error` |
| 1.54 #8506 stdout job lost on shutdown | Admitted work drains independently | `abandoned_drain_preserves_admitted_jobs_and_rejects_waiters`, `input_reaches_output_unchanged` |
| 1.54.2 #8634 ring shutdown loses outstanding operations | Owner drains or transfers ownership | `native_shutdown_preserves_buffer_identity_and_cancel_outcome` |
| 1.54.2 #8785 cancelled resources released inside ring lock | Retirement callbacks may reenter | `retirement_callback_can_reuse_only_exited_capacity` |
| 1.55 #8359 failure after spawn leaves zombie | `Command::launch` installs kill-on-drop handle before fallible setup | `kill_on_drop_covers_handles_and_cancelled_output` exercises handle cleanup |
| 1.55 #8619 ChildStdin shutdown leaves writer open | `close_write` removes pipe | `close_write_ends_the_input_of_a_child` |
| 1.55 #8642 saved write error overtakes operation | No saved background write error slot; cursor returns operation result | `vectored_cursor_returns_allocations_on_eof_and_error` |
| 1.55 #8650 signal socket setup aborts | `Signal::new` propagates the socket pair error | `an_owner_needs_no_timer_thread_and_falls_back_to_it` with `signal` checks EMFILE in a child |
| 1.55 #8726 failed ring registration leaks setup | Setup owns budget until success or drop | `invalid_setup_refunds_capacity` |
| 1.55 #8750 exit just before orphan insertion | Reaper owns dropped child, not just an exit notification | `many_dropped_children_are_all_reaped` |
| 1.55 #8751/#8768 metadata races buffered write | No deferred file-write buffer in cursor | `vectored_and_positioned_io_preserve_cursor` |
| 1.55 #8907 pipe shutdown leaves reader blocked | Pipe closes and notifies | `close_write_wakes_a_pending_pipe_reader_and_defaults_to_unsupported` |
| 1.55 #8930 stdout shutdown loses pending output | One write waits for confirmed progress | `a_full_nonblocking_output_is_waited_for_and_never_duplicated` |
| 1.55.1 #8779 panic while finishing ring operation | Callback failures do not interrupt later receipts | `callback_panics_cannot_abort_later_file_receipts` |

No seekable buffered adapter (#8574, #8599, #8835) or asynchronous directory
iterator with a retained join handle (#8956). See [the descriptor comparison](security-runtime.md#descriptors-and-readiness)
for the distinct, still open macOS inheritance window.

## HTTP/1 and client pools

[hyper 1.6.0–1.13.1](https://github.com/hyperium/hyper/blob/v1.13.1/CHANGELOG.md)
and [hyper-util 0.1.11–0.1.23](https://github.com/hyperium/hyper-util/blob/master/CHANGELOG.md).
Compare `ritsu-http-proto` framing with `ritsu-http` connection ownership,
not just with the hyper dependency used via `ritsu-compat`. There is no
SOCKS client, automatic proxy matcher, tracing span attached to each request,
FFI, automatic HTTP version detector or HTTP/2-to-1 conversion in Ritsu.

| Failure (hyper unless named) | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.6 #3828 header timeout not restarted between requests | Server idle and header waits | `each_wait_has_its_own_timeout` |
| 1.7 #3887 cached Date inaccurate | Date generation and supplied field precedence | `dates_cover_leap_years`, `dated_response_supplies_only_a_missing_date` |
| 1.8 #3952 missed write wake | Duplex sender and receiver polled together | `an_echo_larger_than_every_buffer_does_not_stall` |
| 1.8.1 #3977 recheck spins; 1.10 [743a3ba0](https://github.com/hyperium/hyper/commit/743a3ba0706fde95e2095ad42ffefe219d807117) corrected retry | Blocked writes must leave a turn for response | `a_stalled_upload_looks_for_an_early_response_before_failing` |
| 1.9 #4002 configured parser bypassed | Server feeds configured limits to parser | `every_body_has_a_limit_by_default`, `each_limit_holds_at_its_boundary` |
| 1.9 #4011 case-sensitive trailer lookup | Byte field names looked up without case | `encoded_messages_parse_back` checks mixed-case lookup |
| 1.9 #4043 trailers force close | Drain through the last trailer before next request | `drain_at_the_limit_waits_for_the_last_trailer_at_every_split` |
| 1.10 #4056 large body narrowed before read on 32-bit | `BodyDecoder` limits read to available prefix | `wire_numbers_accept_u64_max_and_reject_the_next_integer` includes 2^32; needs 32-bit execution for narrowing |
| 1.10 #4069 dropped dispatcher silently ends body | No detached dispatcher; incomplete framing is an error | `unusable_connections_are_recognized` |
| 1.10.1 #4086 half-close spins against open upload | Duplex response can finish before upload | `a_refusal_is_readable_after_the_server_stops_reading` |
| 1.11 #4018 buffered output lost at shutdown | Final flush precedes close | `complete_output_is_flushed_and_closed_but_a_truncated_one_is_not` |
| 1.11 #4093 parser buffer exceeds maximum | Incremental field and head limits | `each_limit_holds_at_its_boundary` |
| 1.11 #4107 duplicate trailers overwritten reading | `Headers` appends each occurrence | `encoded_messages_parse_back` |
| 1.11 #4108 legal final trailer rejected at limit | Parser counts fields, not terminator | `each_limit_holds_at_its_boundary` |
| 1.11 #4118 duplicate trailers overwritten writing | `encode_last_chunk` iterates all values | `encoded_messages_parse_back` |
| 1.11 #4124 length retained before transfer coding | Both orders rejected | `every_split_point_gives_the_same_result` |
| 1.11.1 #4110 request close still pooled | Managed connection fields and finished-only reuse | `invalid_requests_send_nothing_and_keep_the_connection`, `the_pool_reuses_only_finished_connections_of_the_same_origin` |
| 1.11.1 #4143 write recheck leaves buffered bytes | Server explicitly flushes permission to send body | `continue_reaches_a_waiting_peer_on_a_buffered_stream` |
| 1.11.1 #4147 partial terminator changes parsing | Strict CRLF across splits | `every_split_point_gives_the_same_result` |
| 1.11.1 #4152 TE trailers missed in mixed list | No automatic TE negotiation; explicit trailer output | `encoded_messages_parse_back` |
| 1.12 #4196 rewriting Connection loses options | No hop-by-hop forwarding; managed framing fields | `injection_is_rejected_without_output` |
| 1.12 [#4201](https://github.com/hyperium/hyper/pull/4201) later keep-alive overrides close | `wants_keep_alive` looks for close first | `close_wins_over_later_keep_alive` |
| 1.12 #4208 stale demand after dispatch | Exclusive connection loan, not shared send readiness | `the_pool_reuses_only_finished_connections_of_the_same_origin` |
| 1.12 #4223 explicit transfer coding plus length | Encoder owns framing | `injection_is_rejected_without_output` |
| 1.12 #4224 implicit chunking plus length | Body length is a single enum | `streamed_bodies_are_framed_and_checked` |
| 1.13 #4222 pending requests stranded during shutdown | No shared dispatch channel; dropped requests release pool places | `cancelled_and_timed_out_connects_return_both_places` |
| 1.13 #4247 ready reported for a busy connection | One response holds a loan until finished | `a_request_that_is_only_kept_can_hold_a_place` |
| 1.13 #4248 close added to switching response | Successful upgrade hands off transport | `a_handler_takes_the_stream_with_early_bytes` |
| 1.13 #4264 response exposes conflicting lengths | Reject instead of normalizing | `status_lines_and_response_framing` |
| 1.13 #4270 final chunk short of promised length | Streaming length checked at finish | `streamed_bodies_are_framed_and_checked` |
| 1.13.1 #4292 rejected upgrade leaves waiter | Upgrade returned directly or refused | `an_impossible_upgrade_is_an_ordinary_error_response`, `a_client_accepts_only_an_offered_protocol` |
| 1.13.1 [#4300](https://github.com/hyperium/hyper/pull/4300) Continue overtakes previous body | Server sequential exchange output | `continue_is_sent_only_when_the_body_is_wanted` compares both responses and interim bytes |
| util 0.1.13 more informative connection error lost | Dial records failures by input position | `stable_starts_and_original_last_error` |
| util 0.1.13 IPv6 preference not applied | Family ordering follows the input, not a fixed IPv6 preference | `random_lists_follow_the_rules` |
| util 0.1.14 forced IPv6 overrides resolver order | Dial attempts follow caller addresses with fallback | `stable_starts_and_original_last_error`, `a_silent_address_does_not_hold_up_the_next` |
| util 0.1.16 repeated idle checks | Pool expiry is checked on use | `idle_limits_and_expiry_hold` |
| util 0.1.18 timer ignores paused clock | Ritsu timer retains originating clock | `a_timer_keeps_its_clock_on_other_threads` |
| util 0.1.21 #292 idle timer outlives pool | Idle streams belong to client, no periodic pool task | `the_last_client_releases_idle_streams` |
| util 0.1.21 #296 shared connect error strands waiters | No shared connect future; failed attempt returns its place | `waiting_for_a_place_times_out_and_failures_return_places` |
| util 0.1.21 #297 cloned cache loses readiness | Pool tracks loans, not cloned service readiness | `limits_hold_under_concurrent_and_cancelled_requests` |
| util 0.1.21 #298 pool waiters overtaken | FIFO admission | `requests_over_the_limit_wait_in_order` |
| util 0.1.21 #299 cancellation loses next connect | Places returned on drop | `cancelled_and_timed_out_connects_return_both_places` |
| util 0.1.21 #315 CONNECT accepted by prefix | Parse whole response head | `connect_opens_a_tunnel_or_returns_the_refusal`, `status_lines_and_response_framing` |
| util 0.1.22 cancellation cancels a successor | No singleton connection attempt | `limits_hold_under_concurrent_and_cancelled_requests` |
| util 0.1.22 local address family ignored without racing | `SocketBuilder::connect` takes one remote address and has no local-address filter | Absent; `builder_options_apply_before_bind_and_connect` exercises direct connect |
| util 0.1.22 version detection has no deadline | No auto detection; HTTP/2 preface has its own deadline | `d8_preface_partial_frame_and_idle` |
| util 0.1.23 write-all loops on zero | Transfer rejects zero progress | `invalid_and_zero_counts_cannot_advance` |

## HTTP/2

[h2 0.4.8–0.4.21](https://github.com/hyperium/h2/blob/v0.4.21/CHANGELOG.md)
and [0.3.27](https://github.com/hyperium/h2/blob/v0.3.27/CHANGELOG.md).
The server state machine is in `ritsu-http-proto/src/h2`. Driver tests
including D numbers exercise `ritsu-http/src/h2` via `perf/h2-server`,
not a supported HTTP/2 service. No HTTP/2 client, push streams, upgraded
CONNECT tunnel or dynamic HPACK encoder here. In particular, h2 0.4.16
and .20 push counts, .20 missing response status, hyper #3967/#4102/#4198,
#4042/#4237/#4242/#4275 and hyper-util 0.1.11 HTTP/2 WebSocket forwarding
have no such counterpart. The lock selects h2 0.4.21 and hyper 1.13.1.

| Failure (h2 unless named) | Ritsu counterpart | Witness |
| --- | --- | --- |
| 0.3.27 local error fails to wake | Driver aborts handler and settles receipts | `d1_cancel_both_ways_and_hold_permits_until_join` |
| 0.4.8 implicit reset at wrong time | Handler and endpoint have distinct lifetimes | `handed_off_endpoint_keeps_its_receipt_after_handler_join` |
| 0.4.8 window decremented for send-closed stream | Stream state gates grants and sends | `half_window_grants_never_precede_consumption_or_follow_stream_end` |
| 0.4.8 closed stream holds capacity | Reset releases queued capacity | `d6_reset_returns_queued_capacity_immediately` |
| 0.4.8 flush after shutdown | Final output is flushed before ending | `a_connection_that_ends_in_order_did_not_fail` |
| 0.4.8 pending shutdown spins | Drain deadline bounds the last wait | `a_peer_that_never_closes_is_left_after_the_drain_timeout` |
| 0.4.10 failed stream reports clean end | Reset distinct from completed data | `server_states_and_late_frames` |
| 0.4.11 clean end confused with missing TLS close | Intentionally strict TLS truncation after plaintext | `eof_without_close_notify_is_an_error_after_the_plaintext` |
| 0.4.12 reset history limits | No reset history queue; state uses retired stream numbers | `retired_frames_preserve_connection_state_without_delivery` |
| 0.4.13 padding not credited immediately | Charge frame length and return non-data bytes | `wire_padding_discard_and_replayed_consumption` |
| 0.4.13 unusable streams take capacity | Grant only against active output | `blocked_stream_yields_to_its_sibling_then_resumes_on_credit` |
| 0.4.14 padded reset leaks credit | Cancel after partial input | `cancel_during_trailers_releases_padded_data_once` |
| 0.4.14 cancelled reservation leaks credit | Release accepted unsent bytes | `abandon_or_reset_before_selection_reclaims_accepted_bytes` |
| 0.4.14 DATA after GOAWAY leaks window | Process discarded DATA for connection accounting | `goaway_refusal_and_decode_order`, `discarded_data_after_reset_returns_only_connection_credit` |
| 0.4.14 local reset misses capacity wake | Cancel both endpoints | `d1_cancel_both_ways_and_hold_permits_until_join` |
| 0.4.14 unsent HEADERS escape reset | Reset processed before dispatch | `d2_reset_in_same_read_even_across_a_turn` |
| 0.4.14 GOAWAY closes peer streams | Finish admitted requests | `d13_one_goaway_before_settings_ack_and_finish_admitted_requests` |
| 0.4.15 enormous field block held | Decoded and compressed limits | `budget_boundaries`, `continuation_limits_and_deadlines` |
| 0.4.15 255 padding bytes plus length byte wrap | Wire length and credit use wider counts | `maximum_padding_returns_all_256_octets_of_credit` |
| 0.4.15 library resets missed by state loop | Generated resets charged before further input | `resets_ack_and_control_budgets` |
| 0.4.15 frames before HEADERS accepted | Idle stream state checked | `server_states_and_late_frames` |
| 0.4.15 header count panics | Bounded field count before growth | `budget_boundaries` |
| 0.4.15 zero capacity reported as progress | Blocked output waits for credit | `blocked_stream_yields_to_its_sibling_then_resumes_on_credit` |
| 0.4.15 reset fails to discard buffered DATA | Distinguish unsent from started output | `owned_data_keeps_the_exact_suffix_through_short_writes_and_reset` |
| 0.4.16 too many tiny DATA frames | Shared wire budget plus driver turn | `charged_events_share_their_wire_buckets`, `d9_tiny_frames_yield_to_a_second_connection` |
| 0.4.16 dropped receive stream holds window | Discard returns connection credit | `discarded_data_after_reset_returns_only_connection_credit` |
| 0.4.16 trailer poll misses wake | Trailers delivered through same stream mailbox | `d11_validate_before_commit_and_keep_trailers_separate` |
| 0.4.16 copied fields retain backing memory | Decoded head budget charged at admission | `d3_charge_one_hundred_streams_and_refuse_at_both_limits`, `d15_open_request_heads_of_one_connection_stop_at_one_mib` |
| 0.4.16 reset after completed response destroys readable data | No client response queue; preserve already flushed receipts | `reset_middle_or_fail_flush_preserves_first_receipt` |
| 0.4.16 zero write spins | `Wire::write` cancels on Ready zero, not Pending | `a_zero_write_ends_the_connection_without_retry`, `d5_short_io_and_stalled_writer` |
| 0.4.17 small-frame policy rejects ordinary EOS | Empty final DATA accepted within rate limit | `empty_final_data_after_upload` |
| 0.4.17 HPACK table grows past cap | No encoder table; decoder bounded | `table_updates_and_eviction` |
| 0.4.19/.20 budget stale after window change | Fixed rate independent of flow-control size | `window_growth_on_a_live_download`, `charged_events_share_their_wire_buckets` |
| 0.4.20 conflicting duplicate lengths accepted | Reject second distinct decimal | `malformed_fields_are_stream_errors` |
| 0.4.20 refusals bypass reset limit | Refusal and control budgets | `discarded_upload_needs_reset_and_control_capacity`, `resets_ack_and_control_budgets` |
| 0.4.20 shutdown race | Stop admission, drain or abort and reap | `shutdown_with_every_response_slot_full_aborts_and_reaps_at_grace` |
| 0.4.20 GOAWAY on nonzero stream | Frame header validated before payload | `error_scope_and_checked_sizes` |
| 0.4.21 one empty frame after data penalized | Non-final empty DATA uses the shared tiny-frame budget without ending the upload | `d11_validate_before_commit_and_keep_trailers_separate` receives trailers after non-final empty DATA |
| 0.4.21 newest reset forgotten at capacity | Monotone stream IDs, no eviction list | `retired_frames_preserve_connection_state_without_delivery` |
| 0.4.21 sensitive value indexed on exact hit | Never index even on match | `sensitive_even_on_exact_matches` |
| 0.4.21 GOAWAY debug data lost | Codec preserves opaque suffix, no public client diagnostics | `payloads_and_block_lock` |
| 0.4.21 shrinking SETTINGS leaks send window | Signed window adjustment in order | `window_scopes_and_settings_in_order` |
| 0.4.21 connection failure overwrites clean end | Already completed receipt immutable | `reset_middle_or_fail_flush_preserves_first_receipt` |
| hyper 1.9 #4019 non-UTF-8 Connection panics | Refuse connection fields by name | `a_binary_connection_value_resets_only_its_stream` |
| hyper 1.10 #4061 reserve before data | No credit spent for an idle producer | `blocked_stream_yields_to_its_sibling_then_resumes_on_credit` |
| hyper 1.10 #3998 NO_ERROR after complete response treated as failure | Flush success before resetting unfinished upload | `d12_early_success_flushes_before_65_no_error_resets` |
| hyper 1.13 #4235 rejected CONNECT ends connection | Answer 501 on one stream | `connect_releases_its_head_after_the_501_flushes_without_a_child` |
| hyper 1.13 #4271 only first Connection list stripped | Reject Connection outright, no downgrade | `malformed_fields_are_stream_errors` |
| hyper 1.13.1 #4296 premature NO_ERROR hides missing body | No client body adapter; request counts checked at every end | `content_length_checked_at_each_possible_end` |

The entries above exclude unrelated build, metrics and platform fixes. In
particular there is no configurable log histogram (#8974), alternate timer
wheel, `max_io_events_per_tick` or `event_interval` knob (#8476, #7838).
HTTP/1 and HTTP/2 are separate, so hyper #4236 and #3820 have no matching
version-coercion path or builder setter. Proxy-only fixes do not apply,
including util #302, #307, #308, #309, #310 and the 0.1.23 proxy changes.

## WebSocket and TLS

[tungstenite 0.26.2–0.30.0](https://github.com/snapview/tungstenite-rs/blob/master/CHANGELOG.md)
and [tokio-tungstenite 0.26.2–0.30.0](https://github.com/snapview/tokio-tungstenite/blob/master/CHANGELOG.md)
share the codec fixes; no distinct adapter fix was listed. Ritsu has no
`Utf8Bytes` hash implementation or URL-to-WebSocket-request conversion
(the pathless query note is unreleased). For TLS see [tokio-rustls
0.26.2–0.26.6](https://github.com/rustls/tokio-rustls/releases) and
[rustls 0.23.21–0.23.49](https://github.com/rustls/rustls/releases).
The comparison uses stable releases. `ritsu-tls` requires rustls 0.23.49,
uses buffered connections, and owns its async transport loop. It does not
use `StreamOwned`, `complete_io`, raw public keys, QUIC, ECH, certificate
compression or early data. Dependency rows identify where correctness is
inherited, not a claim that Ritsu tested rustls internals.

| Failure | Ritsu counterpart | Witness |
| --- | --- | --- |
| tungstenite 0.28 Debug formatting changes request | Client writes HTTP wire bytes | `client_and_server_agree_at_every_split` |
| tungstenite 0.29 non-visible header value mishandled | HTTP headers store bytes; handshake control fields checked separately | `encoded_messages_parse_back`, `client_request_cannot_inject_lines` |
| tungstenite 0.30 invalid key length or encoding | Server validates encoded nonce | `server_rejects_invalid_requests` |
| tokio-rustls 0.26.3 [#112](https://github.com/rustls/tokio-rustls/pull/112) suspended handshake flush lost | `handshake` awaits required flights; tickets may remain | `single_byte_progress_completes_handshake_transfer_and_shutdown` checks completed flushes |
| tokio-rustls 0.26.6 [#205](https://github.com/rustls/tokio-rustls/pull/205), [issue #204](https://github.com/rustls/tokio-rustls/issues/204) batched read hides transport error | `TlsReadHalf` defers error after returning bytes | `an_inner_error_after_plaintext_is_kept_for_the_next_read` |
| rustls 0.23.22 #2318, .26 #2422 writer over-reports and panics | Confirmed prefix checked before movement | `invalid_and_zero_counts_cannot_advance`; dependency 0.23.49 for `write_tls` |
| 0.23.24 #2360 incorrect TLS 1.2 session ID accepted | Session negotiation delegated | Dependency 0.23.49 |
| 0.23.24 #2361 resumption across incompatible clients | Separate configs and session policy | Dependency 0.23.49; `an_unknown_session_falls_back_to_a_full_handshake` |
| 0.23.27 #2430 trailing bytes in empty messages | Record decoder delegated | Dependency 0.23.49 |
| 0.23.30/.31 [issue #2584](https://github.com/rustls/rustls/issues/2584) blocked transport stalls | Separate async read and write progress | `a_full_write_blocks_no_read_and_accepts_nothing` |
| 0.23.32/.36 signature combinations incorrectly rejected | Certificate verification delegated | Dependency 0.23.49 |
| 0.23.33 [issue #2709](https://github.com/rustls/rustls/issues/2709) key updates accumulate across data | Record counters delegated | Dependency 0.23.49 |
| 0.23.35 #2734 empty OCSP response emitted | Certificate resolver delegated | Dependency 0.23.49 |
| 0.23.43 malformed ticket length panics | Ticket processing delegated | Dependency 0.23.49 |
| 0.23.45 #3260 changed suite after retry | Handshake state delegated | Dependency 0.23.49 |
| 0.23.45 #3265 handshake crosses record protection boundary | Record state delegated | Dependency 0.23.49 |
| 0.23.46 #3294 invalid certificate request context accepted | Client authentication delegated | Dependency 0.23.49 |
| 0.23.46 #3295 protected change-cipher-spec accepted | Record validation delegated | Dependency 0.23.49 |
| 0.23.46 #3299 session debug exposes secrets | Session value formatting delegated | Dependency 0.23.49 |
| 0.23.46 #3312 early data allowed for wrong identity | No early data | `early_data_configurations_are_refused` |
| 0.23.46 #3332 TLS 1.2 record limit handling | Record counters delegated | Dependency 0.23.49 |
| 0.23.46 #3337 session cache evicts too early | Session storage delegated | Dependency 0.23.49; `a_second_connection_resumes_the_session` |
| 0.23.46 #3342 TLS 1.3 key update delayed | Record state delegated | Dependency 0.23.49 |
| 0.23.46 #3355 unauthenticated key-exchange hint cached | Client cache delegated | Dependency 0.23.49 |
| 0.23.46 [#3333](https://github.com/rustls/rustls/pull/3333) #3304 control-only read looks like EOF | Session distinguishes plaintext exhaustion and close | `an_end_without_close_notify_is_an_error`, dependency 0.23.49 |
| 0.23.46 #3305 flush leaves ciphertext or transport pending | Drain records and flush underlying stream | `flush_and_shutdown_reach_the_end_of_nested_buffers` |
| 0.23.46 #3306 later write ignores fatal error | Shared session stores failure | `a_corrupt_record_fails_both_peers` |
| 0.23.46 #3307 write retries buffer inbound plaintext | Separate reader, bounded output batch | `write_returns_before_a_blocked_peer_and_flush_drains`, `a_full_write_blocks_no_read_and_accepts_nothing` |
| 0.23.47 #3380 exhausted keys still acknowledge writes | Encryption errors delegated | Dependency 0.23.49 |
| 0.23.47 early data ends in wrong record | Configuration refused before handshake | `early_data_configurations_are_refused` |
| 0.23.49 [#3522](https://github.com/rustls/rustls/pull/3522) valid retry dropping incompatible PSK rejected since .45 | Server handshake delegated | Dependency 0.23.49 |

## Additional Tokio changes affecting I/O progress

These are from `Changed`, not the numbered fix counts below. Ritsu need
not use the same initial readiness flags or offer the same sizing knobs.

| Tokio change | Ritsu counterpart | Witness |
| --- | --- | --- |
| 1.48 #7593 file clone loses buffer limit | No per-file size setting to copy; `fs_steps::limit` caps each borrowed read at 64 KiB | `vectored_and_positioned_io_preserve_cursor` checks borrowed reads |
| 1.54 #8449 zero file buffer limit makes a read look finished | `limit(n)` is positive for every positive request | `vectored_and_positioned_io_preserve_cursor` reads data before EOF |
| 1.54 #8454 zero copy buffer prevents progress | `BufferPool` refuses size zero before `CopyState` can acquire a buffer | `pool_cancel_after_selection_restores_capacity` checks InvalidInput for two zero-sized buffers |
| 1.54 #8459 copying a ready source monopolizes the task | `CopyState::pump` charges short writes | `bounded_copy_charges_every_short_write_across_a_budget_yield` |
| 1.54 #8444 newly paired sockets wait for writable readiness | Try I/O before parking | `unix_stream_delivers_data_then_eof` writes on a fresh pair |
| 1.54 #8435 accepted sockets initially lack readiness | No cached-ready prerequisite for first I/O | `std_sockets_convert_both_ways` writes from the accepted end |

## Release reconciliation

The following exclusions account for the remaining numbered fixes. They
are not test passes. For Tokio and hyper compare the `Fixed` or `Bug Fixes`
sections, counting a revert with the original mechanism, and check unstable
and changed sections too. On 2026-12-30 the numbered references in those
fix sections (unique numbers, including references to reverted changes)
reconciled as follows:

| Source | References in rows | Explained outside rows |
| --- | ---: | ---: |
| Tokio | 114 | 43 |
| hyper | 38 plus one commit-only fix | 10 |
| hyper-util (`Fix` bullets, not references) | 15 | 18 proxy, feature, tracing, API or HTTP/2 WebSocket entries |

For h2 the `Fix` bullets reconcile as follows:

| h2 release | Fix bullets | Without a Ritsu equivalent |
| --- | ---: | --- |
| 0.3.27 | 1 | None |
| 0.4.8 | 5 | None |
| 0.4.10, .11, .12 | 1 each | None |
| 0.4.13 | 3 | Parent tracing span |
| 0.4.14 | 6 | None |
| 0.4.15 | 7 | None |
| 0.4.16 | 7 | Pushed stream with informational response |
| 0.4.17 | 2 | None |
| 0.4.20 | 7 | Reserved push count and client response status |
| 0.4.21 | 6 | None |

- Tokio: Windows console handlers, pipes, handles and process waits #7122, #8418, #8826, #8564;
  credentials #8111, #8270, #8589; WebAssembly #7041, #7322, #8747;
  Android socket option size #7889. Task dump internals #8043, #8264,
  #8372, #8445, #8544, #8728 do not run in the diagnostics hooks.
  #7834 and #7699 address overhead. Build, test, macro hygiene, diagnostics
  and documentation only: #6874, #7485, #7638, #7720, #7766, #7929,
  #7977, #7997, #8008, #8196, #8300, #8401, #8419, #8427, #8518, #8609, #8712.
- mio: 1.0.4 #1867 and 1.2.4 #2015 concern platforms without a native
  Ritsu driver. Windows pipes and inheritance #1903, #1921, #1946,
  #1954, #2014, #2022, #2028 are covered by the earlier scope exclusion;
  #1993 changes the BSD wake source, not the macOS one. The other entries
  are build, dependency, API and platform support changes.
- hyper: #4038 is FFI only. For hyper-util, the pool and connector rows
  exclude only proxy-specific policies, feature flags, tracing and the
  HTTP/2 WebSocket client. For polling #264 and async-io #234 the fixes
  concern compilation. tokio-tungstenite lists dependency updates, not a
  second implementation of the handshake fixes. The two rustls projects
  use GitHub releases rather than a versioned list of `Fix` bullets.

### Repeating the review

Match dates to publication times in the crates.io sparse index, not the
order of headings (backports can follow a newer minor). Read each linked
changelog through the previous release, then the linked fixes and their
issue descriptions. For releases with only prose, use the release heading;
for example h2 does not give a PR for each bullet. Search for the analogous
state transition in both the crate and its tests, including the replay
manifest. Check `Cargo.lock` again before relying on a dependency row.
