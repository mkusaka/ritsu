# What must be proved for 1.0?

Prove that hostile bytes cannot cross request, stream or tenant boundaries or
exhaust an advertised budget. Then prove that accepted work, wakes and owned
buffers cannot disappear. Start with HTTP/2 output: correct credit arithmetic
alone cannot show that a receipt corresponds to a completed write.
Keep HTTP/3 experimental; it is not a [release condition](plan.md).

A row is done when the production path, including cancellation, failure and
shutdown, refines the stated contract. Link the checked bodies and composition
proof, state what the environment supplies and show a negative control that
breaks the invariant. A model alone does not close a production gap.

## Evidence and target contracts

Snapshot `835c8ec0`: `python3 scripts/proof-coverage.py` found 169 shared bodies
and 193 of 202 proof roots reaching production source. This counts connections,
not functions verified. **P** means a production body or explicitly identified
projection checked by Verus; **M** a model (Loom explores bounded schedules);
**T** a test, not a proof. Evidence names refer to the crate's `src`, `proofs`
or `tests` below [crates](../crates). See [P0](p0.md) for the underlying steps.

All targets assume the [trusted boundaries](tcb.md), including Rust, the verifier,
allocation and synchronization contracts. Progress additionally needs terminating
polls and callbacks, eventual driver and worker service, and delivery of wakes.
Derive service of individual tasks rather than assuming it. No wall-clock bound
or peer cooperation follows. Each last column is a target, not a current claim.

### Security and isolation first

| Part | What the evidence establishes today | Target and extra premises |
| --- | --- | --- |
| HTTP/1.1 framing | P `ritsu-http-proto/proofs/framing.rs`: split CRLF scans agree, bulk copies refine byte steps, body windows stop at the remaining length. T `chunk_boundary` checks the final blank line. | For fixed limits and request context, all splits reject ambiguous framing or consume exactly one message with the same untouched suffix; encoding preserves that boundary. |
| HTTP/2 codec | P `h2_frame` composes two gathers; `frame_bytes::size` checks the 24-bit length, `fragment` excludes prefix and padding. Not a frame legality proof. | Given negotiated limits, incremental parsing consumes exactly one legal frame or returns the specified error, never exposing padding or interleaving a continuation chain. |
| HPACK | P `hpack/bounds.rs` checks integer accumulation, slot bounds, table charge, eviction and insertion. T `h2_clients` probes integer boundaries. | From synchronized tables and fixed caps, every accepted block yields the specified fields and next table within bounds, including Huffman expansion; compression errors preclude continued use of divergent state. |
| HTTP/2 streams | P `streams/rules.rs` checks increasing claims, identity matching, debit and release arithmetic, not the live map. T `retired_frames_preserve_connection_state_without_delivery`. | Given validated frames, stream identity never aliases; GOAWAY, reset and end flags forbid late delivery while both windows account for every charged octet exactly once. |
| HTTP/2 memory | T `h2/acceptance.rs` checks output charges fall from 100 chunks to zero and an extra byte fails at 16 MiB. No composition proof for `Budget::reserve` and `Charge::drop`. | Given explicit page, scratch and server limits, every retained allocation in scope has one covering charge before publication; failed reservations, reset and drop release it exactly once. Distinguish logical bytes from allocator overhead. |
| HTTP/1.1 server | T `ritsu-http/tests/server.rs` pipelines at every split, drains unread bodies or closes and checks cancellation during writes. | Assuming framing and ordered transport, each admitted request has at most one final response in order; incomplete drain or uncertain output bars reuse and deadlines bound peer waits. |
| HTTP/1.1 client | T `tests/client.rs` checks stray bytes between requests, cancellation retirement and credential removal on cross-origin redirects. | Given correct origin parsing and transport identity, bind responses to one outstanding request, retire ambiguous exchanges and never forward credentials across origins or replay outside policy. |
| Pool | T same suite checks finished same-origin reuse, expiry and replacement; `pool::acquire` and drop are direct gaps. | Assuming the client certifies clean completion and the clock is monotonic, only one borrower gets a matching live connection; all exits conserve capacity and wake eligible waiters. |
| WebSocket | P `ritsu-ws/proofs/port.rs` checks exclusive take and restoration on cancelled partial writes. T `frame` checks masking across splits and control frames amid fragments. | Given a valid upgrade, fresh client masks, mutex and Drop, validate roles, lengths, UTF-8 and fragmentation under a message cap; cancellation neither duplicates a prefix nor permits data after close. |
| TLS | T `ritsu-tls/tests/cancellation.rs` drops operations at poll cuts: no accepted dropped write, no lost read, abandoned handshake closes. No transport proof here. | Trust rustls, provider, roots and identity configuration. Release only authenticated plaintext; preserve pending records exactly once across short I/O and cancellation, distinguishing truncation from clean close. |
| Process | P [projected methods](process-proof.md) disable signalling after reap, wait error or transfer; not the system call or `process::launch`. | Given exclusive reaping and zombie retention, signalling targets only the owned child; cancellation leaves exactly one reaping owner until disposition, assuming reaper service. |
| File I/O | P `ritsu/proofs/files.rs` checks buffer routing and count bounds; [ring](uring.md) checks submission cuts and completion status, not kernel access. | Given accurate terminal witnesses and syscall counts, cancellation never returns storage still accessible to the OS; serialize cursor advances by actual transfer and reclaim once after quiescence. |

