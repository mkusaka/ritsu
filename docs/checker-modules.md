# Production module inventory

One entry per production Rust source path (including feature-gated and
shared emitters; inline modules are grouped under their source file).
Test-only files are excluded. Model backends that the crate can build
under `ritsu_model` are included, not counted as proofs.

V = Verus source link from [proof coverage](proof-coverage.md); K = Kani
harness that rejects a defect in the file; F = Flux; P = Prusti; A = Aeneas/Rocq; C = Creusot/Why3.
A link means at least one body or shared expansion, not proof of every
function in the file, contract strength, or proof of all its callers.
A dash in the second column of the detailed tables means no cheap
additional contract identified; async, synchronization and OS seams
typically need adapters or a different checker. See the [trust list](checkers.md#caller-bounds-and-trust).

Regenerate with `python3 scripts/checkers/modules.py --update`.

| Crate | Paths | Verus | Kani | Flux | Prusti | Aeneas | Creusot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| ritsu-http-proto | 53 | 44 | 12 | 7 | 4 | 1 | 2 |
| ritsu-ws | 19 | 11 | 3 | 1 | 1 | 1 | 0 |
| ritsu-tls | 20 | 9 | 0 | 0 | 0 | 1 | 0 |
| ritsu | 261 | 134 | 7 | 9 | 0 | 0 | 0 |
| ritsu-core-proto | 30 | 6 | 0 | 0 | 0 | 0 | 0 |

## ritsu-http-proto

| Linked now | Cheap next claim | Source paths under `src/` |
| --- | --- | --- |
| V | P/C: admission and accounting | `body.rs`, `declared.rs`, `h2/hpack/decode.rs`, `h2/settings.rs`, `h2/streams/limits.rs`, `h3/qpack/table.rs` |
| V | — | `collect.rs`, `compact.rs`, `extensions.rs`, `h2/streams/input.rs`, `h3/fields/check.rs`, `h3/fields/join.rs`, `h3/fields/length.rs`, `h3/fields/mod.rs`, `h3/mod.rs`, `h3/qpack/decode.rs` |
| V | — | `h3/qpack/mod.rs`, `h3/qpack/types.rs`, `h3/settings.rs`, `incoming.rs`, `message.rs` |
| — | — | `date.rs`, `h2/hpack/mod.rs`, `h2/hpack/tables.rs`, `h2/mod.rs`, `h2/streams/fields.rs`, `h2/streams/mod.rs`, `lib.rs` |
| K | — | `encode.rs` |
| V, F | F: lengths and indices | `field_line.rs`, `packed.rs`, `plain.rs` |
| V, K, F, P | F: lengths and indices | `framing.rs` |
| V, K | — | `h2/frame.rs`, `h3/qpack/encode.rs`, `h3/qpack/stream.rs`, `parse.rs` |
| V, F, P, C | F: lengths and indices | `h2/frame_bytes.rs` |
| V, K | F: lengths and indices | `h2/hpack/bits.rs`, `h3/qpack/number.rs`, `h3/varint.rs` |
| V, F, P | F: lengths and indices | `h2/hpack/bounds.rs` |
| V, K | P/C: admission and accounting | `h2/hpack/encode.rs`, `h3/frame.rs`, `outgoing.rs` |
| — | P/C: admission and accounting | `h2/hpack/huffman.rs` |
| V | A: transitions | `h2/streams/machine.rs`, `h3/streams.rs`, `selection.rs` |
| V, F, P, A, C | P/C: admission and accounting | `h2/streams/rules.rs` |
| V | F: lengths and indices | `h3/qpack/line.rs`, `headers.rs`, `scan.rs` |

## ritsu-ws

| Linked now | Cheap next claim | Source paths under `src/` |
| --- | --- | --- |
| V | F: lengths and indices | `chunk.rs`, `utf8.rs` |
| — | — | `connection.rs`, `error.rs`, `handshake.rs`, `head.rs`, `http.rs`, `lib.rs`, `session.rs`, `split.rs` |
| V, K | P/C: admission and accounting | `frame.rs` |
| V, K | F: lengths and indices | `frame/mask.rs` |
| V, K, F | F: lengths and indices | `frame/rules.rs` |
| V | — | `message.rs`, `public_error.rs` |
| V | P/C: admission and accounting | `outgoing.rs` |
| V, P, A | A: transitions | `port_steps.rs` |
| V | A: transitions | `shutdown.rs`, `waits.rs` |

## ritsu-tls

| Linked now | Cheap next claim | Source paths under `src/` |
| --- | --- | --- |
| — | — | `config.rs`, `handshake.rs`, `http.rs`, `lib.rs`, `stream/loan.rs`, `stream/meter.rs`, `stream/poll.rs`, `stream/wakers.rs`, `stream.rs`, `transport.rs` |
| — | — | `wire.rs` |
| V | — | `stream/fanout.rs`, `stream/output.rs`, `stream/turn.rs` |
| V | P/C: results and loan accounting | `stream/fault.rs`, `stream/send_slot.rs`, `stream/transfer_slot.rs` |
| V | A: transitions | `stream/session_steps.rs` |
| V, A | A: transitions | `stream/steps.rs` |
| V | F: buffer bounds | `stream/window.rs` |

## ritsu

| Linked now | Cheap next claim | Source paths under `src/` |
| --- | --- | --- |
| V | — | `active_count.rs`, `blocking/drain_poll.rs`, `blocking/elastic_steps.rs`, `blocking/locked.rs`, `blocking_steps.rs`, `buffer_steps.rs`, `channel/actor_steps.rs`, `channel/drop_retry.rs`, `channel/fair/reservation.rs`, `channel/fanout/update.rs` |
| V | — | `channel/fanout_steps.rs`, `channel/group_drop.rs`, `channel/many/batch.rs`, `channel/oneshot_steps.rs`, `channel/pipe_steps.rs`, `channel/priority_steps.rs`, `channel/rendezvous_steps.rs`, `channel/retry_charge.rs`, `channel/retry_role.rs`, `channel/suspension.rs` |
| V | — | `channel/wait_input.rs`, `channel/wake_pair.rs`, `channel/withdrawal.rs`, `channel_steps.rs`, `close_channel.rs`, `core/closing_steps.rs`, `core/group/ordered.rs`, `core/mark_steps.rs`, `core/park_token.rs`, `core/place.rs` |
| V | — | `core/publication.rs`, `core/room/stock_word.rs`, `core/scope/places.rs`, `core/seat.rs`, `core/slab.rs`, `core/sleep.rs`, `core/source/attempt.rs`, `core/source/key.rs`, `core/task/rights.rs`, `core/term/steps.rs` |
| V | — | `core/time/range.rs`, `core/timers/detach.rs`, `core/timers/queue.rs`, `core/token.rs`, `core/waiters.rs`, `diagnostic_steps.rs`, `dispatch_steps.rs`, `drain_steps.rs`, `file_access.rs`, `files_policy.rs` |
| V | — | `flight_pair.rs`, `fs_extent.rs`, `fs_steps.rs`, `future/gate_steps.rs`, `future/registry_steps.rs`, `future/shared_steps.rs`, `future_steps.rs`, `hint_steps.rs`, `io/buffer_pool_steps.rs`, `io/close_steps.rs` |
| V | — | `io/connect_steps.rs`, `io/connection_steps.rs`, `io/delimiter_steps.rs`, `io/race_steps.rs`, `mailbox_retry.rs`, `mailbox_steps.rs`, `notify_steps.rs`, `occupancy_steps.rs`, `output_steps.rs`, `position_steps.rs` |
| V | — | `primitives/empty_event.rs`, `primitives/failure_steps.rs`, `primitives/finish_steps.rs`, `primitives/grant_steps.rs`, `primitives/inline_event_steps.rs`, `primitives/lease_steps.rs`, `primitives/listener_steps.rs`, `primitives/mutex_steps.rs`, `primitives/park_atomic.rs`, `primitives/park_steps.rs` |
| V | — | `primitives/reset_steps.rs`, `primitives/subscription_steps.rs`, `primitives/visit_steps.rs`, `primitives/wait_steps.rs`, `report_steps.rs`, `retire_fifo.rs`, `retry_cut.rs`, `root_probe.rs`, `runtime/children.rs`, `runtime/cleanup_steps.rs` |
| V | — | `scan_steps.rs`, `sleeper_steps.rs`, `stall_steps.rs`, `stdio_steps.rs`, `supervisor/restarts.rs`, `sync/completion_steps.rs`, `sync/grant_request.rs`, `sync/group_steps.rs`, `sync/guard_steps.rs`, `sync/init_steps.rs` |
| V | — | `sync/lock_steps.rs`, `sync/phaser_steps.rs`, `sync/share_steps.rs`, `sync/token_steps.rs`, `turn.rs`, `uring/recovery_steps.rs`, `uring_transition.rs`, `worker_error_steps.rs` |
| V | F: lengths and indices | `batch_steps.rs`, `core/readiness.rs`, `core/state.rs`, `io/alignment_steps.rs`, `io/transfer_steps.rs` |
| — | — | `blocking/shared.rs`, `blocking.rs`, `channel/actor.rs`, `channel/fair.rs`, `channel/fanout.rs`, `channel/many.rs`, `channel/oneshot.rs`, `channel/pipe.rs`, `channel/priority.rs`, `channel/rendezvous.rs` |
| — | — | `channel.rs`, `channel_hint.rs`, `coop.rs`, `core/closing.rs`, `core/driver.rs`, `core/executor.rs`, `core/group.rs`, `core/local.rs`, `core/marks.rs`, `core/mod.rs` |
| — | — | `core/park.rs`, `core/probe.rs`, `core/room.rs`, `core/runtime/alarm_look.rs`, `core/runtime/arming.rs`, `core/runtime/inspect.rs`, `core/runtime/lookout.rs`, `core/runtime/patrol.rs`, `core/runtime/queue.rs`, `core/runtime/self_wait.rs` |
| — | — | `core/runtime.rs`, `core/scope.rs`, `core/source/polling.rs`, `core/source.rs`, `core/sys/alarm/arm.rs`, `core/sys/alarm.rs`, `core/sys/epoll.rs`, `core/sys/kqueue.rs`, `core/sys/model.rs`, `core/sys/plain.rs` |
| — | — | `core/sys.rs`, `core/task/word.rs`, `core/term.rs`, `core/time.rs`, `core/timers.rs`, `diagnostics.rs`, `executor.rs`, `executor_output.rs`, `files.rs`, `fs.rs` |
| — | — | `future/pair.rs`, `future/set.rs`, `future/shared.rs`, `future.rs`, `internal.rs`, `io/append.rs`, `io/borrowed.rs`, `io/buffered.rs`, `io/buffers.rs`, `io/clock.rs` |
| — | — | `io/connect.rs`, `io/datagram.rs`, `io/driver.rs`, `io/fallback.rs`, `io/net.rs`, `io/polling.rs`, `io/socket_builder.rs`, `io/socket_ops.rs`, `io/split.rs`, `io/test_clock.rs` |
| — | — | `io/transfer.rs`, `io/unix_datagram.rs`, `io.rs`, `lib.rs`, `mailbox.rs`, `primitives/park.rs`, `primitives/registration.rs`, `primitives/reset.rs`, `primitives/signals.rs`, `primitives/versioned.rs` |
| — | — | `primitives.rs`, `process/orphan.rs`, `process.rs`, `runtime/builder.rs`, `runtime/join_error.rs`, `runtime/join_set.rs`, `runtime/public.rs`, `runtime/shield.rs`, `runtime/spawn_error.rs`, `runtime/wait_body.rs` |
| — | — | `signal.rs`, `sim/completion.rs`, `sim.rs`, `stdio.rs`, `stream.rs`, `supervisor/spawned.rs`, `supervisor.rs`, `sync/groups.rs`, `sync/initialization.rs`, `sync/locks.rs` |
| — | — | `sync/phaser.rs`, `sync.rs`, `sys/loom.rs`, `sys/native.rs`, `sys/shuttle.rs`, `sys/still_clock.rs`, `sys.rs`, `task_local.rs`, `time/limit.rs`, `time/rate.rs` |
| — | — | `time/retry.rs`, `time.rs`, `timed/condvar.rs`, `timed.rs`, `uring/budget.rs`, `uring/operations.rs`, `uring/owner.rs`, `uring/refill.rs`, `uring/wake.rs`, `uring.rs` |
| — | — | `uring_state.rs` |
| — | A: transitions | `core/duty.rs` |
| V, K | — | `core/room/line.rs`, `core/task/requests.rs`, `permit_steps.rs`, `primitives/version_steps.rs` |
| K | — | `core/task/cell.rs`, `core/task.rs`, `runtime/ready.rs` |
| V | P/C: credit and time arithmetic | `core/timers/deadline.rs`, `io/deadline_steps.rs`, `primitives/credit_steps.rs` |
| V | A: transitions | `exit_steps.rs`, `freeze_steps.rs`, `reaper_steps.rs`, `retry_steps.rs`, `submission_steps.rs`, `writer_steps.rs` |
| — | F: lengths and indices | `fs/cursor.rs` |
| V, F | F: lengths and indices | `io/copy_steps.rs`, `io/cursor.rs`, `io/window_steps.rs`, `ring_budget_steps.rs`, `ring_steps.rs` |
| F | P/C: credit and time arithmetic | `io/interval.rs` |
| V, F | P/C: credit and time arithmetic | `io/interval_steps.rs`, `io/timer_steps.rs`, `time/rate_steps.rs` |

## ritsu-core-proto

| Linked now | Cheap next claim | Source paths under `src/` |
| --- | --- | --- |
| — | — | `base.rs`, `driver.rs`, `executor.rs`, `io.rs`, `lib.rs`, `net.rs`, `runtime/alarm_look.rs`, `runtime/inspect.rs`, `runtime/lookout.rs`, `runtime/self_wait.rs` |
| — | — | `runtime.rs`, `source/polling.rs`, `source.rs`, `split.rs`, `supervise.rs`, `sys/alarm.rs`, `sys/epoll.rs`, `sys/kqueue.rs`, `sys/model.rs`, `sys/plain.rs` |
| — | — | `sys.rs`, `udp.rs`, `unix.rs` |
| V | A: transitions | `duty.rs` |
| — | F: indices and packed words | `metrics.rs` |
| V | — | `metrics/word.rs`, `runtime/arming.rs`, `runtime/patrol.rs`, `sys/alarm/arm.rs` |
| V | P/C: deadline and quota arithmetic | `runtime/queue.rs` |
