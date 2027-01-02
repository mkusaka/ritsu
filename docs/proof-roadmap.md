# What must be proved for 1.0?

The codecs now have production proofs. The largest remaining risks are at the
calls between them: which origin gets a secret, which request owns a byte,
which account pays for it and who wakes after cancellation.

## Next independent changes

Ranked by potential harm, not known exploits. Each first step targets a gap
that the linked proof or test cannot close.

1. **Keep credentials on origin — [`follow`](http-client-proof.md).** The [permit history](http-client-proof.md#redirect-fields) connects Location bytes to the filtered request. Connect response lookup and request serialization to the same history.
2. **Keep responses with their borrower — [`check_idle`](http-client-proof.md).** The [permit](http-client-proof.md#one-poll-input-check) requires empty buffers and Pending from the `now` callback. Connect `fill` to that poll through `pin!`, `Pin::as_mut`, `poll_fn` and the tested budget scope.
3. **Stop shared memory exhaustion — [`Budget::reserve` and `Charge::drop`](http2-output-proof.md#budget-lifetime).** The per-address step preserves the cap and live sum. Connect each Relaxed RMW to that step and each implicit destructor call to its unique live slot. Neither the std atomic contracts nor scope exit currently supplies that link.
4. **Prevent false success after reset — [`Endpoint::send_piece`](http2-output-proof.md#terminal-command).** The checked guard transfers the same authority, and the first relock after close fails under the [same-mailbox await assumption](tcb.md#http2-driver-replay). [Driver histories](http2-output-proof.md#driver-row-reuse) check dispatch, retirement and teardown across row reuse. Connect the checked transfers to implicit guard and row destruction and async resumption.
5. **Prevent a lost network wake — [`Io::attempt`](core-readiness-proof.md).** [Quiet rows](core-readiness-proof.md#observed-empty) require a matching clear after a report. A full generation period defeats the unbounded claim. Establish snapshot lifetime and bind each clear to a genuine observation through promotion and successor registration.

**Shared wake boundary:** the [one-line request](tcb.md#waker-identity-is-not-a-call-receipt)
records one direct call per position for the new core. Carry that evidence
through `Later` collection and splitting. Relating clones to tasks and
[pool](http-client-proof.md) grants still needs a target contract, not a
persistent notification predicate. The [pinned release](https://github.com/verus-lang/verus/releases/tag/release/0.2026.12.27.fb52791)
has no notes; its [vstd source](https://github.com/verus-lang/verus/tree/fb5279106582f89d3b3124a4650f55c31780443c/source/vstd)
has no `Waker` specification.

## Evidence and target contracts

At `41644f91`, `python3 scripts/proof-coverage.py` found 257 shared bodies
with 280 macros or plain files; 223 of 232 proof roots reach production
source. These count links, not verified functions. **Proved** below means
Verus checked production bodies unless marked as a projection or model.
Loom explores bounded schedules. Tests sample executions.

The [trusted base](tcb.md) includes Rust, allocation, synchronization and
platform contracts. Progress needs terminating polls and callbacks, advancing
clocks and eventual worker, driver and wake service. A release proof must
cover cancellation, failure and shutdown, not just the successful transition.

### Security and isolation first

The [public cancellation inventory](protocol-cancellation.md) lists contracts,
proof cuts and remaining adapter gaps for HTTP/1.1, WebSocket and TLS. It does
not depend on which task core ships.

| Part | Proved | Tested, assumed or open |
| --- | --- | --- |
| [HTTP/1.1 framing](http-framing.md) | Raw field decisions and split-independent head, chunk, trailer and plain-body boundaries preserve the suffix. | Start-line callback assumed deterministic; response exceptions source checked. |
| [HTTP/2 codec](http2-frame-proof.md) | Arbitrary partitions preserve events, errors and suffix; frame legality and storage bounds checked. | Allocation assumed; stream policy is separate. |
| [HPACK](hpack-proof.md) | Block loops enforce caps, update the table, latch errors and round-trip ordered fields. | Concrete Huffman paths tested against Appendix B. |
| [HTTP/2 streams](http2-proof.md) | Distinct IDs, single dispatch, credit and queue sums through retirement. [DATA and request pages](http2-proof.md#request-body-cuts) preserve byte order at locked cuts. | Driver handoff, wake and Drop progress open. Unread streams can fill the shared window. |
| [HTTP/2 memory](http2-output-proof.md#budget-lifetime) | Reservation, rollback, shrink and page transfer balance per owner. | Grant and final debit proved; RMWs and Drop exercised under bounded Loom. |
| [HTTP/1.1 server](http-server-proof.md) | Linear loop permits order scan, dispatch, return and drain across request histories. End preserves the next scan suffix. Wait budgets checked. The [longest hold](overload.md#how-long-a-connection-keeps-its-seat) of a hostile client is proved for every limit and order of events. | Coroutine execution, actual timer installation, delivery and panic capture tested, not proved. |
| [HTTP/1.1 client](http-client-proof.md) | Exchange phases and an idle permit gate reuse; the retained decoder cannot be cached at a body refill cut. Origin, authority and single-use retry are checked. | Async adapters tested, including fresh/reused request cuts and incomplete trailer cleanup. |
| [Pool](http-client-proof.md) | Return and checkout preserve key, order and distinctness per deque. Exact sampled age must be below timeout. [Paired reservation and owned release](http-client-proof.md#open-capacity) preserve both ledger bounds, including provisional refunds and deferred eviction. | [Two-line cancellation](http-client-proof.md#cancellation-cuts) checks both grant ledgers and requested wakes at the cuts. Map, connector, clock, atomics, implicit cleanup and delivery remain outside the proof. |
| [WebSocket](websocket-proof.md) | Split decoding, masking, bounded pongs, first close and refusal codes, ordered writes, lease transfers, distinct terminal reports by I/O kind, shutdown and phase deadlines. | [Partial writes and flush](websocket-proof.md#suspension-boundaries) linked and replayed in both forms; implicit drop, native wake delivery and timer polling remain outside the proof. |
| [TLS](tls-proof.md) | Handshake decisions preserve the handle through publication. Poll loops check truncation, guarded record collection and the suspended slot's byte cursor under I/O contracts. | Preserve rustls identity behind the lock and link physical progress to the pinned transfer across cancellation. Identity configuration and record protection remain trusted. |
| [Process](process-proof.md) | Projected wait and signal paths disable signalling after reap, error or transfer. | Exclusive reaping and kernel PID semantics assumed. |
| [File I/O](files.md) | Dispatch gates and [ring](uring.md) tag claims bind completion to one slot; [recovery](blocking-proof.md) retains unresolved loans. | Late receipts tested; kernel quiescence assumed. |

### Loss, hangs and shutdown

| Part | Proved | Tested, assumed or open |
| --- | --- | --- |
| [HTTP/2 driver](http2-output-proof.md) | Dispatch survives row reuse; terminal success requires a local flush covering the issuing row's end. | Transport prefix, Arc identity, async call sites and implicit Drop assumed. |
| [HTTP/2 mailbox](http2-output-proof.md#terminal-command) | Locked FIFO, close and receipt steps preserve closure or coverage under one authority. | Loom covers one slot race, not relock or wake delivery. |
| [Present core](worker-induction.md) | Worker induction and [vacancy projections](vacancy-proof.md) cover admission, retry and close batches. | [FIFO progress](temporal.md) is conditional model evidence; full dispatch linkage open. |
| [New core](core-park-proof.md) | SC seat steps, locked FIFO debits, [receiver and restart decisions](core-scopes-proof.md) and [shutdown projections](shutdown-proof.md) checked. | Stock races tested; unbounded conservation, callback delivery and payload identity open. |
| [Timers](core-timers-proof.md) | Issued keys protect replacements before exhaustion; normal drain requests each due position once. SC wait windows give a target or an outstanding retry for every live key; the held role read is checked. | Native slot observations, retry discharge across driver calls, scheduling and physical expiry remain open. Loom races split scans, renewal and fire. |
| [Network I/O](core-readiness-proof.md) | SC reports, ticket rows, ordered scratch requests and deferred deque drain checked; keys separate before wrap. | Migration and [removal during delivery](core-readiness-proof.md#socket-removal-during-delivery) tested; source lifetime and observation provenance open. |
| [Channels and sync](p0.md) | [Semaphore histories](record/primitives.md#semaphore-grant-histories) conserve charges, order selections from registration and check detached requests. [FIFO payloads with overdue tickets, close requests, reply outcomes, Mutex handoffs and reader batches](record/primitives.md#channel-and-lock-histories) checked at serialized cuts. | [Linear loans](record/primitives.md#future-loans-at-the-lock-boundary) cover exclusive recovery at explicit cuts. Connect those cuts to pinned poll and terminal repoll. [Unlock, implicit Drop and panic containment](tcb.md#channel-and-lock-adapters) tested, not proved. |
| [Blocking](blocking-proof.md) | Conservation, refusal, drain, FIFO rank, worker or pending notice and distinct reply positions checked at serialized cuts. | [Worker-only gap](blocking-proof.md#between-unlock-and-notification); notice delivery, scheduling, sender identity, outcomes and unwind cleanup assumed. |

## HTTP/3: how much peer input should remain trusted?

Experimental, not a [release condition](plan.md). `unstable-h3` has production
proofs for [framing, critical streams and request order](http3-proof.md) and
[static QPACK](qpack-proof.md). [Loopback](http3-feasibility.md) is a test,
not a proof of transport binding, overload behavior or interoperability.

Prefer **option A**, our HTTP layer on Quinn, with dynamic capacity and blocked
streams at zero. It leaves QUIC transport trusted. Option B (h3 plus Quinn)
also trusts peer-facing HTTP state; option C (own QUIC) adds packet validation,
recovery and congestion control to our obligations. See the [inventory](http3-feasibility.md#dependency-cost-and-trust).
Transport awaits owner approval and bounded driver admission and drain.

## Gate for additions

Run `python3 scripts/tcb.py`, `python3 scripts/proof-coverage.py --check` and
`python3 scripts/test-proof-coverage.py`. Review [direct gaps](proof-gaps.txt)
and run affected proofs. [Coverage](proof-coverage.md) cannot establish contract
strength or detect every method, generated body or new sibling file.