### Loss, hangs and shutdown

| Part | What the evidence establishes today | Target and extra premises |
| --- | --- | --- |
| HTTP/2 driver | T `h2/tests.rs` exercises short I/O and stalled output; `acceptance.rs` checks consumption grants or stall cancellation. `seeded_driver_schedules` varies child turns, not exhaustively. | Assuming the agreed transport commit point and advancing deadlines, preserve the unsent suffix and order; every admitted operation reaches a valid receipt or explicit failure even on reset and shutdown. |
| HTTP/2 mailbox | M [Loom slot race](../crates/ritsu-check/tests/h2_mailbox.rs) accounts for one item as rejected, selected or discarded; excludes notification and JoinSet. | Under the mailbox lock and driver contract, close defeats late publication, success requires committed output, and no waiting child misses either receipt or closure. |
| Present core | P [worker induction](worker-induction.md) and [vacancy projection](vacancy-proof.md) connect admission and retirement; M [FIFO progress](temporal.md) needs service. Not every dispatch branch is linked. | Given pinning and queue synchronization, each task has one poll owner, each wake epoch a later poll or termination, and each result one consumer or disposer, including panic and shutdown. |
| New core | P `ritsu-core-proto/proofs/task_rights.rs` transfers exclusive cell access at word steps. M `task_loom` checks wake visibility and output; neither establishes fleet progress. | Given correct atomic visibility and thread parking, retain those task guarantees through migration and worker sleep; pending work forces service or terminal settlement and shutdown drains all rights. |
| Timers | P present `io/timer_steps` and [P0](p0.md) minimum and reset rules. M new `timers_loom` races fire and cancel and checks the outstanding count. | Given a monotonic advancing clock and due-queue service, no stale generation fires a replacement; each due live alarm wakes or is cancelled once, including reset races. |
| Network I/O | P registry lookup and retry steps; M `ritsu/loom/tests/readiness.rs` races refresh with detach. T native empty repolls, not kernel delivery. | Assuming descriptor lifetime, accurate readiness edges and syscall results, stale tokens cannot target reuse; each blocked operation retains a retry or wake path through migration, failure and close. |
| Channels and sync | P [P0 A](p0.md) FIFO transfer, semaphore grant and withdrawal, mutex restoration. M `native_sync` explores shared channel and waiter steps. | Given lock serialization and eventual release, sends transfer once or return ownership per API, permits are conserved and cancellation relays selected rights without stranding the next eligible waiter. |
| Blocking | P `ritsu/proofs/blocking.rs` checks admission, dispatch and reply settlement with supplied outcomes. M `elastic` races worker timeout with accepted work. | Given worker creation or reported refusal, eventual job return or unwind and condition-variable service, bounded queues settle each accepted job once; dropping a waiter never implies a running syscall stopped. |

