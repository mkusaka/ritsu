# Trusted boundaries

The [acceptance ledger](p0.md) distinguishes proof and performance
evidence. This page records what remains trusted when executing each path.
The [assumption audit](proof-assumptions.md) classifies each local declaration,
including the counterexamples, removed assumptions and executable tests.
The [internal observation inventory](observation-assumptions.md) separates
producer contracts that can be linked to our code from external assumptions.
The [lexical inventory](unsafe-sites.txt) covers the three production
source directories. Stable CI compares path, statement and multiplicity.
It cannot inspect macro expansions, dependency internals, surrounding
logic or generated code. Inspect safety comments on every change.

| Path | Required contract | Evidence and remaining assumptions |
| --- | --- | --- |
| macOS [kqueue owner](../crates/ritsu/src/io/kqueue.rs) | A registered descriptor stays open until its filters are deleted. User data is an integer token. | Native tests cover edges, closure, duplicate numbers and drop. The kernel removes filters of a closed descriptor. Edge delivery and rustix are trusted. No proof covers the filter calls. |
| Linux [ring owner](uring.md) | Single-shot SQEs reference initialized, immobile storage. Data stays live until a terminal witness. The drain NOP has no user pointers. | Slot proofs and synthetic fixtures rely on io-uring, Linux ABI semantics and correct generation mapping. A lost witness can retain storage indefinitely. |

