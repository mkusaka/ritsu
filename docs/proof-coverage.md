# Proof coverage

Production code and its checkers share source text through `include!`.
`scripts/proof-coverage.py` follows those includes and records which client
expands which shared macro. Run it without arguments for the full report.

```sh
python3 scripts/proof-coverage.py --check   # fail if a gap appears or closes
python3 scripts/proof-coverage.py --update  # accept, then review the diff
python3 scripts/test-proof-coverage.py
```

Reviewed gaps are listed in [proof-gaps.txt](proof-gaps.txt). A closed gap also
fails the check, so that its line cannot hide a later regression.

| Gap | Meaning |
| --- | --- |
| no-production | A shared body that only proofs or tests expand |
| no-proof | A shared body that no Verus client expands. Loom may still run it |
| no-source | A proof root that reaches no production source |
| model-only | The same, but a connected root includes the same model file |
| not-run | A proof root that no script names |
| direct | Heuristic. A production function that changes an atomic or a locked collection and calls no shared step |

CI checks changes to the gap list on every push. It prints the regenerated
table diff separately. Review changes before updating the baseline.

The direct entry for coop::defer follows the extracted self-wake counter.
The stress socket constructor is test infrastructure. The shutdown proof
uses [a source projection](shutdown-proof.md), which the include scanner
cannot follow. Retain that gap in the mechanical inventory.

## Reading the result

The generated table below counts roots that reach production source.
The earlier manual review covered 364 roots, of which 348 reached
production. Its checks for proof shortcuts and omitted bodies are separate
from this script. The current direct gaps include the HTTP pool and server,
future sets and shared relay, rate limiter and diagnostic counter updates.
A counter can introduce an atomic increment without changing the scheduler
protocol. Inspect the affected operation before classifying a gap.

The [ledger](p0.md) distinguishes four boundaries identified in review.

- The old portable poll batch and detached-batch progress are test fixtures.
- [Registry operations](../crates/ritsu/proofs/registry.rs) now include the
  actual insert, remove and lookup bodies and macOS descriptor reservation.
  The driver lock and OS deletion are still trusted.
- Edge refresh and reentrant detach refer to inline-readiness. The default
  driver uses BorrowedEvent.