## Next independent changes

Keep the active codec, streams, HPACK, HTTP/1.1 framing, WebSocket, TLS transport
and new-core shutdown work separate. Before splitting HTTP/2, agree on what
write acceptance, flush, receipt, failure and charge transfer mean. The write
contract is changing: do not prove the old receipt point by assumption.

1. **Security:** in `ritsu-http/src/h2`, give `mail.rs` to the budget owner
   (reserve, shrink, rollback and drop). In `ritsu-http/src`, split server
   (`server.rs`, `serve.rs`), client (`client.rs`, `url.rs`) and pool (`pool.rs`)
   around one clean-for-reuse predicate. Freeze shared body and transport APIs.
2. **Loss and hangs:** driver owns `h2/{mod,driver}.rs` (pending offset through
   flush); mailbox owns `h2/slot.rs` (publish through close). After budget lands,
   transfer `mail.rs` to mailbox for notification and cancellation composition.
   Replay short writes, reset before receipt and exhausted budget as controls.
3. **Core gaps in parallel:** use [direct entries](proof-gaps.txt) as review
   targets, not proof failures. Present `ritsu/src/runtime.rs`: connect `dispatch`,
   `free` and `close` to one reservation history. Separately bind `io/worker.rs`
   relocation to live registrations. New `ritsu-core-proto/src/marks.rs`: relate
   `try_park` to token delivery; `room.rs`: connect `try_take`, `refill` and
   dropped waiters. Leave `closing.rs` to shutdown. Defer metrics until then.

## HTTP/3: how much peer input should remain trusted?

Today **T** only: [loopback](http3-feasibility.md) verified 1 MiB each way,
FIN and GOAWAY on one stack. No loss, overload or interoperability claim.
The experimental target is one request per legal stream, bounded field and
body state and no orphan driver through refusal, reset or shutdown.

Compare peer-controlled state outside the proof first, then implementation
cost. Estimates are Rust source lines, not proof lines or measurements of
new code. The [locked inventory](http3-feasibility.md#dependency-cost-and-trust)
includes tests and comments. All choices trust UDP metadata, OS, rustls and
its provider; all must reserve driver capacity before admission and drain it.

| Option | Proof target | Remaining attack surface and approximate size |
| --- | --- | --- |
| A. Quinn, own HTTP/3 | Prove framing, control and request stream mapping, static QPACK, quotas and adapter against ordered QUIC streams. | Trust Quinn packet parsing, validation, migration, flow control and recovery (5,703 + 31,209 + 2,337 ≈ 39k lines including UDP). Budget 10–20k new lines using part to all of h3's 20,590 as a proxy without dynamic tables. |
| B. h3 plus Quinn | Prove only adapter admission, UDP readiness, timer reset and driver lifetime. | Also trust critical-stream rules, field decoding and buffering in h3 and h3-quinn (+20,590 + 709 ≈ 61k total). Roughly 0.5–1k new lines: several times the 227-line loopback fixture for refusal and shutdown. |
| C. Own QUIC on rustls | Add packet and stream state, anti-amplification, loss recovery, congestion and migration proofs to A. | Transport bugs become ours, including unauthenticated packet handling; still trust crypto and socket bindings. Roughly 47–57k new lines: replace Quinn and its core (~37k) plus A's HTTP layer, retaining UDP bindings. |

**Recommendation: A.** Keep dynamic capacity and blocked streams at zero.
This puts HTTP semantics under proof without making a transport rewrite the
price of an experiment. If bounded spawn cannot be guaranteed, defer HTTP/3.

## Gate for additions

Run `python3 scripts/tcb.py`, `python3 scripts/proof-coverage.py --check` and
`python3 scripts/test-proof-coverage.py`. In files attaching `verus_spec`,
column-zero free functions need their own contract even without a blank line.
The [coverage check](proof-coverage.md) separately flags new unconnected shared
steps and selected direct mutations. Neither lexical check proves contracts
strong enough or covers arbitrary methods, generated code or new sibling files.
Review those at integration and run the affected proofs; never accept a gap
merely by regenerating the baseline.