[The disconnected window](blocking-proof.md#recovery-after-disconnection) records the current iterator's observations in ghost state. `None` does not certify an empty kernel queue. The data callback finishes the claimed flight and the drain callback disposes of its pair once. `drain_window_keeps_confirmation_and_dispatches_later_data_first` and `failed_drain_cannot_claim_slot_255_or_recycle_a_new_loan` exercise these Linux adapters.

## External assumptions

- Rust type checking, standard library synchronization, panic behavior,
  compiler atomics, target layout and allocation are trusted. Waker progress,
  nonblocking cleanup and fair thread scheduling are assumptions. The
  [blocking cleanup](io.md) contract bounds repeated panic disposal.
- The kernel, driver bindings, macOS kqueue and remaining async-io adapters and application
  syscall contracts remain outside Verus. The separate perf and Loom graphs
  are development dependencies. Run `scripts/dependencies.sh` to check
  selected production graphs.
- Verus, vstd, SMT solvers and temporal proof rules are in the verification
  TCB. SC proofs alone do not establish acquire/release correctness. The
  experimental iRC11 failed-CAS wrapper uses the expected operand in its Err
  relation. The queue and file proofs require the actual observation as
  an explicit premise. No equivalence to that wrapper is claimed.
- Miri checks executions and Loom explores bounded models. Neither provides
  exhaustive coverage of compiled production interleavings.

- [Blocking histories](blocking-proof.md#permit-histories) assume each semaphore has its own authority and its adapter moves the matching guard once. `independent_work_classes` checks routing; `a_failed_thread_start_matters_only_without_any_thread` and `delivery_drop_returns_a_credit_before_exposing_an_owned_permit` exercise refusal and unwind. The clients supply caught results, receiver loss and implicit drops, not compiler cleanup or the interleaving between unlock and release. `it_serves_every_executor_and_returns_panics`, `cancelled_write_retains_capacity_without_side_effects`, `abandoned_response_releases_single_flight_credit` and `repeated_file_drain_closes_all_handles_and_preserves_replies` exercise those paths. [Service cuts](blocking-proof.md#between-unlock-and-notification) trust that each successful start supplies one worker, a selected waiter leaves the parked count, wait registration and unlock are atomic, and callers eventually deliver the notices decided under the lock. The fixed inbox has only blocking readers. `jobs_racing_idle_exits_all_run`, `a_failed_resize_preserves_the_backlog_for_retry` and `abandoned_drain_preserves_admitted_jobs_and_rejects_waiters` exercise these edges. Each claimed `FnOnce` must carry its own unanswered sender through publication or close before worker return; `notification_and_payload_panics_do_not_kill_worker`, `discarded_output_can_unwind_before_drain` and `rejected_jobs_return_with_their_captures` exercise the adapter. Neither the tests nor the history client establish scheduling fairness or compiler unwind cleanup.
- [Poll and work proofs](proof-kit.md#what-remains-trusted) assume complete
  per-cut resource inventories and faithful projections of work and grants.
  `Source` preserves the current waker identity, reports a fresh confirmation
  on a clean zero read and supplies the current registration or committed
  self-wake on suspension. A checkpoint interruption is not an empty read.
- [TLS transport](tls-proof.md): both poll loops use `Source`. Only `take`
  may remove plaintext, exactly the returned prefix, and return zero only
  on authenticated close for a nonempty destination. `process` and `deferred`
  must report errors faithfully. The [adapter links](tls-proof.md#production-adapter-links)
  check the local conversion and source order, not rustls, native mutex
  guards or the generic input stream. `Records` and `Writer` describe `Batch` under the
  exclusive sender loan. The guarded case of FIFO collection projects the
  queue of the same session guard returned by `accept`; `drain` checks its
  exact append under the `Queue` contract. `Batch` drops that guard before
  `start`. The idle probe uses the same `wants_write` observation under both
  locks. They require FIFO collection, exclusive transfer to the pinned
  send, conservation across short polls up to permanent failure, and the
  rustls vectored prefix contract. Cancellation, duplex and failure tests
  exercise these premises. `Input` requires a bounded poll read with no
  consumption on Pending or error. Async `fill_window` relies on a lawful
  `read_some` future, inert construction and a bounded result matching the
  bytes deposited. `one_dropped_read_at_any_cut_loses_nothing` exercises
  retention across cancellation. `Queue` assumes a nonempty rustls queue
  drains by a positive prefix into a Vec; `Notify` counts requests, not
  delivery. The single-byte transfer and repeated shutdown tests cover those
  calls. Fault reporting assumes `io::ErrorKind` survives conversion to
  `io::Error`. The unbounded loops prove safety, not termination.
- TLS `flight` takes the same locked rustls completion, version, role and sticky failure observations. The verified steps preserve the observed handle through flush, retry and publication. The source link checks the observer's argument and post-flush fault check; it still trusts `Arc` identity, native lock ownership and the foreign session state. `single_byte_progress_completes_handshake_transfer_and_shutdown` and `a_reader_finishes_a_cancelled_writers_close` exercise this link. `encoded` denotes the actual queue under the returned guard after rustls accepts the prefix, not a cryptographic specification. Only `write_tls` drains it into the sender. See `application_bytes_do_not_reach_the_wire_in_clear`, `a_dropped_handshake_closes_the_stream` and `both_orders_singletons_and_missing_alpn`.
- [TLS sender loan](tls-proof.md): `Gate` models a single caller's lock
  observations, not a shared mutable snapshot after unlocking. Its adapter
  must lock the same mutex, expose its exact value, drop the guard on unlock,
  clone the same task identity and perform each indicated callback once.
  `SendState` supplies the actual idle flag and a callback-free fan-out Arc
  clone. Rust supplies two exclusive halves, no leaked loan, synchronous drop,
  and exclusive `into_inner` after both halves stop. The links check selected
  acquire/return and callback call sites; implicit Drop, poisoning, panic
  cleanup and eventual executor delivery are not verified. See `return_wakes_only_the_latest_poll_and_forwards_failure`,
  `blocked_halves_do_not_keep_waking_each_other`,
  `a_synchronous_transport_wake_can_reenter_the_other_half` and
  `a_panicking_writer_releases_the_reader_and_is_never_polled_again`.
- [Unsplit TLS](tls-proof.md#unsplit-turn) links the side and home at the
  turn and loan call sites and checks explicit unlock before detachment
  is delivered or retired. Callback progress, unwinding and implicit Drop
  are not verified by the no-unwind locked steps.
- [Scheduler marks and room stock](core-park-proof.md) assume native SeqCst
  word and strong CAS semantics, with no weak-memory theorem for stock
  publication. The [stock projection](core-park-proof.md#linking-the-stock-predecessor-and-seat)
  checks retries on actual supplied predecessors and part-preserving refunds.
  The adapter still supplies the matching role owner, the foreign parker's
  mutex and condvar, real scan observations, and unique returned units.
  A finite prefix work bound is not a wait bound. The
  [packed-word proofs](packed-words.md) check field separation, not native
  publication, full-generation reuse or a simultaneous view of multiple slots.
  The stock scan additionally needs fewer than 2^32 returns to one part between
  its observations; the readiness snapshot similarly relies on fewer than 2^27
  reports. The [running checks](proof-gap-review.md#running-checks-for-the-first-class)
  do not discharge those assumptions.
- TLS `fanout::Dispatch` counts direct calls per delivery, excluding reentrant
  calls. The adapter must clone the right task, serialize the pair under the
  same mutex, unlock before handing each detached pair to `deliver` once,
  identify the running half on completion and call `Waker::wake` once per
  dispatch without unwinding. Atomic readiness and eventual service remain
  external. See Loom `both_halves_observe_a_send_wake`,
  `completion_wakes_the_latest_other_half` and the synchronous reentry test.
- TLS `Operation::progress` assumes a fresh operation starts at zero with the exact moved batch (empty for flush and close). Pending preserves operation identity and appends precisely the next physical prefix, including hidden writes. Ready returns the same batch and success accounts for its full tail. The links check the reported cursor and the pinned operation's call sites, not physical progress inside the foreign writer or async lowering. `every_operation_can_be_dropped_after_every_poll`, `a_dropped_write_accepts_nothing_at_any_cut` and `single_bytes_and_hesitation_lose_nothing` exercise short, suspended and resumed I/O. The normal completion cut checks that `poll_idle` records the actual result before the completion wake. Registration and panic cleanup remain premises. See `a_failed_send_is_permanent_but_received_data_stays_readable`.
- TLS `Packets` interprets `read_tls` as a bounded count or oversized-input
  error, then `process_new_packets` as the observed optional protocol error.
  The adapter must map only WouldBlock to absent plaintext and preserve the
  reported error on conversion. The session mutex serializes each observation;
  only the reader feeds it. See `a_protocol_failure_releases_a_blocked_writer`,
  `an_oversized_client_hello_is_answered_with_an_alert` and
  `a_corrupt_record_fails_both_peers`.


### WebSocket mask append

[`append_blocks`](../crates/ritsu-ws/src/frame/mask.rs) is a safe Rust
`external_body`. For input divisible by 16, assuming successful allocation, we trust it to preserve the prefix and
append the masked input in order. Pinned Verus lacks specifications for
`as_chunks`, `FlatMap` and `Vec::extend`. The 16-byte XOR is
verified separately. Its invocation and iterator composition are trusted. The
caller proves the split, phase and tail handling.
`append_matches_in_place` checks lengths 0–300, four phases and four prefix
and capacity pairs against verified in-place masking. `ws_frames` compares
encoded payloads with that same oracle for arbitrary keys and bytes.
The Kani harness `websocket_mask_blocks` checks two blocks for every payload, key
and one-byte prefix.

### WebSocket transport

The [session clients](websocket-proof.md#session-obligations) assume a
serialized port slot, normal destructor execution (no leaked leases), and
no stream effect on cancellation of a pending operation. Successful writes
report exactly the consumed prefix. An undivided send polls a flush once before
its timed wait and relies on the same rule when that poll is pending.
`Signals` counts calls after unlock:
`released` and `residue` broadcast on the corresponding events, and `pending`
observes work at the new lock acquisition, not necessarily at unlock. Event
registration, delivery, fair repoll and non-panicking callbacks are trusted.
`a_waiting_receiver_takes_over_a_cancelled_send`, `random_cancellation_with_both_forms`
and `a_blocked_sender_learns_how_the_connection_ended` exercise these adapters.
[Session links](websocket-proof.md#session-links) check the session's own
bookkeeping and the turn bound. The [output cut](websocket-proof.md#suspension-boundaries)
projects the offer and commit, with a modeled transport poll and an actual
short-write/flush replay on both forms. The timing of commits in both pumps
and the undivided send, the checkpoints before each decode step, the order in
`Lease::drop`, listening before the recheck, the roles, the decoder's limits
and the clearing of the read buffer are still pinned as text only.

For [split waits](websocket-proof.md#suspension-boundaries), `Signals::changed`
counts one request to `changed.notify_all`, not a receipt. `watch` assumes
faithful deadline equality and stop snapshots under the mutex, registration
before recheck and completion of each post-unlock request. It does not time
that gap. `close_timeout_holds_while_output_is_blocked` and
`a_blocked_sender_learns_how_the_connection_ended` exercise the wake path.
`cancelled_reads_keep_the_fragment_charge_and_one_reply` tests preservation
of the input cursor and decoder across cancelled reads on a scripted pipe.

The [shutdown and wait client](../crates/ritsu-ws/proofs/support/ws_wait.rs)
uses integer ticks for `Instant` and `Duration` and an opaque numeric label
for the I/O kind. It assumes monotonic readings, matching comparisons,
checked addition for representable deadlines and saturated duration arithmetic.
It does not establish a platform clock range. `timeout_at` must poll the
operation first, arm and service its timer on Pending, and not convert an
interruption into progress. The time of a message is the runtime clock's
reading less the time of the read that left it unfinished. See
`interruption_does_not_renew_a_stalled_write_or_flush`,
`ping_and_message_deadlines_do_not_move_the_idle_limit`,
`invalid_write_counts_stop_without_replaying_the_prefix` and the
[liveness tests](../crates/ritsu-ws/tests/liveness.rs). Mask-key reservation
and the system random source are outside Verus; the frame tests check wire
behavior, not entropy.

The [scope-exit check](websocket-proof.md#shutdown-and-peer-waits) separates
balanced explicit transfers from implicit destruction. `violations_are_reported_to_both_sides`
checks the receive adapter, including fragmented limits and UTF-8 with a
control in between. `report` and `usable` verify the public variant and payload
assuming `io::Error::from(kind).kind() == kind`; `terminal_errors_keep_the_stream_kind`
checks both adapters. Handshake-only payloads are opaque to this proof.
`client_waits_for_the_server_to_close_the_stream` and
`the_stream_is_closed_for_writing_before_the_end_is_reported` exercise actual
phase selection and timer service. `a_blocked_send_does_not_keep_a_message_unfinished`
checks charging across actual read-ahead polls. Neither test proves fair service.

### HTTP server waits and return

The [HTTP/1 server proof](http-server-proof.md) loads production wait
selection with seven same-named configuration fields and `u128` nanoseconds
for `Duration`. It trusts order, minimum and saturating subtraction on
representable durations, the supplied rate allowance, installation of the
selected timeout on the indicated operation and monotone elapsed samples.
Saturating elapsed addition at Rust's smaller maximum still exhausts every
representable total. Clock sampling, poll
priority and timer delivery are not verified. `each_wait_has_its_own_timeout`,
`ready_pipeline_wins_even_with_no_wait_budget` and
`slow_but_steady_bodies_hit_the_total_and_rate_limits` test that boundary.

The [keep-alive link](http-server-proof.md#production-adapter-links) checks how
`prepare`, `conclude`, `drain`, `finish` and `read_piece` use these decisions, over
models of the decoder, the stream and the response writes.

The adapter must call `first` only at connection start, advance permits
on the same connection, report a caught poll panic as `None`, return the core
once, preserve send order and pass the actual flush result and retained
input cursor. `next_head` must pass the parser's actual head and partial
flag to `refill` and report a skipped line only when both are absent.
`split_empty_line_returns_to_idle`, `exchange_drop_requires_a_clean_finish_before_another_handler`,
`cancelled_reads_resume_and_cancelled_writes_close` and
`pipelined_requests_answer_in_order_for_every_split` exercise these cuts.
No assumption of panic-free user code, or guarantee of recovery from a
second panic during unwind, is implied.

At the [server cuts](http-server-proof.md#dropping-a-suspended-connection),
trust the compiler to preserve the same pinned child and live locals on
Pending, resume once per poll at that child, and on cancellation run live
destructors once without continuing the loop. In particular `Request::drop`
must decrement the same monitor, `Stopwatch::drop` must supply the elapsed
sample to `charge`, and dropping a timer must release its registration.
The `u128` proof of `charge` uses a larger saturation point than `Duration`;
both are monotone and reach every representable limit on overflow. Assume
zero for default duration. `drop_after_each_poll` and
`cancelling_collection_releases_the_request_but_not_an_outstanding_loan`
check observable cleanup, not driver slot reclamation. The separate runtime
test `cancelling_or_resetting_timers_releases_every_registration` exercises
registration removal. The test-clock tests
`cancelling_a_read_does_not_refund_elapsed_body_time`,
`interrupted_writes_do_not_restart_the_progress_timeout` and
`flushes_share_the_response_rate_budget_with_writes` exercise timer wiring.
`failing_and_panicking_handlers_only_end_their_connection` checks unwind
capture. The loop cannot revoke a retained exchange or an upgraded stream.

### HTTP idle probe

The [idle decision](http-client-proof.md#one-poll-input-check) trusts `probe` to
poll one `fill` at most twice, a turn apart, with a waker of its own, to pass each `Poll` and the
wakes during it to `look`, and to stop at the first answer. The mapping from
there to the permit is checked. The [last look of the server](http-server-proof.md#wait-and-shutdown-boundaries)
trusts `attempt` in the same way, with up to 256 turns. `check_idle` must supply that same stream to
`observe` after its last response. Rust ownership and field privacy keep the
borrow with the decision across pool checkout. The adapter inside `client` must
use that borrow immediately in `transact`. Pinning, cancellation-safe reads and
accurate buffer observations are outside Verus.

The [checkout link](http-client-proof.md#production-adapter-links) also checks
`on_pending_look` and the branches of `look_at`, over a modeled receive.

The proof takes **a pending poll in `coop::look` without a wake for a stream that has no input**.
An ordinary poll says less: it may answer from a record of earlier events. That is the [rule for a pending read](../crates/ritsu/src/io.rs) and holds for.

The [new-core attempt](core-readiness-proof.md#fresh-read-evidence) now
proves a fresh WouldBlock receipt for marked read Pending *after* budget
admission. The [composed client](http-client-proof.md#one-poll-input-check)
uses that receipt. The following are **still adapter obligations** in the
production async path. A thread-local mark passes through a synchronous
nested poll, not a deferred, offloaded or substituted poll. Neither a mark
alone nor the absence of a wake certifies arbitrary input.


| Stream | Mark, result and wake | Checked by |
| --- | --- | --- |
| Ritsu sockets | An interrupted read and a checkpoint wake in the poll. `AsyncRead` of the present core asks the system in every read, the core prototype in a look | `unconstrained_reads_wake_in_their_poll_only_if_interrupted` |
| TLS | The session passes on the wake of the stream below | `an_interrupted_idle_check_still_sees_the_end_of_a_tls_connection` |
| `FromTokio` over a `tokio::net::TcpStream` or `UnixStream`, on Unix | Tokio answers a read from its record of readiness. In a look the adapter therefore asks the socket itself | `input_or_an_end_on_a_tokio_socket_prevents_reuse`, `an_empty_tokio_socket_is_reused` |
| `FromTokio` over a `tokio::io::DuplexStream` | Every poll looks into the buffer. Tokio wakes a task without budget after the poll, so the adapter wakes it as well | `an_idle_connection_is_reused_unless_input_may_be_waiting` |
| `FromTokio` over any other stream | Nothing is known, so a pending look wakes the task and the connection is not reused | `a_stream_that_cannot_be_asked_is_not_reused` |
| TLS over `Unsplit` | **Not while the other direction holds the stream**: the read then wakes the holder, not itself. An idle connection has no output in progress, so no path to this is known | Reading only |
| `FromFutures` | Nothing is known, so a pending look wakes the task and the connection is not reused | `an_idle_connection_is_not_reused` |
| Streams of the user that implement `AsyncRead` | Nothing. The two cases look the same from outside | The documented rule only |

Until 2027-01-01 `FromTokio` passed on the pending poll of a Tokio socket. Tokio
had recorded that a short read left the socket empty, so a second response that
had arrived since then was not seen, and the client could take it for the
answer to its next request. A stream of your own that keeps such a record has
to follow [`coop::look`](../crates/ritsu/src/coop.rs) as well.

Before `coop::look`, the core prototype could also report a cached empty
socket after a short read, both on one worker and with worker-owned queues.
The `input_that_has_arrived_prevents_reuse` regression in `ritsu-compat`
requires a fresh observation ([decision 0621](decisions.md#decisions)).

No probe predicts what arrives after it. A server can send unasked bytes between
the check and its answer, and the client cannot tell them from the answer.
`bytes_sent_between_requests_never_answer_the_next_one` checks direct and
pooled sends against an exhausted checkpoint; `a_body_that_spends_the_budget_does_not_hide_stray_bytes`
varies body reads. `an_unconstrained_probe_ignores_and_preserves_the_budget`
checks the runtime boundary itself.

### HTTP pool adapters

The [queue proof](http-client-proof.md#idle-checkout) assumes a single locked queue for the requested key, distinct stream ownership, an accurate opening key carried by the response URL, monotone insertion times and exact elapsed nanoseconds. `Instant`, `duration_since`, `as_nanos` and mutable map lookup have no usable contracts here. `the_pool_reuses_only_finished_connections_of_the_same_origin`, `idle_limits_and_expiry_hold` and `an_idle_connection_makes_room_for_another_origin` sample these boundaries. The connector must resolve the supplied host and port, authenticate HTTPS for that host and keep its TLS identity policy stable across reuse. Scripted connectors do not prove peer authentication.

The [checkout link](http-client-proof.md#production-adapter-links) checks that
`exchange` and the drop of a response use the key of the request. That the map
lookups use that key, that only a return inserts and that equality of a key
covers scheme, host and port are compared as source text only.

The indexed proof treats entries as stable connection identities, with one immutable opening key each. The locked adapter must provide the matching queue and leave the others unchanged at the checkout or insertion step. Expiry and global eviction must only remove entries. The loan set must include every borrower, and fresh streams must not alias any live identity. `limits_hold_under_concurrent_and_cancelled_requests` and the reuse tests above sample these obligations.

`keep_account` assumes the observed strong count includes the map and a reference for each live place at the observation. `global_transfer_keeps_only_the_replacement_account` checks reference counts and both releases across replacement using ordinary Arc and Loom counters. `rebind` checks the guard returned for destruction, not the call to its destructor. `a_close_is_not_a_permit_release` observes the difference between guard and permit destruction and cancellation of a selected origin grant.

The [delivery proof](http-client-proof.md#permit-delivery) uses the existing normal-return wake log, not evidence of task service. It requires a faithful reuse observation, a matching queue and charge, and one permit release per held line after return or destruction. The count projection starts with one occupied lease; other charges include other queues and detached owners. The permit projection uses the state at its own lock acquisition, not an atomic snapshot of both semaphores. Each live origin ticket or held permit must retain a separate account reference (including while waiting on the total). This lower bound is separate from the open-place bound: one reference need not cover the sum of both bounds. The map must retain accounts under its lock, and a selected cancellation must run the acquisition destructor. Wake requests require faithful clones, eventual dispatch and repoll or cancellation. Budget deferral needs cooperative service.

`registration_races_last_release`, `idle_return_races_origin_cancellation`, `failed_connect_races_total_cancellation` and `cancelling_between_awaits_unblocks_both_lines` run the production acquisition, semaphore and lease cleanup with Loom locks and counters. They use ordinary Arc, small keys in real hash maps, one idle origin, no clock and a test driver instead of the response or connector. They do not verify key equality, reference observations, arbitrary evictions or the generated coroutine. `the_pool_reuses_only_finished_connections_of_the_same_origin` exercises response cleanup.

The [two-line cut](http-client-proof.md#cancellation-cuts) proves what the
release and total-ticket withdrawal steps do together, not that generated
cleanup calls them. `Arc::strong_count`, callback delivery, wiring at both
awaits and destructor execution remain trusted. `client_cuts` checks the
real fresh and reused request futures with both limits at one, and checks
that the incomplete decoder's connection is destroyed on response drop.
The framing theorem still assumes that Pending input has no unreported
consumption. `cancellation_passes_on_both_stages_of_admission`, `requests_over_the_limit_wait_in_order`, `cancelled_and_timed_out_connects_return_both_places` and `the_last_client_releases_idle_streams` exercise grant transfer and cleanup. An origin account stays alive while any borrower, idle stream or detached place owns it.

The [capacity proof](http-client-proof.md#open-capacity) uses `Counter` at a serialized observation: read the count, charge one on success and refund one owned place on release. The idle mutex orders all increments, including those of provisional origin places; per-location coherence of relaxed atomics must include earlier locked increments. Only decrements can intervene, so the sampled count is an upper bound at the increment. Each counter starts at zero. Map lookup must supply the same account and victim selection must remove one entry exactly when available. `two_openers_share_the_last_free_place`, `returned_after_checkout_transfers_both_places` and `detached_streams_still_occupy_both_places` exercise the adapter with Loom. They do not verify mutex scope or generated drops for all schedules.

`pair` checks the decision through the returned guards. Rust ownership and the adapter must associate each fresh guard with its ledger serial, move both charges with a local victim, and invoke `release` once on that same account at destruction. `a_detached_place_delays_connect_until_release` checks a provisional refund while the total is full, retry, cancellation and a failed connection. `cancellation_passes_on_both_stages_of_admission` cancels a selected total grant with successors queued on both semaphores and observes both wakes and exclusive reacquisition. A closing stream retains its charge until destruction; transfer must finish destruction before calling the next connector. A connector must abandon a cancelled call and dispose of its stream on drop. One call may race addresses, so the bound is not on raw descriptors or kernel TCP state. Progress needs terminating destructors and service after a cooperative yield.

`valid_host` supplies ASCII name syntax and digit-only port suffixes. Verus rejects `host.parse::<Ipv6Addr>()` and `host.to_ascii_lowercase()`; even `format!("{}:{}", host, port)` did not establish a longer string than the host. We trust bracket validation, slicing and the [request adapters](#http-request-bytes). The production decimal writer replaces `format!`. `authority_reaches_connector_and_host_together` checks explicit and empty ports, IPv6, percent text, trailing dots and rejected inputs. `urls_and_hosts_are_checked_before_connecting` covers a supplied Host.

`Body::replay`, method classification, close classification, the received flag and one call to `prepare` per reused attempt are adapter obligations. `only_unanswered_idempotent_requests_on_reused_connections_repeat`, `no_replay_after_a_stream_write` and `retry_spends_the_only_fresh_attempt` test them, not arbitrary async traces.

### HTTP request bytes

The [redirect root](../crates/ritsu-http/proofs/redirects.rs) assumes `String::with_capacity` returns an empty string on success, not a capacity bound or allocation success. `authority_reaches_connector_and_host_together` and `short_writes_preserve_the_permitted_head_and_coalesced_body` check the exact nondefault authority, including brackets and internal zero digits.

The [request proofs](http-client-proof.md#request-bytes) do not verify the field clone, the literal Host name, `AsRef` conversion, unique Host and target checks, method spelling, or transfer of the resulting vector into the upload. They require complete packed storage, representable field sizes, and valid names, values and start components. `injection_is_rejected_without_output`, `valid_requests_survive_splits_and_encoding` and `urls_and_hosts_are_checked_before_connecting` exercise those adapters. The stream must accept exactly the reported prefix, no bytes on a dropped pending write or interruption, and each successful data count must reach settlement once. The short-write test compares the entire request including a coalesced body at every positive write limit up to its size. `an_early_response_leaves_the_request_unfinished_until_asked` tests early termination, not all schedules.

### HTTP redirects

The [redirect proof](http-client-proof.md#redirect-fields) takes the bytes of
one Location value. It uses the [shared UTF-8 contract](../crates/verus-memory/proofs/support/std_specs.rs)
for checked conversion of the value, host and field names. The new
`str::to_ascii_lowercase` specification assumes length preservation and
bytewise folding of ASCII A–Z only. `urls_split_into_origin_and_target` and
`redirects_and_pool_keys_agree` exercise case, explicit defaults, bracketed
IPv6 and lookup with the derived Eq and Hash. `valid_host` is a total gate:
no facts about its answer are needed for the origin of an accepted reference.
Host grammar, including the standard IPv6 parser, is tested, not proved.

[Selection](http-client-proof.md#from-retain-to-compact) assumes well-formed
storage. Token validation supplies ASCII names. A stateful callback need not
agree with any predicate; the redirect closure does. The test
`retention_preserves_bytes_and_visits_repeated_names_in_order` covers the
stateful API and opaque values. `redirects_are_opt_in_and_shed_credentials_across_origins`
exercises the proved first-value lookup, target merging, method choice, reuse of the
filtered list across awaits and serialization, including a return to the first
origin. `urls_split_into_origin_and_target` checks authority formatting; the
lookup proof starts at well-formed response storage, not delivery by the peer. We rely on Rust ownership and privacy for the permit moves. Verus does
not check the generated future, the initial call count, dispatch to the peer,
or secrets embedded in allowed values.

### Address family

[Connect](../crates/ritsu/proofs/shared/connect.rs) treats `SocketAddr` as opaque
and assumes `is_ipv6` gives a fixed family bit for each value. No assumption
about the distribution or uniqueness of addresses is needed. The
`stable_starts_and_original_last_error` test exercises both variants, repeated
entries and the original index used for errors. Allocation by the proof
client uses vstd's Vec contracts; production ordering has no Vec.

### New core attempt boundary

The [ticketed store](core-readiness-proof.md#one-report-without-a-retry)
models successful lock and release with a vstd exclusive guard. The proof
checks the transfer of both rows and their word views, not the native
mutex implementation, poisoning or Rust's implicit destructor paths. The loop still relies on kernel watch
installation reporting existing readiness and later edges (`sockets`),
SeqCst word operations and mutex handoff (`readiness_check`), and stable
Arc identities through `OnceLock` and the locked moves map. Promotion must
reuse the same readiness and retire the private key once; `place_after`
must publish a unique successor per old key. A stale relaxed promotion flag
must recheck under the map lock. See `promotion_withdraws_the_private_key_and_keeps_the_other_reader`,
`promotion_after_shutdown_still_unregisters_the_worker_key`,
`sockets_outlive_their_runtimes` and `removal_during_delivery`. These tests
do not verify the map, atomic visibility, source lifetime or callback service.
`attempt_tests` injects reports and distinguishes two wake targets; it does
not assume that another reader's clear wakes the current one.

[Observed empty](core-readiness-proof.md#observed-empty) adds no trusted
declaration. Interpreting the clear as an observation requires the same
source and side, a pre-call `Seen` less than 2^27 reports old, and a genuine
would-block or draining TCP result without urgent data. `delayed_clear`
checks the exact generation limit, not a bound on real delays. See
`report_between_observation_and_clear_forces_another_read`,
`a_read_that_a_passed_descriptor_cuts_short_hides_nothing` and `split`.
`receiver_pressure_is_not_a_sender_drain` tests an exception with injected
receiver pressure; Unix datagram retry also needs timer service.
`promotion_keeps_current_waiters_only` checks row reuse and
`successor_watch_reports_data_already_present` tests the new kernel watch.

### Waker identity is not a call receipt

The only new external body is [request](../crates/ritsu-core-proto/src/task/requests.rs):
`waker.wake()`. Its contract appends that exact opaque `Waker` once to a
caller-owned tracked sequence. This records one **direct request** to its
target, not a poll, a distinct task or an arbitrary callback effect. Two
identical values occupy two positions. There is no credit for dropping one.
The vector and deque loops must extend the incoming log by their whole input.

The checked callback is the block inside `contain!`. In production the macro
wraps that block in `discard(catch_unwind(AssertUnwindSafe(...)))`; the
[proof adapter](../crates/ritsu-core-proto/proofs/support/requests.rs) checks
the block directly. This requires normal return. Passing `Tracked(log)` in
`|| request(waker)` fails with “closures capturing a mutable reference”.
There is no assumed contract on containment or recovery. Recheck that the
wrapper invokes the block once; unwind and payload destruction are tested,
not verified. `equal_targets_still_receive_one_call_per_timer` observes
1, 2, 1 through two driver passes, and `a_closed_driver_leaves_no_waker_in_a_source`
observes four calls to one target across two rows.

[RawWaker::new](https://doc.rust-lang.org/core/task/struct.RawWaker.html#method.new)
says “For each operation on the `Waker`, the associated function in the
`vtable` of the underlying `RawWaker` will be called.” The [vtable contract](https://doc.rust-lang.org/core/task/struct.RawWakerVTable.html#method.new)
requires a clone to wake the same task and both wake operations to wake the
associated task. [Waker::will_wake](https://doc.rust-lang.org/core/task/struct.Waker.html#method.will_wake)
says “if this function returns `true`, it is guaranteed that the `Waker`s
will awaken the same task.” False gives no inequality. Drop releases resources;
it earns no wake credit, even if a destructor reenters the runtime. A broken
callback can redirect or lose a request, panic or block the rest of the batch.
Even lawful wakes can coalesce. `hostile_wakers_stop_neither_the_owner_nor_other_timers`
tests panic isolation, not task identity or executor progress.

Verus `0.2026.12.27.fb52791` accepted an opaque target with clone equality
and the one-way `will_wake` implication. Save this minimal failing extension
as `probe.rs` and run `"$VERUS" probe.rs`:

```rust
use std::task::Waker;
use vstd::prelude::*;
verus! {
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExWaker(Waker);
pub uninterp spec fn target(w: Waker) -> int;
pub assume_specification[Waker::wake](w: Waker, Tracked(log): Tracked<&mut Ghost<Seq<int>>>)
    ensures final(log)@ == old(log)@.push(target(w));
fn main() {}
}
```

E0061: `assume_specification` requires an exact signature, `(Waker) -> ()`.
The same extra argument fails for `wake_by_ref(&Waker)`. A `Tracked<int>`
receipt instead of `()` fails with E0308. `with` on an external function
specification still adds an argument. Neither std method has a mutable log.

A pure `ensures notified(target(w))` **accepted both wrong programs**.
Call `w.wake_by_ref()`, assert that predicate and append the target to a
caller log. Now omit the second call or wake a different target. The old
predicate still proves the second assertion and the same append, even with
`target(w) != target(other)`. `assert(false)` after clone, comparison and
both wake forms failed as expected; that is not a consistency proof. We need
a fresh effect tied to each actual invocation. The one-line wrapper can take
the erased argument that std cannot. `task::call` itself must prove the
append; replacing its invocation with a drop fails the postcondition.

### Channel and lock adapters

[History cuts](record/primitives.md#channel-and-lock-histories) assume the
same lock and ticket identity throughout, fresh registrations, faithful
observer clones and one exclusive borrower when recovering a forgotten
registration. The FIFO journal checks `BTreeSet` insertion, removal and
length. Verus rejects `due.range(..id).count()` because `btree_set::Range`
and `range` lack specifications. [The prefix proof](../crates/ritsu/proofs/shared/fifo_due.rs)
counts smaller keys by ordered iteration. Equivalence to the standard
range adapter and the mapping of the locked wrapper to these steps remain
assumptions checked by [source comparisons](../scripts/fair-queue.py),
`selected_writer_losing_a_race_keeps_its_place` and
`an_older_loser_receives_the_retry_of_a_newer_one`. The exclusive cut assumes
the forgotten owner cannot poll again. `spsc_sender_replaces_a_forgotten_registration`
and `an_already_selected_or_orphaned_call_does_not_reserve_a_value` exercise
both sides of selection. This cut does not recover a lost linear handle.

The [loan clients](record/primitives.md#future-loans-at-the-lock-boundary)
carry tracked permissions at explicit cuts, not fields added to the runtime.
Assume one authority per resource and side, one fresh identity per borrow,
and that the adapter passes its own live fields and permission to each cut.
Only an exclusive replacement can invalidate the old association. A forgotten
borrow need not run cleanup. Budget deferral leaves a pre-registration call
without a ticket. Assume the wrapper retires cancelled inputs once and does
not reenter a terminal cut. `one_loan_at_each_poll_cut`,
`exclusive_payload_at_each_poll_cut` and `recovered_writer_returns_its_own_input_on_close`
exercise the concrete guards, repolls and input identity. `Access` is private:
the terminal check belongs to the public `read` and `write` async functions,
not to `Access::poll`.

Two stops on the pinned verifier, independently inside `verus!` with the
prelude and the standard `Future`, `Pin`, `Context` and `Poll` imports:

```rust
struct Handle { ticket:Option<u128> }
impl Future for Handle {
    type Output=();
    fn poll(self:Pin<&mut Self>,cx:&mut Context<'_>)->Poll<()> { Poll::Pending }
}

pub struct Call<'a> { pub ticket:&'a mut Option<u128> }
impl Drop for Call<'_> {
    fn drop(&mut self) ensures final(self).ticket.is_none()
        opens_invariants none no_unwind { *self.ticket=None; }
}
fn cancel(ticket:&mut Option<u128>) ensures final(ticket).is_none() {
    let h=Call{ticket};
}
```

Even the stuttering poll fails the inherited postcondition at `future.rs:30`.
The destructor verifies, including its explicit postcondition, but `cancel`
does not. The missing links are a poll contract relating the pinned state
across calls and application of the destructor contract on implicit scope
exit. The source checks and tests are not proofs of those links or of
unwind cleanup. No new external body.

The FIFO close client projects each detached
`into_values()` by ordered extraction and uses the existing `requests::call`
for the normal payload of each wake. It assumes one such call per iterator
item, not callback return or progress. `channel_close_finishes_notifying_peers_after_callback_panic`
and `close_keeps_the_detached_observer_of_a_cancelled_sender` exercise that
boundary. A reply assumes one use per live end, with terminal repolls
outside that session (`oneshot_callback_can_finish_the_receiver_before_returning_or_panicking`).

Mutex and RwLock prove selection, not the destruction of the guard, the
inline-first representation of `Admitted` or invocation after unlock.
`guard_restores_mutations_before_failed_notification_and_cancellation` and
`refreshed_readers_sharing_a_target_each_receive_a_request` exercise this:
the latter reenters, panics and still sees two requests to the same target.
[Bounded models](../crates/ritsu/loom/tests/observer_history.rs) run locked
steps with model guards and a caught `Wake` panic, not production unwinding.

In addition to the three [scope-exit, unlock and catch stops](#semaphore-dispatch),
these minimal bodies inside `verus!` fail on `IntoValues` and `reserve_exact`
respectively, even with `std_specs` from the FIFO root:

```rust
fn values(m:std::collections::BTreeMap<u128,u8>) { let _=m.into_values(); }
fn batch(v:&mut Vec<u8>) { v.reserve_exact(1); }
```

No new trusted body. Connecting the wrappers needs consuming iterator
contracts, the inline batch refinement, and cleanup and unwind semantics.

### Semaphore dispatch

The [history proof](record/primitives.md#semaphore-grant-histories) uses
`requests::call` for the normal `Waker::wake` payload of `wake_selected`,
not for its panic policy. No second external body. The link from that
adapter to `finish_observer` is trusted. [Source checks](../scripts/fair-queue.py)
pin both release and cancellation to drop the pool guard, dispatch the
unchanged selection once and only then retire any displaced observer.
They check the `Waker::wake` argument and the ordinary and isolated arms,
not the semantics of the lock or of containment. Assume each wrapper calls
its payload once, a faithful clone, one pool per handle, a live ticket
until collection or cancellation, and normal lock and allocation success.
The proof does not turn a request into a poll or prove Rust runs Drop.

`callbacks_run_outside_queue_lock` reenters the pool. `panicking_replacement_leaves_both_grants_cancellable`
checks the refreshed target, repeated target and post-panic capacity.
`failed_retirement_and_peer_wake_still_allow_selected_cancellation` checks
the original unwind. The [Loom credit tests](../crates/ritsu/loom/tests/credit.rs)
race dropping the head against a panicking wake and dropping a peer against
staged rollback. They use production credit and dispatch steps with model
guards and direct `Wake`, not production panic containment.

Minimal stops on the pinned verifier, inside `verus!` with the prelude
(run separately; the mutex example also uses `std_specs` as in the root):

```rust
struct Right<'a>(&'a mut usize);
impl Drop for Right<'_> {
    fn drop(&mut self) opens_invariants none no_unwind { *self.0 = 1; }
}
fn release(n:&mut usize) ensures *final(n)==1 { let _right = Right(n); }

fn unlock(m:&std::sync::Mutex<usize>) { drop(m.lock().unwrap()); }

fn recover(w:std::task::Waker) { let _ = std::panic::catch_unwind(|| w.wake()); }
```

The destructor body verifies but the scope-exit postcondition fails.
`core::mem::drop` is unsupported even with the guard contract. The catch
fails on the closure's `UnwindSafe` bound. A normal-return contract would
not establish the cleanup path on panic.

### Standard collections and guards

[Shared specifications](../crates/verus-memory/proofs/support/std_specs.rs)
supplement vstd, not the runtime. The assumptions are restricted to std:

- Checked `str::from_utf8` accepts exactly `vstd::utf8::valid_utf8` and
  preserves the bytes. `Utf8Error::valid_up_to` gives the longest complete
  prefix. `error_len().is_some()` means no suffix repairs the input; otherwise
  at most three bytes remain. The value of a present error length is unused.
  `cargo +stable test --release --locked -p verus-memory --test checked_utf8`
  compares all 4,311,810,305 strings of zero to four bytes against RFC 3629
  byte ranges (debug checks through two). This tests std, not the equivalence
  of the recognizer to vstd or the contract on longer inputs.
- Normal consumption or drop of `VecDeque::drain` and `Vec::drain` removes
  exactly the range. The deque iterator is finite: each yielded item
  decreases its remaining length. `Extend` appends in iterator order for vectors and
  deques. No leaking the cursor, allocation failure or panic in drop.
- `BTreeMap::first_entry` exposes the least binding under a lawful order.
  `get` borrows its value, `remove_entry` transfers the pair and a resolved
  entry left alone retains it. Only these entry operations are specified.
- A successful `Mutex::lock` gives exclusive access through guard dereference.
  A client must prove its invariant initially and at each unlock. No claim
  about poisoned locks, fairness, unwind or guard leakage.

`cargo +stable test --locked -p verus-memory --test std_specs` compares
randomized traces against slices and a table of optional values, including
partial drains and reacquisition. This samples the assumptions; it cannot
establish std's implementation or the soundness of the verifier.

### Experimental HTTP/3 field sections

The [receiver proof](../crates/ritsu-http-proto/proofs/h3_fields.rs) is generic
in two synchronous, deterministic, non-unwinding operations (`Sections`).
Their results are uninterpreted, not assumed to be successful. The concrete
`Wire` implementation is checked by review and [tests](../crates/ritsu-http-proto/tests/h3_fields.rs),
not by the trait contract. `decode` selects the head or trailer budget and
calls [static QPACK](qpack-proof.md). Its Huffman reader is the verified
[HPACK bit loop](hpack-proof.md); the concrete tree, wrapper selection and
error translation are tested. `project` uses the shared token, method, host, target,
trailer and header checks and constructs the HTTP types, including joining
Cookie and preserving the declared length and sensitivity. These conversions,
std collection growth and drops are outside the non-unwinding proof. The
`h3_request` corpus compares the result to the HTTP/2 receiver on the same
lists. No clock, transport or user callback runs in the field layer.

### HTTP/2 vector reservation

[The frame proof](http2-frame-proof.md) supplies a standard-library
`assume_specification` for `Vec::reserve_exact`, which vstd does not model.
For one-byte elements and a requested total no greater than `isize::MAX`,
a successful return preserves vector length and contents. It says nothing
about capacity, allocation success or timing. The codec uses it only for
`Vec<u8>`. `full_padding_survives_payload_reservation_and_split` checks the
stored header across reservation; `frame_storage_and_wire_limits` checks
outgoing size and `discard_and_rejection_do_not_reserve_payload` checks
that skipped and rejected frames do not grow storage.

### HTTP/2 driver replay

[Output](http2-output-proof.md) includes the [codec proof](http2-frame-proof.md)
and the stream root. Their combined `reserve_exact` contract is the union
of the two std cases, not an assumption about the adapter. Driver cuts
require the stated lifetime byte budget, control IDs, matching ACK debt
and key-to-command association. The async loop and callbacks are outside
that induction. `Payload` borrows immutable
command bytes. `Transport` accepts exactly the reported prefix of the five
slices (the adapter skips only empty slices), none on Pending or error,
and reports successful local flushes
truthfully. [Driver links](http2-output-proof.md#driver-links) check the
adapter around that stream, DATA delivery and the accounting of written pages;
the stream itself, the mutex and the identity of each `Mail` remain assumed or
pinned as text. A terminal transport error precludes replay even if a lower layer
buffered data. `owned_data_keeps_the_exact_suffix_through_short_writes_and_reset`,
`interrupted_write_and_short_final_goaway_keep_the_exact_suffix` and
`receipt_trace_matches_flushed_prefix` exercise these boundaries.
`pair_releases_each_owner_and_receipt_at_its_own_cut` exercises a cut inside
the second header and `warm_download_counts` checks the plain and TLS writers.

[Driver row histories](http2-output-proof.md#driver-row-reuse) check dispatch,
split restoration and removal on the production deque. Assume std
`VecDeque::rotate_left(n)` returns the suffix followed by the first n rows;
a right rotation uses the complementary cut. `hundred_ready_replies` and
`reset_middle_or_fail_flush_preserves_first_receipt` exercise rotation and
removal. `issuer` denotes the fresh `Mail::new` allocation's stream key;
`launch` must pass a clone of this Arc, not a sibling's. The scoped ID is
never an address. `seeded_terminal_relock_after_reset_close_or_exit` checks
Arc distinction at actual address reuse. Assume Rust runs row Drop on
removal or driver destruction, calling `Mail::close` on that row before
aborting its child; `shutdown_with_every_response_slot_full_aborts_and_reaps_at_grace`
and `close_between_last_write_and_flush_never_reports_success` exercise it.

[Outcome histories](http2-output-proof.md#one-logical-outcome) use the same
row, queue and mailbox until retirement. The adapter supplies a request or
built-in command, no producer or endpoint return before launch, the actual
spawn result, dirty scans, returned and started bits and the correct removal
cause. Check `connect_releases_its_head_after_the_501_flushes_without_a_child`,
`interim_response_still_needs_a_final_reply_on_return`, `d1_cancel_both_ways_and_hold_permits_until_join`
and `cleanup_and_late_join_leave_one_early_reply`. Only the last fragment
calls `complete`. A split restoration must be the same unfinished command;
gather and write completion may refill only before a terminal selection.
`owned_data_keeps_the_exact_suffix_through_short_writes_and_reset` and
`pair_releases_each_owner_and_receipt_at_its_own_cut` exercise those links.
The outcome induction allows arbitrary valid protocol snapshots at visits;
applying the separate `one_end` and `cleanup` proofs requires consecutive
states of the same connection, not a different valid stream table. See
`d12_early_success_flushes_before_65_no_error_resets` and the stale cancel
in `close_between_last_write_and_flush_never_reports_success`. No new
verifier axiom, eventual flush, application observation or peer delivery
is assumed.

[Shutdown and control selection](http2-output-proof.md#shutdown-and-control-selection)
use that same adapter boundary: observe cancellation before the turn, pass
`stop` the connection's own pending slot and pass the FIFO result unchanged
to the encoder. `d13_one_goaway_before_settings_ack_and_finish_admitted_requests`
and `reset_passes_a_zero_window_reply` exercise these links. The grace test
above checks the clock input; no bound on repoll or forced reclamation is
assumed. Peer GOAWAY does not call local stop.

The async loop must forward each action, ID, current index and flush frontier
faithfully to the checked steps. It must not reuse a connection epoch with
outstanding keys. It must subtract space once under the mailbox lock (sum
both amounts only for the same ID). `active` must
include all wire owners before `activate`; `room` observes the same queue as
`enqueue`. `active_pair_blocks_refill_and_split_grant_keeps_the_allocation`
and `hundred_large_replies_wait_for_output_space` test these links. As below,
`refund_cut` assumes the actual Drop runs the refund step once on the
command's own charge; it does not verify implicit destruction.

**Same-mailbox await.** Across `changed.notified().await`, assume the future
retains the borrow returned by `enqueue` or `finish`, resumes at the receipt
loop and locks that same `Mail`. Each successful lock transfers the current
sealed state for that mutex; guard drop restores it. Other holders can run
between polls. This is the link from the checked resource transfers to Rust
`Arc`, std mutex guards and async lowering, not an assumption that the slot
stayed unchanged or that the send succeeded. `seeded_terminal_relock_after_reset_close_or_exit`
checks the live future through spurious notifications, closure and driver
row reuse. `close_between_last_write_and_flush_never_reports_success` also
covers cancellation. No wake delivery or destructor scheduling is inferred.

The [budget induction](http2-output-proof.md#budget-lifetime) assumes a
modification order per address, not a snapshot. `Tally` must install only
the successful `try_update` candidate against its actual predecessor;
retries install nothing. Each Relaxed `fetch_sub` must apply the exact
debit once to the original account. `h2_budget` runs these bodies under
Loom; `concurrent_growth_cannot_overbook` tests the native server cap.
The ledger client proves fresh, non-reusable slots with vstd map tokens,
including shrink to zero and transfer through `install` and `take`. It
assumes `Counter` histories, not a specification of `Tally`. The adapter
must associate each successful amount with that token and its original
Arc, preserve the association in moves, and call `refund` once on destruction.
In particular `release_page` consumes the owner before unlock, but scope
exit does not supply a Verus postcondition. `split_data_moves_the_read_page_and_preserves_the_next_frame`
checks the actual debit. At `release_base`, the last Arc must imply that
only the base remains and `used.get_mut()` supplies that exact amount.
`budget_cancel_at_limit` tests cancellation, unwinding and final Arc
release; `budget_cancel_at_grant` tests notification and command cleanup.
Assume normal Rust destruction (no leaks or abort), not eventual delivery
or a deadline for release. `d3_charge_one_hundred_streams_and_refuse_at_both_limits`
and `split_data_moves_the_read_page_and_preserves_the_next_frame` exercise
the retained capacity bound and ownership transfers.

Selection calls `Streams::{writable,commit,grant_coalesced}` and `Key::id`
directly in the output root. The driver must supply the live key paired
with the current queued suffix, faithful command flags and room for the
frame. The split-window, half-window and empty-finish replays check examples.

### HTTP/2 request pages

The [body cuts](http2-proof.md#request-body-cuts) assume the driver forwards
one DATA event once to its keyed mailbox, including the same bytes at the
front of the wire buffer on a nonempty direct install. The table bounds
cumulative accepted bytes by `u32::MAX`. Allocation and the budget callback
must return normally; a failed reservation must clear rather than publish. The
driver then resets the stream, unless that DATA frame ended it and the reply
had already closed its side: nothing is left to reset, and the reader gets its
error when the flush covers the reply.
`a_refused_last_page_of_a_closed_stream_ends_the_read_at_the_flush` checks it. `split_data_moves_the_read_page_and_preserves_the_next_frame`,
`shared_page_pressure_resets_only_the_upload` and
`body_count_survives_window_replenishment_and_never_wraps` exercise these links.
Assume exclusive mailbox access per cut, no reuse after terminal discard,
`Vec::drain(..offset)` removing exactly that prefix, and collection reporting
the same endpoint's absolute `through`. `chunk_wait_rechecks_after_cancellation_and_mixed_reads`
and `d14_consumption_alone_flushes_both_grants_or_stall_cancels` test these.

A wake argument also needs the [Notify contract](record/primitives.md),
one active reader, clearing the hint before a competing wait, forwarding a
selected signal on cancellation, and normal unlock, callback, Drop, join and
driver service. `body_notice_survives_cancellation_after_selection`,
`cancelled_read_preserves_bytes_and_cancelled_write_resets_only_its_stream`
and `data_pages_expire_or_fail_without_waiting` exercise these boundaries.
No eventual service or independent receive window is inferred.

### HTTP/2 stream allocation and codec boundaries

The [stream root](../crates/ritsu-http-proto/proofs/h2_streams.rs) supplies the
missing std specification for `Vec::reserve_exact`: for the bounded requests
here (length plus additional at most 65,536), successful allocation preserves
the element sequence. No capacity or allocator behavior is inferred. See
`cancel_during_trailers_releases_padded_data_once` (fragment growth and live
entries) and `priority_ids_and_active_bound` (idle reservation). The frame
and field adapters supply values, not verified implementations of those
codecs. See [stream contracts](http2-proof.md).

### Task result receiver

The word's waker policy is a parameter, instantiated as `Some` for the
handle, not a global axiom. The [child queue](../crates/ritsu/proofs/children.rs)
borrows the hand until the wait ends. The contract supplies a matching
signal right on a completed await, not on future construction.

[Receiver slots](core-scopes-proof.md#result-ownership) require a side paired
with the same allocation and a truthful `has_output` for the concrete stage.
The word proof uses its existing atomic invariant, not a native memory-order
proof. Delivery still relies on faithful waker cloning, the matching ready
key, `Ended` retaining a raced result, normal destruction and no leaked
handle. `no_waker_stays_behind_after_the_end`,
`abandoned_ordered_wait_keeps_front_and_releases_parent`,
`finish_during_a_scan_keeps_the_exact_generation` and
`detach_on_either_side_of_finish_and_join_after_take` exercise these paths,
not all races. No new verifier axiom.

### Supervisor run events

[Run phases](core-scopes-proof.md#supervisor-runs) require one matching end
per outstanding run, no restart after terminal removal, and no early end
from a still-live task on a restart path. Start and stop tokens must match.
The clock must give monotone times and classify expiry by saturated elapsed
time at least the configured window. The budget is fixed per child. No new
axiom models the clock, abort hook, unwind, result conversion or select loop.
See `spawned_children_are_aborted_after_the_grace_period_and_destroyed_first`,
`a_group_restart_waits_for_an_aborted_child_until_the_shutdown`,
`old_restarts_leave_the_window` and `an_explicit_limit_still_stops_the_group`.

### Queue retirement

[Queue ownership](core-park-proof.md#from-a-queue-value-to-a-task-allocation)
assumes that the worker supplies its own local pop and accurate live pinned
count under the queue lock. The worker must keep the selected `Runnable`
until the drop outside the lock. `local_tasks_are_waited_for`,
`a_local_future_is_dropped_on_its_worker` and
`dropping_the_runtime_destroys_every_future_once` exercise this boundary.
The induction treats the returned candidate as handed off, not evidence of
a completed destructor. No allocation identity or stock contract is assumed
inside the verifier.

### Timer coverage

The [timer induction](core-timers-proof.md#coverage-through-a-wait) uses
per-slot SC permissions and the [held role](core-park-proof.md#timer-registrations-and-the-role).
The native loads must denote those slots in order, with publication under
the store lock, a fresh scan after acquisition and no alarm replacement
outside the scan lock. The runtime must supply the right worker identity,
finish each first result by rechecking under that lock or setting the token,
and retain the role through the wait. A completed wake or new scan ends the
corresponding proof window. The [projected timer call sites](core-timers-proof.md#linking-the-native-call-sites)
now link the selected publication slot, due recheck, sampled role and
registration tail's recheck/token decision. There is still no joint native
invariant for the mutex, SC loads and physical wait. `registration_during_scan` exercises the lock and token paths; `timers_loom`
covers publication and removal, `call_loom` the park race. The kernel must
honor requests; a cached future target describes an outstanding alarm, not
an observed expiry. The private local queue has only owner adds; foreign
pollers use the process queue with direct notification on each new minimum.
`local_executor` and `local_park` exercise ownership and migration. Neither
helper-thread progress nor shutdown service is inferred from a timer hint.

### Shared queue lookout

[Duty](../crates/ritsu-core-proto/proofs/watch.rs) checks wrapping addition
under a finite registration credit budget and checks withdrawal after a
locked zero observation. The native driver must respect that bound and
provide the matching queue guard. See the [repair evidence](proof-assumptions.md#repaired-and-removed).

The [candidate observation links](core-park-proof.md#linking-candidate-observations)
check the unwatched builder path, same-worker empty/pile decisions and each
lookout decision given its actual sampled inputs. They do not turn a hint into
ownership or a request into service. The [gate proof](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue)
requires one enter/leave pair per worker sleep, including failed park and
retirement; the same mutex through wake request, collection and stop;
atomic condition-variable registration on unlock; and a wake request that
reaches an existing waiter. `lookout_park` explores two departures with
these transitions. `counters` tests idle rest and the first socket after
it. The native `lookout` tests use the real queue, monotone clock and
scheduler, including a departure with the worker watcher disabled. The
simulated runtime runs the same lookout loop with simulated time. Its timed wait
registers the deadline with the model clock, releases the gate, yields and
reacquires it. It does not model the native timed notification. A
sample describes the observed relaxed turn words only. Inferring a stall
requires timely observations and no full wrap between them. Adaptive task
help also uses a movable hint; the offer may be stale and grants no poll
right before the ordinary queue-lock recheck. The [cadence and progress proofs](lookout-budget.md)
use virtual time, matching loop cuts, an advancing clock, eventual lookout
service, and returning callbacks. Confirming a lasting stall assumes a
persistent observation and a spare sleeper, not eventual visibility or
successful theft. Nonblocking kernel looks can overlap another nonblocking
look, not a worker park.
`net` tests concurrent delivery. Last exit, and a shutdown that leaves a
worker behind, must stop collection before closing the driver. `shutdown`
and `a_blocked_lookout_keeps_neither_earlier_tasks_nor_shutdown`
exercise exit and detached callback lifetime. A timely wake additionally
requires scheduling, returning callbacks and available resources; none of
those are verifier contracts. The maximum time `W` of one user waker or
waker destructor is not the cost of a lookout iteration. The timer store
can detach every due timer, and one socket event can detach every waiter
on a reported side. The lookout invokes the batch serially before its next
sample. A wall-time guarantee needs a bound on the whole batch and on
native operation service. The [claim cut](core-skipped-wakes.md#open-the-muted-call-for-spare-work)
checks routing of a selected wake with the iRC11 seat premise, not a unique
helper or a durable obligation to search a particular queue.

### Recent ownership and service boundaries

- [Socket teardown](driver.md#socket-removal-during-delivery) relies on exclusive
  descriptor ownership and dispatch upgrading under the registration lock.
  No later dispatch can acquire a removed entry. Failure can retain a weak
  snapshot but notifies both directions. Detachment before waker drop and
  service of the self-wake are tested, not verified.
- Optional inline readiness relies on a descriptor-local mutex and
  OnceLock overflow path. Both paths require syscall recheck. The
  generation checks do not establish kernel event delivery.
- Cursor checks interpret explicit file and permit drops using linear
  permissions. Actual destructor behavior, unwind and syscalls are trusted.
- Linux registration uses F_GETFL and F_SETFL. The caller must exclude
  concurrent flag changes through descriptor aliases. Idle shutdown relies
  on the registry lock excluding new references, the live worker retaining
  its Arc and a reserved epoll token waking the thread via eventfd.
- Ring timeouts depend on monotonic samples and kernel EXT_ARG support.
  Expiry grants no right to access memory. Terminal counters classify
  already retired slots and are never an input to ownership transfer.