- Credit subtraction and the wake handshakes have separate proofs. See
  [below](#wake-handshakes) for what each of them covers.

These claims are accurate but easy to overread.

- "recurring fair turns" ([p0.md:116](p0.md)) links to
  [worker_stop.rs](../crates/verus-async/temporal/worker_stop.rs), a model over
  `Cycle` without production text. The connection is
  [irc11/worker_turn.rs](../crates/verus-memory/irc11/worker_turn.rs), which
  checks selected executions against the same transition relation. It runs only
  in the weak-memory workflow, because `memory.sh` skips it without
  `IRC11_VERUS`. The driver loop itself is not checked.
- "delayed transfer" and "dispatch and payload order" rest on
  [steal_dispatch.rs:27-72](../crates/ritsu/proofs/steal_dispatch.rs). Its
  `steal_ready` calls the shared queue and credit steps, but it is a hand-written
  counterpart of `Spawner::steal` in `runtime.rs`. Lock order, the closed and
  capacity tests and the retag are kept in step by review only.
- "group" for TaskGroup ([p0.md:112](p0.md)) is an abstract model, as its M
  column says. [group.rs:1-3](../crates/verus-async/proofs/group.rs) states that
  its result holds after the workers discharge every reservation.

Other rows hold up well. Deadlines are the best example. Selection, removal
and late registration are the production bodies, and
[temporal/deadline.rs:15-43](../crates/verus-async/temporal/deadline.rs) ties each
progress step to them. Connection attempts use the same pattern through
[connect.rs:50-68](../crates/ritsu/proofs/connect.rs). The ledger also states
openly that pointer correspondence and arbitrary interleavings are unproved.

The `arena_claim!` projection checks the retry assignment against the
physical counter and bounds losses by the remaining ID space.
`socket_ops.rs` and `cursor_lease!` are adapters around system
calls and checked steps. `inline_queue.rs` supplies the actual exchange
arguments to both the SC insertion and overlapping transfer clients. The `transport_api!`
projection checks public affinity arguments against physical inline
operations. Its matcher also guards method forwarding and snapshot
routing. It does not verify the compiler's forwarding of Rust calls.

### Wake handshakes

A full worker registers in `Returns` before it parks, and `Rescan` asks a
worker to scan again. Two kinds of proof expand the production macros.

| Client | Publishers and schedules | Memory model |
| --- | --- | --- |
| [return_handshake.rs](../crates/ritsu/proofs/return_handshake.rs), [rescan_handshake.rs](../crates/ritsu/proofs/rescan_handshake.rs) | Any number, every interleaving of atomic steps | Sequential consistency |
| [worker_returns.rs](../crates/verus-memory/irc11/worker_returns.rs), [worker_rescan.rs](../crates/verus-memory/irc11/worker_rescan.rs) | One publisher in three schedules for returns, a burst of requests for rescan | iRC11 |

The first pair keeps an invariant over both atomics. Credits are conserved, and
a parked worker with a returned credit is owed a wake by some publisher. A
pending request implies a park token or a publisher that has yet to unpark.
Assumed are the inbox mutex, the park token of the standard library, one drop
per reservation, delivery of a requested wake and publishers that finish. The
worker loops and steals are not covered. No proof combines many publishers with
the weak memory model. Loom checks two.

### HTTP framing

[proofs/framing.rs](../crates/ritsu-http/proofs/framing.rs) is connected. It
includes `proto/framing.rs`, gives every function in it a contract, and the
parser, body decoder and encoder call those same functions.
[http-framing.md](http-framing.md) describes the limits fairly. The proof leaves
out the following.

- `Head::read_head`, `ChunkedDecoder::decode` and `step`. They keep the running
  byte count, clear the line buffer and latch the first error. Equal results for
  every split are proved for one line and one chunk, not for a whole message.
- The scan loop for chunk size and trailer lines. Only heads use the checked
  `scan_line`. The chunked decoder feeds single bytes through `line_byte` in its
  own loop, and its trailer limit is ordinary code.
- The preconditions. That a line buffer is within its limit, and a head total
  within its budget, holds in the callers by review only.
- Header names, list splitting, trimming, transfer codings, extension grammar,
  request and status lines, Host checks and the encoder outside length fields
  and chunks. `boundary` is right about the two flags it receives, but nothing
  proves that the flags match the bytes.

Request smuggling depends mostly on the last item, so the split, round-trip and
malformed input tests remain the main evidence there. The next useful proof is
an invariant over `decode` and `step`, which would extend one chunk to a body.

Two of the four unconnected roots describe existing production code, `sim.rs`
([completion.rs](../crates/verus-async/proofs/completion.rs)) and the local task
recycler ([recycler.rs](../crates/verus-async/proofs/recycler.rs)). A change there
cannot fail the proof. The other two are a queue model and a memory model example.

## Limits of the script

- An expansion shows that a client parses a body. It says nothing about the
  strength of the contract. Verus must still accept the proof.
- One call to any shared step clears a function from the direct list, even if
  the rest of the function is unchecked. `Spawner::steal` is an example. Plain
  field assignments are not detected at all.
- `cfg` conditions are ignored except for `test` and `feature` on modules. A
  feature in parentheses means that no default build uses the body.
- Includes inside macro definitions and computed paths are not followed.

## Generated table

Macros without functions, such as emitters and ordering tables, can show no
proof without counting as a gap.

<!-- generated by scripts/proof-coverage.py -->
196 shared bodies with 283 macros or plain files. 395 of 412 proof roots reach production source.

| Gap | Count |
| --- | --- |
| no-production | 3 |
| no-proof | 4 |
| no-source | 8 |
| model-only | 9 |
| not-run | 0 |
| direct | 71 |

| Shared body | Production modules | Proof roots | Loom |
| --- | --- | --- | --- |
| ritsu-compat/entry_steps `entry_steps!` | ritsu-compat/hyper (hyper) | ritsu-compat/proofs/entry | none |
| ritsu-http/proto/framing | ritsu-http/proto/framing | ritsu-http/proofs/framing | none |
| ritsu-ws/port_steps `port_steps!` | ritsu-ws/split | ritsu-ws/proofs/port | none |
| ritsu/batch_steps `batch_steps!` | ritsu/channel | ritsu/proofs/actor, ritsu/proofs/blocking, ritsu/proofs/channel, ritsu/proofs/channel_disposal and 18 more | ritsu/uring |
| ritsu/blocking/elastic_steps `elastic_steps!` | ritsu/blocking/shared | ritsu/proofs/elastic, verus-async/temporal/blocking | ritsu/elastic |
| ritsu/blocking_steps `blocking_steps!` | ritsu/blocking | ritsu/proofs/blocking, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/blocking and 1 more | none |
| ritsu/buffer_steps `buffer_steps!` | ritsu/files | ritsu/proofs/files, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/padded and 6 more | none |
| ritsu/channel/actor_steps `actor_steps!` | ritsu/channel/actor | ritsu/proofs/actor | ritsu/actor |
| ritsu/channel/drop_retry `cancel_retry!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/delivery, ritsu/proofs/endpoint_groups, ritsu/proofs/endpoints and 10 more | ritsu/retry |
| ritsu/channel/fanout_steps `fanout_steps!` | ritsu/channel/fanout | ritsu/proofs/fanout | ritsu/fanout |
| ritsu/channel/group_drop `close_policy!` | ritsu/channel | ritsu/proofs/endpoint_groups, ritsu/proofs/exclusive_endpoint, verus-async/temporal/permit | ritsu/endpoint_groups |
| ritsu/channel/group_drop `final_endpoint!` | ritsu/channel | ritsu/proofs/endpoint_groups, ritsu/proofs/exclusive_endpoint, verus-async/temporal/permit | ritsu/endpoint_groups |
| ritsu/channel/pipe_steps `pipe_steps!` | ritsu/channel/pipe | ritsu/proofs/pipe | ritsu/pipe |
| ritsu/channel/priority_steps `priority_steps!` | ritsu/channel/priority | ritsu/proofs/priority, ritsu/proofs/priority_disposal | ritsu/priority |
| ritsu/channel/rendezvous_steps `rendezvous_steps!` | ritsu/channel/rendezvous | ritsu/proofs/rendezvous, verus-async/temporal/fair_queue | ritsu/rendezvous |
| ritsu/channel/retry_role `retry_role!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/endpoint_groups, ritsu/proofs/exclusive_endpoint, ritsu/proofs/fifo_handles and 5 more | ritsu/retry |
| ritsu/channel/suspension `suspension!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/endpoint_groups, ritsu/proofs/exclusive_endpoint, ritsu/proofs/fifo_handles and 4 more | ritsu/retry |
| ritsu/channel_hint `hint_items!` | ritsu/channel | none | ritsu/channel_hint |
| ritsu/channel_steps `channel_steps!` | ritsu/channel | ritsu/proofs/actor, ritsu/proofs/blocking, ritsu/proofs/channel, ritsu/proofs/channel_disposal and 18 more | ritsu/actor, ritsu/endpoint_groups, ritsu/native_sync, ritsu/retry, ritsu/uring |
| ritsu/close_channel `close_channel!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/delivery, ritsu/proofs/endpoint_groups, ritsu/proofs/endpoints and 7 more | ritsu/retry |
| ritsu/compact_result `compact_result!` | ritsu/compact (compact) | ritsu/proofs/compact | none |
| ritsu/compact_steps `compact_steps!` | ritsu/compact (compact) | ritsu/proofs/compact | none |
| ritsu/diagnostic_steps `poll_event_steps!` | ritsu/diagnostics (diagnostics) | verus-memory/irc11/poll_meter | none |
| ritsu/dispatch_steps `dispatch_steps!` | ritsu/executor | ritsu/proofs/e2e, ritsu/proofs/root_probe | none |
| ritsu/drain_steps `batch_claim_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/drain_steps `debit_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/drain_steps `observe_marker_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/drain_steps `pending_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/drain_steps `retire_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/drain_steps `tail_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/stall, verus-async/temporal/recovery, verus-async/temporal/stall | none |
| ritsu/exit_steps `exit_steps!` | ritsu/uring (uring) | ritsu/proofs/owner_exit | ritsu/uring |
| ritsu/exit_steps `self_wait_steps!` | ritsu/uring (uring) | ritsu/proofs/owner_exit | ritsu/uring |
| ritsu/extent_steps `extent_steps!` | ritsu/ticket_executor | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 39 more | none |
| ritsu/files_policy `file_policy!` | ritsu/files | ritsu/proofs/files, verus-memory/irc11/file_cas, verus-memory/irc11/file_credit, verus-memory/irc11/file_pool and 2 more | none |
| ritsu/freeze_steps `freeze_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/freeze | ritsu/uring |
| ritsu/fs_steps `cursor_extent!` | ritsu/fs | ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | none |
| ritsu/fs_steps `cursor_lease!` | ritsu/fs | ritsu/proofs/file_cursor, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/fs_steps `cursor_release!` | ritsu/fs | ritsu/proofs/file_cursor, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/fs_steps `cursor_result!` | ritsu/fs | ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/fs_steps `cursor_steps!` | ritsu/fs | ritsu/proofs/file_cursor, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/fs_steps `emit_lease!` | ritsu/fs | ritsu/proofs/file_cursor, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/fs_steps `emit_release!` | ritsu/fs | ritsu/proofs/file_cursor, ritsu/proofs/owned_cursor, ritsu/proofs/position, verus-async/temporal/cursor | ritsu/file_cursor |
| ritsu/future/gate_steps `gate_steps!` | ritsu/future/set | verus-memory/irc11/future_gate | ritsu/futures |
| ritsu/future/registry_steps `future_registry_steps!` | ritsu/future/set | ritsu/proofs/ordered_set, ritsu/proofs/panic_payload, verus-async/temporal/future_service, verus-async/temporal/ordered | ritsu/futures |
| ritsu/future/set `registry_items!` | ritsu/future/set | none | ritsu/futures |
| ritsu/future/shared `relay_items!` | ritsu/future/shared | none | ritsu/futures |
| ritsu/future/shared_steps `relay_steps!` | ritsu/future/shared | verus-async/temporal/future_service | ritsu/futures |
| ritsu/future_steps `window_steps!` | ritsu/future | ritsu/proofs/panic_payload, ritsu/proofs/window | none |
| ritsu/hint_steps `hint_steps!` | ritsu/channel, ritsu/executor | ritsu/proofs/channel_hint, ritsu/proofs/root_probe | ritsu/channel_hint, ritsu/root_probe |
| ritsu/io/alignment_steps `alignment_steps!` | ritsu/io/buffers | ritsu/proofs/alignment, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/padded and 2 more | none |
| ritsu/io/buffer_pool_steps `clear_steps!` | ritsu/io/buffers | ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/pooled_recovery, ritsu/proofs/recycle and 4 more | ritsu/credit |
| ritsu/io/buffer_pool_steps `pool_steps!` | ritsu/io/buffers | ritsu/proofs/edge_budget, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/native_subscription and 9 more | ritsu/credit |
| ritsu/io/clock_owner `clock_owner!` | ritsu/io/time | ritsu/proofs/clock_owner | ritsu/deadline |
| ritsu/io/close_steps `close_steps!` | ritsu/io | ritsu/proofs/stream_close | none |
| ritsu/io/connect_steps `connect_steps!` | ritsu/io | ritsu/proofs/connect, ritsu/proofs/connection | none |
| ritsu/io/connection_steps `connection_steps!` | ritsu/io/kqueue, ritsu/io/linux | ritsu/proofs/connection | none |
| ritsu/io/copy_steps `copy_steps!` | ritsu/io/transfer | ritsu/proofs/copy, verus-async/temporal/transfer | none |
| ritsu/io/cursor `cursor_steps!` | ritsu/io/buffered, ritsu/io/transfer | ritsu/proofs/buffered, ritsu/proofs/copy, verus-async/temporal/transfer | none |
| ritsu/io/deadline_steps `deadline_steps!` | ritsu/io/time, ritsu/sim | ritsu/proofs/clock_owner, ritsu/proofs/connect, ritsu/proofs/connection, ritsu/proofs/deadline and 1 more | ritsu/deadline |
| ritsu/io/delimiter_steps `delimiter_steps!` | ritsu/io/buffered | ritsu/proofs/buffered, ritsu/proofs/copy, verus-async/temporal/transfer | none |
| ritsu/io/edge_steps `edge_steps!` | ritsu/io/edge (inline-readiness) | ritsu/proofs/edge, verus-async/temporal/driver, verus-async/temporal/edge | ritsu/readiness, ritsu/wait_map |
| ritsu/io/edge_steps `refresh_steps!` | ritsu/io/edge (inline-readiness) | ritsu/proofs/edge, verus-async/temporal/driver, verus-async/temporal/edge | none |
| ritsu/io/interrupt `interrupt_swap!` | none | verus-memory/irc11/interrupt | ritsu/readiness |
| ritsu/io/interrupt `needs_signal!` | none | verus-memory/irc11/interrupt | ritsu/readiness |
| ritsu/io/interval_steps `interval_steps!` | ritsu/io/interval | ritsu/proofs/interval | none |
| ritsu/io/occupancy_access `occupancy_access!` | ritsu/io/parker | verus-memory/irc11/driver_occupancy | ritsu/atomic_pool, ritsu/io_driver |
| ritsu/io/parker `native_count!` | ritsu/io/parker | none | ritsu/atomic_pool, ritsu/io_driver |
| ritsu/io/poll_steps `poll_steps!` | none | ritsu/proofs/poll_owner, verus-async/temporal/registration | ritsu/poll_owner |
| ritsu/io/race_steps `race_steps!` | ritsu/io | ritsu/proofs/clock_owner, ritsu/proofs/connect, ritsu/proofs/connection, ritsu/proofs/deadline and 7 more | ritsu/deadline |
| ritsu/io/readiness_steps `readiness_steps!` | ritsu/io/readiness | ritsu/proofs/edge_budget, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/native_subscription and 9 more | ritsu/readiness, verus-memory/detached_event |
| ritsu/io/readiness_steps `registry_steps!` | ritsu/io/readiness | ritsu/proofs/registry | ritsu/readiness |
| ritsu/io/readiness_steps `shutdown_steps!` | ritsu/io/readiness | ritsu/proofs/edge_budget, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/native_subscription and 10 more | ritsu/readiness |
| ritsu/io/socket_ops `connection_items!` | ritsu/io/kqueue, ritsu/io/linux | none | none |
| ritsu/io/timer_steps `timer_steps!` | ritsu/io/time, ritsu/sim | ritsu/proofs/file_cursor | none |
| ritsu/io/token_access `interrupt_due!` | ritsu/io/parker | verus-memory/irc11/driver_token | ritsu/atomic_pool, ritsu/io_driver |
| ritsu/io/token_access `token_park!` | ritsu/io/parker | verus-memory/irc11/driver_token | ritsu/atomic_pool, ritsu/io_driver |
| ritsu/io/token_access `token_swap!` | ritsu/io/parker | verus-memory/irc11/driver_token | ritsu/atomic_pool, ritsu/io_driver |
| ritsu/io/transfer_steps `transfer_steps!` | ritsu/io/transfer | ritsu/proofs/buffered, ritsu/proofs/copy, verus-async/temporal/transfer | none |
| ritsu/io/window_steps `window_steps!` | ritsu/io/buffers | ritsu/proofs/alignment, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/padded and 2 more | none |
| ritsu/mailbox_retry `mailbox_retry!` | ritsu/mailbox | verus-async/temporal/listener | none |
| ritsu/mailbox_steps `mailbox_steps!` | ritsu/mailbox | ritsu/proofs/mailbox, ritsu/proofs/mailbox_disposal, verus-async/temporal/listener | ritsu/mailbox |
| ritsu/marks | ritsu/marks | none | ritsu/atomic_pool, ritsu/ticket_words, verus-memory/ticket_gate |
| ritsu/notify_steps `notify_steps!` | ritsu/executor | ritsu/proofs/root_probe | ritsu/park |
| ritsu/occupancy_steps `occupancy_steps!` | ritsu/channel | ritsu/proofs/channel_hint, ritsu/proofs/root_probe, verus-memory/irc11/channel_hint | ritsu/channel_hint |
| ritsu/oneshot_steps `oneshot_steps!` | ritsu/oneshot | verus-async/temporal/registration | ritsu/registration |
| ritsu/permit_steps `permit_steps!` | ritsu/primitives | ritsu/proofs/credit, ritsu/proofs/credit_handles, ritsu/proofs/e2e, ritsu/proofs/flight_descriptor and 15 more | ritsu/credit, ritsu/native_sync |
| ritsu/position_steps `position_steps!` | ritsu/fs | ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/position | none |
| ritsu/primitives/credit_steps `credit_budget!` | ritsu/primitives | ritsu/proofs/credit, ritsu/proofs/credit_handles, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement and 11 more | ritsu/credit |
| ritsu/primitives/credit_steps `credit_steps!` | ritsu/primitives | ritsu/proofs/credit, ritsu/proofs/credit_handles, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement and 11 more | ritsu/credit |
| ritsu/primitives/empty_event `empty_event_step!` | ritsu/primitives | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/inline_event, ritsu/proofs/native_subscription and 9 more | none |
| ritsu/primitives/failure_steps `failure_steps!` | ritsu/primitives | ritsu/proofs/channel_disposal, ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/inline_event and 18 more | ritsu/wait_map |
| ritsu/primitives/finish_steps `finish_steps!` | ritsu/primitives | verus-async/temporal/listener, verus-async/temporal/permit, verus-async/temporal/registration | none |
| ritsu/primitives/grant_steps `grant_steps!` | ritsu/primitives | ritsu/proofs/cancellation, ritsu/proofs/channel_disposal, ritsu/proofs/channel_hint, ritsu/proofs/composed and 37 more | ritsu/cancellation, ritsu/channel_hint, ritsu/credit, ritsu/groups, ritsu/initialization, ritsu/mutex, ritsu/retry, ritsu/wait_map |
| ritsu/primitives/inline_event_steps `inline_event_steps!` | ritsu/primitives | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/inline_event, ritsu/proofs/native_subscription and 9 more | ritsu/wait_map, verus-memory/detached_event |
| ritsu/primitives/lease_steps `lease_steps!` | ritsu/primitives | ritsu/proofs/credit_handles, ritsu/proofs/holders, ritsu/proofs/lease, ritsu/proofs/notify and 6 more | ritsu/credit |
| ritsu/primitives/listener_steps `listener_steps!` | ritsu/primitives | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/inline_event, ritsu/proofs/listener and 11 more | ritsu/wait_map, verus-memory/detached_event |
| ritsu/primitives/mutex_steps `mutex_steps!` | ritsu/primitives | ritsu/proofs/guard, ritsu/proofs/initialization, ritsu/proofs/lock_handles, ritsu/proofs/mutex and 2 more | ritsu/mutex |
| ritsu/primitives/park `park_items!` | ritsu/primitives/signals | none | ritsu/parker |
| ritsu/primitives/park `runtime_atomics!` | ritsu/primitives/signals | none | ritsu/parker |
| ritsu/primitives/park_atomic `park_atomic!` | ritsu/primitives/signals | verus-async/temporal/parker, verus-memory/irc11/park | ritsu/parker |
| ritsu/primitives/park_steps `park_steps!` | ritsu/primitives/signals | ritsu/proofs/parker, verus-async/temporal/parker, verus-memory/irc11/park | ritsu/parker |
| ritsu/primitives/reset_steps `reset_steps!` | ritsu/primitives | ritsu/proofs/credit, ritsu/proofs/credit_handles, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement and 12 more | ritsu/credit, ritsu/reset |
| ritsu/primitives/subscription_steps `subscription_steps!` | ritsu/primitives | ritsu/proofs/cancellation, ritsu/proofs/channel_disposal, ritsu/proofs/channel_hint, ritsu/proofs/composed and 17 more | ritsu/cancellation, ritsu/channel_hint, ritsu/groups, ritsu/retry |
| ritsu/primitives/turn_steps `claim_turn!` | ritsu/primitives | verus-async/temporal/drain | ritsu/credit |
| ritsu/primitives/version_steps `version_steps!` | ritsu/channel/fanout, ritsu/primitives/versioned | ritsu/proofs/fanout, ritsu/proofs/versioned, verus-async/temporal/listener | ritsu/fanout, ritsu/wait_map |
| ritsu/primitives/visit_steps `visit_steps!` | ritsu/primitives | ritsu/proofs/channel_disposal, ritsu/proofs/mailbox_disposal, ritsu/proofs/priority_disposal, ritsu/proofs/visits and 3 more | none |
| ritsu/primitives/wait_steps `ticket_map!` | ritsu/channel/priority, ritsu/channel/rendezvous, ritsu/primitives | ritsu/proofs/cancellation, ritsu/proofs/channel_disposal, ritsu/proofs/channel_hint, ritsu/proofs/composed and 56 more | ritsu/cancellation, ritsu/channel_hint, ritsu/credit, ritsu/groups, ritsu/initialization, ritsu/mutex, ritsu/priority, ritsu/rendezvous, ritsu/reset, ritsu/retry, ritsu/wait_map, verus-memory/detached_event |
| ritsu/primitives/wait_steps `wait_steps!` | ritsu/channel/priority, ritsu/channel/rendezvous, ritsu/primitives | ritsu/proofs/cancellation, ritsu/proofs/channel_disposal, ritsu/proofs/channel_hint, ritsu/proofs/composed and 56 more | ritsu/cancellation, ritsu/channel_hint, ritsu/credit, ritsu/groups, ritsu/initialization, ritsu/mutex, ritsu/priority, ritsu/rendezvous, ritsu/reset, ritsu/retry, ritsu/wait_map, verus-memory/detached_event |
| ritsu/reaper_steps `reaper_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/reaper | ritsu/uring |
| ritsu/region_steps `region_steps!` | ritsu/ticket_executor | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 39 more | ritsu/ticket_words |
| ritsu/report_steps `count_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/owner_exit, ritsu/proofs/retirement_wait and 5 more | ritsu/uring, ritsu/wait_map |
| ritsu/report_steps `partition_steps!` | ritsu/uring (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/owner_exit, ritsu/proofs/retirement_wait and 5 more | ritsu/uring, ritsu/wait_map |
| ritsu/report_steps `report_steps!` | ritsu/uring (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/owner_exit, ritsu/proofs/retirement_wait and 5 more | ritsu/uring, ritsu/wait_map |
| ritsu/retire_fifo `retire_fifo!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/composed, ritsu/proofs/delivery, ritsu/proofs/endpoint_groups and 9 more | ritsu/endpoint_groups, ritsu/retry |
| ritsu/retry_cut `retry_cut!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/composed, ritsu/proofs/delivery, ritsu/proofs/endpoint_groups and 9 more | ritsu/retry |
| ritsu/retry_steps `retry_steps!` | ritsu/channel | ritsu/proofs/channel_disposal, ritsu/proofs/composed, ritsu/proofs/delivery, ritsu/proofs/endpoint_groups and 12 more | ritsu/retry |
| ritsu/ring_budget_steps `ring_budget_steps!` | ritsu/uring/budget (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/ring_budget, ritsu/proofs/ring_prefix and 4 more | ritsu/uring |
| ritsu/ring_steps `fence_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | ritsu/uring |
| ritsu/ring_steps `flight_pair!` | ritsu/uring/owner (uring) | ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement | none |
| ritsu/ring_steps `generation_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | ritsu/uring |
| ritsu/ring_steps `marker_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | ritsu/uring |
| ritsu/ring_steps `recovery_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | ritsu/uring |
| ritsu/ring_steps `ring_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | ritsu/uring |
| ritsu/ring_steps `stage_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 12 more | none |
| ritsu/root_probe `root_probe!` | ritsu/executor | ritsu/proofs/root_probe | ritsu/root_probe |
| ritsu/runtime/cleanup_steps `cleanup_steps!` | ritsu/executor_output, ritsu/runtime | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/inline, ritsu/proofs/inline_exit and 28 more | ritsu/remote |
| ritsu/runtime/cleanup_steps `collection_steps!` | ritsu/runtime | ritsu/proofs/panic_payload | none |
| ritsu/runtime/cleanup_steps `panic_steps!` | ritsu/runtime | ritsu/proofs/panic_payload | none |
| ritsu/runtime/handoff_steps `handoff_steps!` | ritsu/runtime/atomic_pool | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 21 more | ritsu/atomic_pool |
| ritsu/runtime/idle `idle_items!` | ritsu/runtime/atomic_pool | none | ritsu/atomic_pool |
| ritsu/runtime/idle_steps `idle_steps!` | ritsu/runtime/atomic_pool | ritsu/proofs/atomic_pool, ritsu/proofs/idle, verus-async/temporal/idle_scan, verus-async/temporal/victim_service and 1 more | ritsu/atomic_pool |
| ritsu/runtime/lane_steps `lane_steps!` | ritsu/runtime/atomic_pool | ritsu/proofs/lanes | ritsu/atomic_pool, verus-memory/lease_visibility |
| ritsu/runtime/lease_steps `lease_orders!` | ritsu/runtime/atomic_pool | verus-memory/irc11/worker_arc, verus-memory/irc11/worker_cell, verus-memory/irc11/worker_count, verus-memory/irc11/worker_debts and 22 more | ritsu/atomic_pool, verus-memory/lease_visibility |
| ritsu/runtime/reply/exit_steps `exit_steps!` | ritsu/runtime/reply/inline | ritsu/proofs/atomic_fleet, ritsu/proofs/inline_exit, ritsu/proofs/panic_payload, verus-memory/irc11/worker_arc and 24 more | none |
| ritsu/runtime/reply/inline_steps `inline_steps!` | ritsu/executor_output, ritsu/runtime/reply/inline | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/inline, ritsu/proofs/inline_exit and 28 more | ritsu/remote |
| ritsu/runtime/reply/inline_steps `reclaim_steps!` | ritsu/runtime/reply/inline | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/inline, ritsu/proofs/inline_exit and 1 more | ritsu/remote |
| ritsu/runtime/reply/poll_steps `poll_steps!` | ritsu/runtime/reply/inline | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/inline, ritsu/proofs/inline_exit and 28 more | ritsu/remote |
| ritsu/runtime/reply/transfer_steps `transfer_steps!` | ritsu/runtime/reply/inline | ritsu/proofs/atomic_fleet, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count, verus-memory/irc11/worker_debts and 20 more | ritsu/atomic_pool |
| ritsu/runtime/rescan | ritsu/runtime/ticket_pool | none | ritsu/ticket_pool |
| ritsu/runtime/rescan_steps `request_rescan!` | ritsu/runtime/ticket_pool | ritsu/proofs/rescan_handshake, verus-memory/irc11/worker_rescan | ritsu/ticket_pool |
| ritsu/runtime/rescan_steps `take_rescan!` | ritsu/runtime/ticket_pool | ritsu/proofs/rescan_handshake, verus-memory/irc11/worker_rescan | ritsu/ticket_pool |
| ritsu/runtime/return_handshake `drain_returns!` | ritsu/runtime | ritsu/proofs/return_handshake, verus-memory/irc11/worker_credits, verus-memory/irc11/worker_returns | ritsu/remote |
| ritsu/runtime/return_handshake `publish_return!` | ritsu/runtime | ritsu/proofs/return_handshake, verus-memory/irc11/worker_credits, verus-memory/irc11/worker_returns | ritsu/remote |
| ritsu/runtime/return_handshake `return_atomic!` | ritsu/runtime | verus-memory/irc11/worker_credits, verus-memory/irc11/worker_returns | ritsu/remote |
| ritsu/runtime/return_handshake `scan_returns!` | ritsu/runtime | ritsu/proofs/return_handshake, verus-memory/irc11/worker_credits, verus-memory/irc11/worker_returns | ritsu/remote |
| ritsu/runtime/return_steps `return_steps!` | ritsu/runtime | ritsu/proofs/return_handshake, ritsu/proofs/returns, ritsu/proofs/steal_dispatch, verus-async/proofs/fleet and 5 more | ritsu/remote |
| ritsu/runtime/returns | ritsu/runtime | none | ritsu/remote |
| ritsu/runtime/seat `lease_order_constants!` | ritsu/runtime/atomic_pool | none | ritsu/atomic_pool, verus-memory/lease_visibility |
| ritsu/runtime/seat `seat_items!` | ritsu/runtime/atomic_pool | none | ritsu/atomic_pool, verus-memory/lease_visibility |
| ritsu/runtime/vacancy | ritsu/runtime/vacancy | none | ritsu/vacancy |
| ritsu/runtime/victim_steps `victim_steps!` | ritsu/runtime/atomic_pool | ritsu/proofs/atomic_pool, ritsu/proofs/victim, verus-async/temporal/victim_service, verus-memory/irc11/worker_visits | none |
| ritsu/scan_steps `scan_steps!` | ritsu/uring (uring) | ritsu/proofs/drain_batch, ritsu/proofs/flight_settlement, ritsu/proofs/owner_exit, ritsu/proofs/retirement_wait and 5 more | ritsu/uring |
| ritsu/sleeper_steps `sleeper_steps!` | ritsu/channel | ritsu/proofs/fair_channel, ritsu/proofs/fair_payload, verus-async/temporal/fair_queue, verus-async/temporal/permit | ritsu/reservation, ritsu/retry |
| ritsu/stall_steps `stall_reset!` | ritsu/uring/owner (uring) | ritsu/proofs/stall, verus-async/temporal/stall | ritsu/uring |
| ritsu/stall_steps `stall_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/stall, verus-async/temporal/stall | ritsu/uring |
| ritsu/stdio_steps `input_steps!` | ritsu/stdio | ritsu/proofs/stdio | none |
| ritsu/submission_steps `submission_bounds!` | ritsu/files | ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop, ritsu/proofs/padded and 3 more | none |
| ritsu/submission_steps `submission_steps!` | ritsu/uring/owner (uring) | ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop, ritsu/proofs/padded and 3 more | none |
| ritsu/sync/drain_steps `drain_steps!` | ritsu/sync/locks | ritsu/proofs/drain, ritsu/proofs/turnstile, verus-async/temporal/drain | ritsu/credit, ritsu/drain |
| ritsu/sync/group_steps `group_steps!` | ritsu/sync/groups | ritsu/proofs/file_workers, ritsu/proofs/groups | ritsu/groups |
| ritsu/sync/guard_steps `guard_access!` | ritsu/sync/locks | ritsu/proofs/guard, ritsu/proofs/initialization, ritsu/proofs/lock_handles, ritsu/proofs/mutex and 4 more | none |
| ritsu/sync/guard_steps `guard_steps!` | ritsu/sync/locks | ritsu/proofs/guard, ritsu/proofs/initialization, ritsu/proofs/lock_handles, ritsu/proofs/mutex and 4 more | ritsu/drain, ritsu/mutex |
| ritsu/sync/init_steps `init_steps!` | ritsu/sync/initialization | ritsu/proofs/initialization | ritsu/initialization |
| ritsu/sync/lock_steps `lock_steps!` | ritsu/sync/locks | ritsu/proofs/drain, ritsu/proofs/guard, ritsu/proofs/initialization, ritsu/proofs/lock_handles and 6 more | ritsu/credit, ritsu/drain, ritsu/mutex, ritsu/native_sync |
| ritsu/sync/phaser_steps `phaser_steps!` | ritsu/sync/phaser | ritsu/proofs/phaser | ritsu/phaser |
| ritsu/sync/token_steps `token_steps!` | ritsu/sync | verus-memory/irc11/token | ritsu/cancellation |
| ritsu/ticket_abort `abort_steps!` | ritsu/ticket_executor | verus-memory/irc11/worker_abort, verus-memory/irc11/worker_admit, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_capacity and 37 more | ritsu/ticket_abort, ritsu/ticket_words |
| ritsu/ticket_gate `gate_items!` | ritsu/ticket_executor | none | ritsu/ticket_abort, ritsu/ticket_words, verus-memory/ticket_gate |
| ritsu/ticket_gate `gate_order_constants!` | ritsu/ticket_executor | none | ritsu/ticket_abort, ritsu/ticket_words, verus-memory/ticket_gate |
| ritsu/ticket_owned `owned_steps!` | ritsu/ticket_executor | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_cell and 25 more | ritsu/ticket_words |
| ritsu/ticket_owner `gate_steps!` | ritsu/ticket_executor | ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline, ritsu/proofs/inline_exit and 47 more | ritsu/ticket_abort, ritsu/ticket_words, verus-memory/ticket_gate |
| ritsu/ticket_owner `owner_steps!` | ritsu/ticket_executor | ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline, ritsu/proofs/inline_exit and 35 more | ritsu/ticket_words |
| ritsu/ticket_owner `worker_gate_orders!` | ritsu/ticket_executor | verus-memory/irc11/ticket_gate, verus-memory/irc11/worker_abort, verus-memory/irc11/worker_admit, verus-memory/irc11/worker_arc and 38 more | ritsu/ticket_abort, ritsu/ticket_words, verus-memory/ticket_gate |
| ritsu/ticket_route `ticket_route!` | ritsu/runtime/atomic_pool, ritsu/ticket_executor | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 39 more | ritsu/atomic_pool, verus-memory/lease_visibility, verus-memory/ticket_gate |
| ritsu/ticket_storage `reset_steps!` | ritsu/ticket_executor | ritsu/proofs/ticket_reuse | ritsu/ticket_words |
| ritsu/ticket_storage `route_storage!` | ritsu/ticket_executor | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 39 more | ritsu/ticket_words |
| ritsu/ticket_words `word_items!` | ritsu/ticket_executor | none | ritsu/ticket_words |
| ritsu/time/rate_steps `rate_steps!` | ritsu/time/rate | ritsu/proofs/rate | none |
| ritsu/turn `define_turn!` | ritsu/executor | ritsu/proofs/e2e, ritsu/proofs/root_probe, ritsu/proofs/turn | ritsu/park |
| ritsu/uring_state `orderings!` | ritsu/uring_state | none | ritsu/uring |
| ritsu/uring_state `rust_items!` | ritsu/uring_state | none | ritsu/uring |
| ritsu/uring_transition `gate_loop!` | ritsu/uring_state | ritsu/proofs/gate_loop, ritsu/proofs/reaper | ritsu/uring |
| ritsu/uring_transition `gate_orders!` | ritsu/uring_state | verus-memory/irc11/file_cas, verus-memory/irc11/file_credit, verus-memory/irc11/file_gate, verus-memory/irc11/file_pool and 3 more | ritsu/uring |
| ritsu/uring_transition `gate_retry!` | ritsu/uring_state | ritsu/proofs/drain_batch, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement, ritsu/proofs/gate_loop and 16 more | ritsu/uring |
| ritsu/uring_transition `gate_transition!` | ritsu/uring_state | ritsu/proofs/drain_batch, ritsu/proofs/files, ritsu/proofs/flight_descriptor, ritsu/proofs/flight_settlement and 17 more | ritsu/uring |
| ritsu/word_steps `word_steps!` | ritsu/ticket_executor | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 39 more | ritsu/ticket_words |
| ritsu/worker_error_steps `worker_error_steps!` | ritsu/blocking | verus-memory/irc11/worker_error | ritsu/groups |
| ritsu/writer_steps `writer_steps!` | ritsu/channel | ritsu/proofs/actor, ritsu/proofs/blocking, ritsu/proofs/channel, ritsu/proofs/channel_disposal and 20 more | ritsu/native_sync, ritsu/retry |
| verus-async/budget `budget_steps!` | verus-async/lib | ritsu/proofs/e2e, ritsu/proofs/edge_budget, ritsu/proofs/fair_payload, ritsu/proofs/panic_payload and 4 more | none |
| verus-async/cancellation `sticky_broadcast!` | ritsu/sync | ritsu/proofs/cancellation, verus-async/temporal/cancellation, verus-memory/irc11/token | ritsu/cancellation |
| verus-async/completion_queue `completion_steps!` | verus-async/lib | ritsu/proofs/panic_payload, verus-async/proofs/completion_queue, verus-async/proofs/group, verus-async/temporal/join_set | ritsu/join_set |
| verus-async/join `join_transitions!` | verus-async/lib | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 42 more | ritsu/atomic_pool, ritsu/join_set, ritsu/remote, ritsu/steal, ritsu/ticket_words |
| verus-async/machine `define_machine!` | verus-async/lib | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 44 more | none |
| verus-async/receipt `receipt_steps!` | verus-async/lib | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/inline, ritsu/proofs/inline_exit and 30 more | ritsu/join_set, ritsu/ticket_words |
| verus-async/remote `remote_steps!` | verus-async/lib | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/control, ritsu/proofs/e2e and 42 more | ritsu/atomic_pool, ritsu/remote, ritsu/steal, ritsu/ticket_words |
| verus-async/waiter `waiter_transitions!` | verus-async/lib | ritsu/proofs/cancellation, ritsu/proofs/drain, ritsu/proofs/e2e, ritsu/proofs/panic_payload and 7 more | ritsu/credit, ritsu/drain, ritsu/native_sync, ritsu/registration |
| verus-memory/admission_links `admission_links!` | verus-memory/deque | ritsu/proofs/steal_dispatch, verus-memory/proofs/admission_progress, verus-memory/proofs/links | none |
| verus-memory/admission_steps `admission_steps!` | verus-memory/deque | ritsu/proofs/steal_dispatch, verus-memory/proofs/admission, verus-memory/proofs/admission_progress, verus-memory/proofs/links | none |
| verus-memory/anchor_steps `anchor_steps!` | verus-memory/strong | verus-memory/irc11/strong_anchor, verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_collect and 21 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/anchor_steps `release_attempt!` | verus-memory/strong | verus-memory/irc11/strong_anchor, verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_collect and 21 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/anchor_steps `release_handle!` | verus-memory/strong | verus-memory/irc11/strong_anchor, verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_collect and 20 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/arena_claim `arena_claim!` | verus-memory/storage | verus-memory/proofs/arena_key, verus-memory/proofs/shard, verus-memory/proofs/slab, verus-memory/proofs/slab_node and 2 more | verus-memory/arena_id, verus-memory/storage |
| verus-memory/arena_id `issue_id!` | verus-memory/storage | verus-memory/irc11/arena, verus-memory/proofs/arena_key, verus-memory/proofs/shard, verus-memory/proofs/slab and 3 more | verus-memory/arena_id, verus-memory/storage |
| verus-memory/arena_lookup `arena_lookup!` | verus-memory/storage | verus-memory/proofs/arena_key, verus-memory/proofs/shard, verus-memory/proofs/slab, verus-memory/proofs/slab_node and 2 more | verus-memory/storage |
| verus-memory/arena_steps `arena_steps!` | verus-memory/storage | verus-memory/irc11/slab_retire, verus-memory/proofs/arena, verus-memory/proofs/arena_key, verus-memory/proofs/shard and 4 more | verus-memory/storage |
| verus-memory/atomic_slot_impl `expose_slot!` | verus-memory/atomic_slot | none | ritsu/atomic_pool, verus-memory/atomic_slot, verus-memory/inline_queue |
| verus-memory/atomic_slot_impl `leased_method!` | verus-memory/atomic_slot | none | ritsu/atomic_pool, verus-memory/atomic_slot, verus-memory/inline_queue |
| verus-memory/atomic_slot_impl `slot_methods!` | verus-memory/atomic_slot | none | ritsu/atomic_pool, verus-memory/atomic_slot, verus-memory/inline_queue |
| verus-memory/atomic_slot_steps `atomic_slot_api!` | verus-memory/atomic_slot | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, verus-memory/irc11/inline_api, verus-memory/irc11/inline_board and 36 more | ritsu/atomic_pool, verus-memory/atomic_slot, verus-memory/inline_queue |
| verus-memory/atomic_slot_steps `atomic_slot_steps!` | verus-memory/atomic_slot | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, verus-memory/irc11/atomic_slot, verus-memory/irc11/inline and 85 more | ritsu/atomic_pool, verus-memory/atomic_slot, verus-memory/inline_queue |
| verus-memory/box_extract `box_extract!` | verus-memory/box_queue | ritsu/proofs/atomic_pool, verus-memory/irc11/box_address, verus-memory/irc11/box_admit, verus-memory/irc11/box_balance and 60 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_extract `box_install!` | verus-memory/box_queue | ritsu/proofs/atomic_pool, verus-memory/irc11/box_address, verus-memory/irc11/box_balance, verus-memory/irc11/box_bijection and 31 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_extract `box_swap!` | verus-memory/box_queue | ritsu/proofs/atomic_pool, verus-memory/irc11/box_address, verus-memory/irc11/box_balance, verus-memory/irc11/box_bijection and 31 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_queue `rust_box_orderings!` | verus-memory/box_queue | none | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_queue `rust_items!` | verus-memory/box_queue | none | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_steps `box_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 141 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/box_steps `mask_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 141 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/commit `index_attempt!` | verus-memory/box_queue, verus-memory/tickets | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 101 more | ritsu/atomic_pool, ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/commit `refresh_word!` | verus-memory/box_queue, verus-memory/slab, verus-memory/strong, verus-memory/tickets | ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline, ritsu/proofs/inline_exit and 195 more | ritsu/atomic_pool, ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/count_steps `count_steps!` | verus-memory/slab | ritsu/proofs/steal_dispatch, verus-memory/irc11/slab, verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node and 17 more | verus-memory/storage |
| verus-memory/erase_steps `erase_steps!` | verus-memory/deque | verus-memory/proofs/erase, verus-memory/proofs/steal, verus-memory/proofs/steal_progress | none |
| verus-memory/group_steps `group_claim!` | verus-memory/slab | verus-memory/irc11/slab_claim, verus-memory/proofs/slab_node | verus-memory/storage |
| verus-memory/group_steps `group_insert!` | verus-memory/slab | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/proofs/shard and 4 more | verus-memory/storage |
| verus-memory/group_steps `group_remove!` | verus-memory/slab | verus-memory/irc11/slab_retire, verus-memory/proofs/slab_node | verus-memory/storage |
| verus-memory/group_steps `group_steps!` | verus-memory/slab | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/proofs/shard and 4 more | verus-memory/storage |
| verus-memory/group_steps `group_update!` | verus-memory/slab | verus-memory/irc11/slab, verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_progress and 6 more | verus-memory/storage |
| verus-memory/grow_steps `append_or_grow!` | verus-memory/deque | verus-memory/proofs/grow | none |
| verus-memory/grow_steps `grow_steps!` | verus-memory/deque | verus-memory/proofs/grow | none |
| verus-memory/grow_steps `growth_capacity!` | verus-memory/deque | verus-memory/proofs/grow | none |
| verus-memory/index_steps `index_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 134 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/inline_queue | verus-memory/inline_queue | verus-memory/proofs/inline_overlap, verus-memory/proofs/inline_progress, verus-memory/proofs/inline_queue | verus-memory/inline_queue |
| verus-memory/oldest_steps `oldest_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 133 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/packed_steps `packed_steps!` | verus-memory/box_queue, verus-memory/tickets | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 134 more | ritsu/atomic_pool, ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/prefix_steps `prefix_steps!` | verus-memory/deque | verus-memory/proofs/steal, verus-memory/proofs/steal_progress | none |
| verus-memory/queue_orders `box_orderings!` | verus-memory/box_queue | verus-memory/irc11/atomic_slot, verus-memory/irc11/box_address, verus-memory/irc11/box_admit, verus-memory/irc11/box_balance and 131 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/queue_orders `queue_atomic!` | verus-memory/box_queue | verus-memory/irc11/box_address, verus-memory/irc11/box_admit, verus-memory/irc11/box_balance, verus-memory/irc11/box_bijection and 73 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/queue_orders `rust_ticket_orderings!` | verus-memory/box_queue, verus-memory/tickets | none | ritsu/atomic_pool, ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/queue_orders `ticket_orderings!` | verus-memory/box_queue, verus-memory/tickets | verus-memory/irc11/atomic_slot, verus-memory/irc11/box_address, verus-memory/irc11/box_admit, verus-memory/irc11/box_balance and 131 more | ritsu/atomic_pool, ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/ring_steps `ring_steps!` | verus-memory/deque | verus-memory/proofs/erase, verus-memory/proofs/grow, verus-memory/proofs/ring, verus-memory/proofs/steal and 1 more | none |
| verus-memory/shard `rust_items!` | verus-memory/shard | none | verus-memory/storage |
| verus-memory/shard_steps `shard_steps!` | verus-memory/shard | verus-memory/proofs/shard | verus-memory/storage |
| verus-memory/slab `header!` | verus-memory/slab | none | verus-memory/storage |
| verus-memory/slab `rust_items!` | verus-memory/slab | none | verus-memory/storage |
| verus-memory/slab_header `slab_header!` | verus-memory/slab | verus-memory/irc11/slab, verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_progress and 1 more | verus-memory/storage |
| verus-memory/slot `rust_items!` | verus-memory/slot | none | verus-memory/protocol |
| verus-memory/splice_steps `splice_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 133 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/steal_steps `remove_selected!` | verus-memory/deque | verus-memory/proofs/steal, verus-memory/proofs/steal_progress | none |
| verus-memory/steal_steps `steal_steps!` | verus-memory/deque | verus-memory/proofs/steal, verus-memory/proofs/steal_progress | none |
| verus-memory/storage `rust_items!` | verus-memory/storage | none | verus-memory/storage |
| verus-memory/storage_steps `storage_steps!` | verus-memory/storage | ritsu/proofs/steal_dispatch, verus-memory/irc11/slab_retire, verus-memory/proofs/admission_progress, verus-memory/proofs/arena and 13 more | verus-memory/storage |
| verus-memory/strong `rust_items!` | verus-memory/strong | none | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong `rust_orders!` | verus-memory/strong | none | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `clone_attempt!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 29 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `cloned_owner!` | verus-memory/strong | verus-memory/irc11/strong_lifetime, verus-memory/proofs/index_progress, verus-memory/proofs/slab_node, verus-memory/proofs/strong_borrow and 3 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `owner_cas!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 32 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `owner_count!` | verus-memory/strong | verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_collect, verus-memory/irc11/strong_concurrent and 19 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `owner_init!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 32 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `owner_pointer!` | verus-memory/strong | verus-memory/proofs/index_progress, verus-memory/proofs/slab_node, verus-memory/proofs/slab_raw, verus-memory/proofs/strong_borrow and 5 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `owner_value!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 32 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `release_owner!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 33 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_layout `strong_layout!` | verus-memory/strong | verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire, verus-memory/irc11/strong_anchor and 33 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_orders `strong_orders!` | verus-memory/strong | verus-memory/irc11/reclaim, verus-memory/irc11/slab_claim, verus-memory/irc11/slab_node, verus-memory/irc11/slab_retire and 27 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_steps `retain_attempt!` | verus-memory/strong | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/control, verus-memory/irc11/slab_claim and 42 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/strong_steps `strong_steps!` | verus-memory/strong | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/control, verus-memory/irc11/slab_claim and 43 more | verus-memory/box_queue, verus-memory/storage |
| verus-memory/ticket_steps `ticket_steps!` | verus-memory/box_queue | ritsu/proofs/atomic_fleet, ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline and 139 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/tickets `rust_items!` | verus-memory/tickets | none | ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/transitions `slot_transitions!` | ritsu/oneshot, verus-memory/slot | ritsu/proofs/actor, ritsu/proofs/blocking, ritsu/proofs/e2e, ritsu/proofs/files and 11 more | ritsu/actor, ritsu/registration, verus-memory/protocol |
| verus-memory/transport_api `leased_transfer!` | verus-memory/inline_queue | verus-memory/irc11/inline_budget, verus-memory/irc11/inline_ceiling, verus-memory/irc11/inline_close, verus-memory/irc11/inline_consume and 20 more | verus-memory/inline_queue |
| verus-memory/transport_api `transport_api!` | verus-memory/box_queue, verus-memory/inline_queue | verus-memory/proofs/inline_overlap, verus-memory/proofs/inline_progress, verus-memory/proofs/inline_queue | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/transport_close `close_transport!` | verus-memory/box_queue | verus-memory/irc11/box_admit, verus-memory/irc11/box_balance, verus-memory/irc11/box_bijection, verus-memory/irc11/box_build and 51 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/transport_close `push_transport!` | verus-memory/box_queue | verus-memory/irc11/box_address, verus-memory/proofs/index_history, verus-memory/proofs/index_overlap, verus-memory/proofs/index_progress and 3 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/transport_close `release_transport!` | verus-memory/box_queue | verus-memory/irc11/box_address, verus-memory/irc11/box_balance, verus-memory/irc11/box_bijection, verus-memory/irc11/box_build and 46 more | ritsu/atomic_pool, verus-memory/box_queue, verus-memory/inline_queue, verus-memory/lease_visibility, verus-memory/storage |
| verus-memory/upgrade_steps `detach_then_unlock!` | verus-memory/weak | verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_concurrent, verus-memory/irc11/strong_cycle and 12 more | verus-memory/storage |
| verus-memory/upgrade_steps `release_or_lock!` | verus-memory/weak | verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_concurrent, verus-memory/irc11/strong_cycle and 12 more | verus-memory/storage |
| verus-memory/upgrade_steps `upgrade_pair!` | verus-memory/weak | verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_concurrent, verus-memory/irc11/strong_cycle and 16 more | verus-memory/storage |
| verus-memory/weak `items!` | verus-memory/weak | none | verus-memory/storage |
| verus-memory/weak_steps `anchor_start!` | verus-memory/weak | verus-memory/irc11/strong_churn, verus-memory/irc11/strong_concurrent, verus-memory/irc11/strong_cycle, verus-memory/irc11/strong_excursion and 8 more | verus-memory/storage |
| verus-memory/weak_steps `weak_steps!` | verus-memory/weak | verus-memory/irc11/strong_anchor, verus-memory/irc11/strong_churn, verus-memory/irc11/strong_clear, verus-memory/irc11/strong_collect and 21 more | verus-memory/storage |
| verus-memory/wheel_bits `wheel_bits!` | verus-memory/wheel | verus-memory/proofs/wheel_bits | none |
| verus-memory/wheel_links `wheel_links!` | verus-memory/wheel | verus-memory/proofs/wheel_links | none |
| verus-memory/wheel_steps `wheel_steps!` | verus-memory/wheel | verus-memory/proofs/wheel, verus-memory/proofs/wheel_bits, verus-memory/proofs/wheel_links | none |
| verus-memory/word_reply `word_reply!` | verus-memory/tickets | ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline, ritsu/proofs/inline_exit and 45 more | ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/ticket_gate, verus-memory/tickets |
| verus-memory/word_steps `word_steps!` | verus-memory/tickets | ritsu/proofs/atomic_pool, ritsu/proofs/e2e, ritsu/proofs/inline, ritsu/proofs/inline_exit and 48 more | ritsu/mailbox, ritsu/ticket_pool, ritsu/ticket_words, verus-memory/ticket_gate, verus-memory/tickets |

| Proof root without production source | Connected roots with the same model |
| --- | --- |
| ritsu/proofs/process | none |
| ritsu/proofs/shutdown | none |
| ritsu/proofs/vacancy | none |
| verus-async/proofs/completion | none |
| verus-async/proofs/recycler | none |
| verus-async/temporal/connect | ritsu/proofs/connect, ritsu/proofs/connection |
| verus-async/temporal/fifo | none |
| verus-async/temporal/probe | verus-memory/irc11/worker_shutdown, verus-memory/irc11/worker_visits |
| verus-async/temporal/tour | verus-memory/irc11/worker_shutdown, verus-memory/irc11/worker_visits |
| verus-async/temporal/vacancy | none |
| verus-async/temporal/worker_idle | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 19 more |
| verus-async/temporal/worker_resolution | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 19 more |
| verus-async/temporal/worker_service | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 19 more |
| verus-async/temporal/worker_stop | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 19 more |
| verus-async/temporal/worker_turn | verus-async/temporal/repoll, verus-async/temporal/runnable, verus-memory/irc11/worker_arc, verus-memory/irc11/worker_count and 19 more |
| verus-memory/irc11/message_passing | none |
| verus-memory/irc11/queue | verus-memory/irc11/arena, verus-memory/irc11/atomic_slot, verus-memory/irc11/box_address, verus-memory/irc11/box_admit and 153 more |
<!-- end generated -->
