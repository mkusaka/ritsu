# HTTP/1.1 client and pool obligations

The reuse gate is shared by direct sends and pool returns. A clean local
snapshot does not certify future socket silence. HTTP/1.1 has no response
identifier: binding also requires a peer that answers in order and sends
nothing unsolicited after the idle probe.

| Property | Production functions | Evidence and scope | Consequence of failure |
| --- | --- | --- | --- |
| One outstanding exchange; close admission before writing and through cancellation or head failure | `transact`, `next_head`, `leave` | Proved for every phase-event prefix; tested cancellation, timeouts, invalid requests; async ordering open | A prior response can answer a new request |
| No reuse before final persistent head, complete flushed upload, body end including trailers and empty input | `is_reusable`, `read`, `finish_request`, `ClientResponse::drop` | Proved gate; tested multiple framings and early responses; decoder and upload observations assumed | Unread bytes can cross borrowers |
| Exclude stale input, errors, upgrades and tunnels | `check_idle`, `observe`, `exchange`, `leave` | Proved admission from a confirmed observation and composed with the new-core attempt cut; wrapper propagation tested, generic stream contract assumed | Protocol bytes can enter the response parser |
| No Authorization, Cookie, Proxy-Authorization or original body across origins | `follow`, `Origin::same_as`, `port`, `forward`, `Headers::keep`, `compact` | Proved origin resolution from Location bytes, stable selection and no restoration across permitted hops; body decision proved separately. Async execution tested | Another server can read secrets |
| No unsafe repeat | `exchange`, `transact`, `follow` | Proved retry selection; tested unanswered idempotent retry; redirect policy separate | Duplicate side effects |
| One borrower, matching origin, live at checkout | `take`, `put`, `update`, `exchange` | Proved ownership transfer between indexed queues and the borrower set; tested reuse, expiry and replacement; concrete lookup, mutex, clock and connector assumed | Wrong-origin delivery or stale connection |
| Conserve permits, open slots and notify eligible waiters on every exit | `acquire`, `open`, `Opened::drop`, `ClientResponse::drop` | Proved paired bounds, account retention, [return, handoff and repoll decisions](#permit-delivery); Loom races release with registration and cancellation. Native atomics, implicit Drop and callback service assumed | Resource exhaustion or stranded waiters |
| Dot-free, idempotent target path and no CR, LF, NUL or space anywhere in target | `Url::parse`, `join`, `normal`, `dots`, `remove_dots` | Proved graphic input scan and conditional segment normal form; tested URL and reference examples; string operations assumed | Path confusion or malformed request line |

## Exchange state machine

[Production steps](../crates/ritsu-http/src/client_steps.rs) replace `open` and `used` with one phase. `Begin` leaves fresh or answered for waiting before upload. Only a persistent, framed final head can move waiting to answered. An error before that transition leaves waiting nonreusable; `Fail` closes, and closed is absorbing. Fresh or answered still requires a complete upload, no pending flush, a finished decoder and no buffered input. No extra I/O or allocation is involved.

The [Verus root](../crates/ritsu-http/proofs/client.rs) counts starts minus persistent answers for every prefix. Unless closed, that count is one in waiting and zero otherwise. `admission` checks both directions after a transition, even with a previous decoder reporting done. `prefix` calls the production steps, not a second transition function. [Controls](../scripts/http-client-proof.py) change the bodies, not their contracts. Run `python3 scripts/run-proofs.py crates/ritsu-http/proofs/*.rs scripts/http-client-proof.py`.

## Redirects and retries

The [pool root](../crates/ritsu-http/proofs/pool.rs) composes the two [production retry decisions](../crates/ritsu-http/src/pool_steps.rs) around an attempt. The result is exactly the original replay option for an unanswered idempotent attempt and absent otherwise. The redirect loop invariant says that after any origin change the body is replayable and empty for all remaining hops. It uses arbitrary methods, status codes and origin observations; a stream has no replay. A downgrade stops. `failure` selects the earlier write failure when present and requires both a close and no received bytes. `retry_body` consumes the prepared option even on refusal. `transport_retry` calls it twice: the second call cannot produce a body. A stream starts with no replay regardless of bytes accepted. The limit is one fresh attempt per hop, not a configurable transport count. `max_redirects` governs a different loop. Only the reused branch prepares a replay; the fresh branch calls `send` directly. That wiring is tested, not verified.

### Redirect fields

The [redirect proof](../crates/ritsu-http/proofs/redirects.rs) starts with well-formed packed response fields. [Headers::get](../crates/ritsu-http-proto/src/selection.rs) splits complete records in order. Each rejected name preserves the first matching value of the remaining sequence, with ASCII case folding. An empty value is still a match. [Resolution](../crates/ritsu-http/src/location.rs) is shared with `Url::parse` and `join`. A network reference inherits only the scheme. A relative reference has neither a leading `//` nor a colon before the first slash, query or fragment and inherits the entire origin. Otherwise a successful resolution requires HTTP or HTTPS and `://`. The authority ends at the first slash, query, fragment or end. The contract relates the stored host to that exact prefix, excluding the port. A final bracket belongs to the host; an absent or empty port defaults to 80 or 443, otherwise the digits specify a nonzero u16. This is a theorem about accepted references, not completeness of host validation.

The [production comparison](../crates/ritsu-http/src/origin_steps.rs) requires equal schemes, equal host bytes after folding ASCII A–Z and equal effective ports. IPv6 hex case is immaterial, but alternate spellings are not merged. `canonical` shows that on folded hosts this agrees with exact host bytes.

On a move the allowlist is six preference fields and three content fields. A rewrite to GET removes the latter, even without a move. `disjoint` rules out all case variants of the three credential names. Unknown names are not safe by default. [Ready](../crates/ritsu-http/src/follow.rs) owns the URL and fields together. `follow` starts once outside its loop. Dispatch consumes `Ready`; `exchange` spends a zero-byte `Ticket` to borrow the pair from `Sent`. The pooled and fresh success paths return `Issued` with the response. After the await, `locate` consumes both `Issued` and `Sent`. Only `Pending::advance` can turn that destination into another `Ready`. Target normalization returns a string, not a replacement origin. Stopping or cancelling drops the state. The types enforce the handoffs, not the polling or the choice to stop.

`hop` uses those production steps. `history` takes arbitrary well-formed response heads, targets and rewrite decisions. Each successful hop resolves the first Location and carries the supplied target through `advance`. `parts` returns the permit's exact target, origin and fields; `locate` returns that same base target for merging. Its ghost sequence connects each key to the preceding key and raw bytes. Every prefix containing a change is free of credentials and unknown fields, including a return to the first origin. No runtime history or nested future is needed. The [controls](../scripts/http-client-proof.py) include treating an absolute URL as relative, discarding the port, hiding a move from the callback and bypassing selection.

### From retain to compact

The [framing root](../crates/ritsu-http-proto/proofs/framing.rs) and redirect root check [Headers::keep](../crates/ritsu-http-proto/src/selection.rs), the entire byte pass called by `retain`. It sends exactly the complete prefix to `compact`, sets `end` to the resulting length and preserves sensitivity marks. For a total callback agreeing with a name predicate, the resulting fields are exactly its stable filter and again well formed. Thus the same contract applies on the return hop, with no discarded suffix in scope. Two `Headers::keep` controls in `scripts/http1-control.sh` reset the length or compact zero bytes.

Capturing `&mut keep` in another closure failed even with `move`: Verus does not support that capture. Instead the [compactor](../crates/ritsu-http-proto/src/compact.rs) owns either the byte callback or the `FnMut(&str)` callback. It calls the latter on the checked UTF-8 view of each name. Invalid UTF-8 would be dropped; stored token names are ASCII. `Pending::advance` proves agreement of its actual closure with `forward`, so the result is the stable filter of complete name/value pairs, including duplicates. This does not presume arbitrary stateful callbacks implement pure predicates. See the [standard library and adapter boundaries](tcb.md#http-redirects).

## Idle checkout

`insert` evicts exactly one oldest entry at the positive per-origin idle limit, then appends the result of the timestamp factory. `put` proves preservation of distinctness, opening key and nondecreasing timestamps given a distinct matching return no older than the tail. `take` preserves that invariant for any sampled time at least as new as the tail. Given exact ages, the first survivor has age strictly below the timeout, so the newest survivor does too. Equality expires, including at zero. The key is arbitrary and can include TLS identity; the proof does not infer it from a socket.

The [production loop](../crates/ritsu-http/src/idle_steps.rs) moves an expired prefix to deferred destruction. Its invariant conserves the concatenation of the removal list and the deque. The [checkout proof](../crates/ritsu-http/proofs/idle.rs) uses the closure contract: if an earlier entry is live, no later entry can be expired at the same sample. Given distinct entries, the returned newest entry is live at that sample and absent from the retained queue. Controls invert expiry and remove from the wrong end during eviction and checkout.

`isolated` indexes those deques by origin. Each connection identity has one immutable opening key, occurs at most once in its queue and is absent from the set of outstanding loans while queued. Starting with empty queues and loans, `take` proves that the returned identity was not on loan and that adding it to the loans preserves isolation. `put` requires a loan for that opening key, not an assumption of absence from the deque. It removes the loan and proves isolation after insertion and local eviction. `move_owner` covers every untouched key: an occurrence there would give the same identity two different opening keys. This checks the production deque operations given the selected queue, not `HashMap` selection, provenance of a fresh identity, delivery to a particular request or physical socket identity.

### One-poll input check

The missing link was between the source's actual attempt and the caller's interpretation of `Pending`. A cached miss without a wake satisfied the same old premise as an empty read. [`look`](../crates/ritsu-http/src/transport_steps.rs) now distinguishes an unwoken Pending backed by a fresh attempt from a self-waking or unconfirmed Pending. The classifier alone constructs `ConfirmedEmpty`; the client cannot name its constructor. The [production steps](../crates/ritsu-http/src/client_steps.rs) issue a non-copyable `Idle` permit only for an answered, reusable connection with that result and empty input after it. EOF, data, errors and Unknown all fail. The return gate checks upload, flush, decoder end and empty input before polling. Direct sends and the pool both call `check_idle`; the pool requires a permit, and `transact` consumes it and checks reuse again. Only fresh connections can start without one.

The environment may interrupt any number of polls. `checked` and `safety` of the [proof kit](proof-kit.md) then give that reuse needs a confirmed empty sample. The converse is proved too: a clean connection whose first look is empty is reused, so the rule does not hold by refusing everything. The proof projects a pending poll without a wake, made in `coop::look`, to that sample. This is a [trusted rule for streams](tcb.md#http-idle-probe), not a result. Controls take an interruption for silence, let the policy permit unknown and break the return gate, the observation and the permit check, each independently.

The [composed client](../crates/ritsu-http/proofs/idle_evidence.rs) starts with no evidence and calls the [checked new-core attempt loop](core-readiness-proof.md#fresh-read-evidence). It derives the proof kit's `Sample::ConfirmedEmpty` from that invocation's private receipt and no observed wake, not from `Pending`. It passes the same result and mark to the actual classifier and proves that Unknown cannot admit reuse. Its `foreign_pending` client admits no reuse on Pending without a fresh observation, even if Ritsu marked the surrounding call. `FromTokio` cannot supply a receipt: the adapter's extra wake covers only budget deferral, and cached readiness reproduced the gap in 20 of 20 main-branch replays. This predates the [adapter repair](tcb.md#http-idle-probe) now merged from main. The separate [`checkout` root](../crates/ritsu-http/proofs/client.rs) still checks the multi-poll policy from arbitrary results and the generic stream premise: a clean connection whose first look is empty is reused. Controls reject the cached shortcut, Interrupted as WouldBlock, Unknown admission, and claiming a mark at the caller that the source did not receive. A source check rejects bypassing `coop::look` in `probe`, and `idle_probe_forwards_the_mark_past_a_cached_miss` exercises the live `probe` and `fill` path.

The [generic stream rule](tcb.md#http-idle-probe) is still needed in Rust: `AsyncRead` erases the receipt and `probe` supplies the scope it installed, not typed evidence from an arbitrary stream. The composed root does not verify a complete `Future::poll` through HTTP, TLS or compat. Enforcing that boundary would require a probe-specific trait method or a new trait whose implementations return a receipt bound to this poll and stream, with `Unknown` for legacy implementations. Disabling reuse for those streams by default would change behavior; requiring new implementations would change the public API. Neither change is made.

In `bytes_sent_between_requests_never_answer_the_next_one`, after spending the entire budget an ordinary checkpoint returns Pending but the very first poll of a second send rejects waiting input. The pooled POST gets a fresh connection. `observe` returns the supplied owner unchanged with its decision. In Rust, `Checked` holds the exclusive connection borrow; the pool cannot rebind it or pass a separate connection to `attempt`. This excludes intervening pool reads but does not prove that the input poll came from that borrow.

## Authority bytes

After `valid_host`, `host_end` returns the last colon or the length if there is no colon or the authority ends in `]`. The suffix is absent, empty after `:`, or decimal. The first two use the scheme default. `explicit_port` checks the recurrence on every digit, including leading zeros. A prefix above 65535 cannot return to range; zero is refused. The accumulator never needs more than 655359. `omit_port` omits exactly the scheme default. No decoding of percent signs or removal of trailing dots is intended. The [adapter tests and assumptions](tcb.md#http-pool-adapters) cover parsing and formatting outside these steps.

## Request bytes

`Sent::parts` now returns the Host string with the permit's origin, target and fields. `Origin::authority` clones the host for the scheme default. Otherwise it copies the host, appends `:` and emits the decimal digits of the effective port, most significant first. Division by ten decreases the argument; a u16 needs at most five digits. The redirect proof checks the string, not the grammar of the stored host.

The [framing proof](http-framing.md#http1-obligations) starts at the byte slices. `append_bytes` checks the trimmed value before changing storage. Its contract preserves every earlier record, including duplicate names. `write_request` calls `write_head` without a Date callback. For a successful call its output is the old buffer, method, space, target, ` HTTP/1.1` and CRLF, the ordered records, connection and length lines and one final CRLF. A failed call preserves the old buffer. Packed validity alone is structural: line safety also needs token names, text values and valid method and target bytes.

[Upload histories](../crates/ritsu-http/proofs/upload_cursor.rs) use the [production queue](../crates/ritsu-http/src/upload_steps.rs). `start` puts the head first and coalesces at most 8192 body bytes. `front` and `offer` select the remaining suffix; `accept` advances by exactly the positive count or rejects an invalid count without movement. Removing a completed piece resets the offset. `write` appends the accepted prefix of the actual offer to the ghost wire. `history` iterates until the first piece ends, the counts run out or a count exceeds the remaining offer. At any cut the bytes up to the head length are exactly the corresponding head prefix. This does not demand completion after cancellation or an early answer.

**Smallest failed connections.** In Verus, `fn host(s:&String) -> (v:&[u8]) ensures v@ == vstd::utf8::encode_utf8(s@) { s.as_ref() }` stops at unsupported `String` `AsRef<[u8]>`. Even `fn value(v:impl AsRef<[u8]>) -> usize { v.as_ref().len() }` fails at the generic call in `Headers::append`. For the write future, `let mut p = std::pin::pin!(f); let _ = p.as_mut().poll(cx);` fails at the pin helper and `Pin::as_mut` before a dropped poll can be related to a byte count. The [tested adapter obligations](tcb.md#http-request-bytes) remain outside these proofs. In particular there is no single permit-to-socket or concrete parser round-trip theorem.

## URL normalization

The [production byte scan](../crates/ritsu-http/src/url_steps.rs) accepts exactly bytes 33 through 126, excluding CR, LF, NUL and space. The [stack proof](../crates/ritsu-http/proofs/url.rs) applies the production push/pop operation to arbitrary segment sequences. For any stable classification treating empty segments as ordinary, only ordinary segments remain, and a normal sequence is unchanged. Four controls exercise space admission, parent removal, the trailing slash and ordinary segments. This is not a proof of splitting and rejoining a URL string.

## Open capacity

The [production reservation](../crates/ritsu-http/src/capacity_steps.rs) increments before returning a fresh place. At the limit it returns a selected victim's place unchanged or tells the borrower to wait. The [adapter](../crates/ritsu-http/src/pool_open.rs) runs this step under the idle mutex, first for the origin and then, if needed, for the total. A same-origin victim transfers both places. A different victim retains its origin charge through destruction, then takes the provisional origin place. Failure to obtain a total place releases the provisional charge. No stream is destroyed in the critical section.

The [bound proof](../crates/ritsu-http/proofs/open_bound.rs) starts empty. At each step occupied leases plus idle entries plus detached places equal the count, at most the limit. Occupied leases are a subset of granted leases. Checkout and return move one place; expiry and eviction move places to the detached set. Replacement reuses one place, never two simultaneous streams. Release subtracts one owned place. A full counter with a spare lease but no idle victim implies a detached place. The borrower yields and retries within the acquisition deadline rather than waiting under the mutex. These partition results apply separately to each counter.

`pair` calls `reserve` and `complete` in production order. Start each account empty. Its ghost ledger assigns consecutive natural numbers to fresh guards and keeps the live serials. At every prefix the number live equals the counter and is at most the limit. A local transfer or refusal issues neither serial. A fresh total issues both; a global transfer or refund issues only the provisional origin serial. The latter is still live at the decision boundary. `retire` checks the production decrement given a live serial; removal leaves it below the next serial and no longer live. These are induction steps for arbitrary histories of serialized decisions and owned releases, not a proof that every destructor runs. The ledger tracks places, not semaphore grants. It does not justify inventing a victim, duplicating a guard, or starting a connector before destroying the victim. See [adapter obligations](tcb.md#http-pool-adapters).

`retain_account` checks the production keep decision: given the map reference and at least one further reference per live place, removal implies an empty ledger. `rebind` keeps the exact guard without a replacement. Otherwise it installs the provisional guard and returns the displaced guard for destruction. `transfer` feeds the displaced serial to `retire` on the old account. No other serial changes, even if the replacement is on that same account. On either counter, `retire` reaches zero exactly when removing the sole remaining serial. This is conditional on actual releases: a finished request can leave an idle entry indefinitely, and a retained response or a pending connector can keep a place. Neither eventual zero nor equality with a count of physical sockets holds unconditionally.

`python3 scripts/http-client-proof.py` checks thirteen capacity controls including leaving the increment for after unlock, bypassing the total, charging twice on local transfer, opening on refund and losing a global victim. `cargo +stable test --locked -p ritsu-check --test pool_capacity` runs the actual opening adapter and drops with Loom atomics, a one-queue map and two preemptions for concurrent opens. See the [counter assumptions](tcb.md#http-pool-adapters).

## Permit delivery

A release makes **one permit on its own line** usable. It does not promise a particular stream, admission on the other line or a completed request. A queued ticket and a free permit cannot coexist on the same line. A selected caller is no longer queued. It can still be asleep while its wake is in flight or while another permit is free.

The [delivery root](../crates/ritsu-http/proofs/pool_delivery.rs) imports the [semaphore history](../crates/ritsu/proofs/semaphore_history.rs) and the production idle and capacity steps. The proof cuts are serialized decisions, not a single lock spanning the pool:

1. `finish` starts with an occupied lease. `take_reusable` empties the response slot and offers only its exact clean item. With both cache limits positive, insertion keeps the charge and puts that item last, before global eviction. Otherwise the place is retired. A failed connector has a charge but no item. On either projection (origin or total), one fewer lease is occupied, counting removed streams as detached until destruction. The history then returns one held permit. The order of those calls in the destructor is an [adapter obligation](tcb.md#http-pool-adapters).
2. `handoff` uses `relinquish` and `dispatch`. With no registrations it adds one free permit and requests no wake. Otherwise it removes the lowest ticket, leaves zero free, keeps the ticket live and appends exactly its registered waker to the call log. Cancelling a selected ticket removes its live right and applies the same rule. Cancelling a still queued ticket only removes that registration. `cancel_in_flight` cancels after selection but before dispatch: even when the stale request runs last, its successor already has a grant and request, or the credit is free.
3. `redeem` turns the live selection into a held permit even at exhausted budget, without spending another free permit. A new arrival with budget can take a stored credit. `enter_total` consumes a selected origin grant and checks the next total decision: acquire, register only at zero free, or defer with no ticket when budget is exhausted and capacity is available. `retain_origin` rules out pruning while any such ticket or holder exists, given the reference lower bound.

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/pool_delivery.rs`, `python3 scripts/http-client-proof.py` and `bash scripts/sync-control.sh`. Controls break clean return, disabled limits, insertion, release, FIFO selection, handoff, cancellation transfer, budget, repoll and the wake request. The `pool_capacity` Loom test uses [the actual acquisition future and lease](../crates/ritsu-http/src/pool_open.rs), semaphore implementation and both counters. It races registration against the last release, origin cancellation against idle return and total cancellation against failure. With three origins, dropping a partial acquisition wakes its origin successor and lets a different origin take the total grant. The first successor may have to register again, this time for the total. These are bounded tests, not a proof of the two futures' cleanup paths.

## Cancellation cuts

See the [public operation inventory](protocol-cancellation.md#http11).
[`drop_at_refill`](../crates/ritsu-http/proofs/client_refill.rs) imports the
framing contracts and starts at any valid body cursor and calls the production `take`, `clean` and
`take_reusable`. `NeedInput` consumes exactly the reported framing prefix,
no payload, and leaves the decoder not done. Even with a flushed request and
empty buffer that decoder cannot pass the return gate. Reporting `NeedInput`
as zero delivered bytes fails the proof. The source link checks the retained
cursor and both refill calls; it does not infer the effect of a pending read
on the transport buffer. The pool's actual destructor is projected in
`checkout`. The body result does not prohibit reuse after the decoder has
actually reached the wire boundary, even if a collector discarded payload.

`cancel_total` in the [permit proof](../crates/ritsu-http/proofs/pool_delivery.rs)
returns the origin permit and independently checks the total line. No ticket
leaves the total line untouched; a queued ticket is just removed; a selected
ticket passes the grant forward or makes it free. Both ledgers stay balanced
and every selected successor is the exact one in its wake-request log. The
controls leave the total ticket live or skip the origin return. Source cuts
check the production `Lease` field expressions and the stream/charge move and
drop order. They do not prove generated partial initialization or cleanup.

[`client_cuts`](../crates/ritsu-http/tests/client_cuts.rs) drops at every
pending poll of fresh and reused GETs under a scripted connector and stream,
and reacquires with both limits at one. Its body fixtures retry a dropped
piece, resume a dropped `finish_request` during an early response's remaining
upload, and separately drop the response after every cut in collection. Until
the final trailer blank line the stream is destroyed, not cached. Once the
body ends, the same stream answers the next request. Existing Loom and
selected-waiter tests still check the two admission lines under contention.

## Open composition obligations

- **Response binding and cancellation.** The refill cut is conditional on a conforming read and the preserved borrow; it is not the generated future. Cancellation before writing need not retire a clean unused direct connection; a cancelled body read can resume. Remaining paths include upload source/flush suspension when a response is already complete, and accepted upgrades as ownership transfers rather than HTTP returns.
- **Stale input and protocol exits.** The minimal probe `let mut p = pin!(f); let _ = p.as_mut().poll(cx);` with `F: Future` and `cx: &mut Context<'_>` fails at `PinMacroHelper`, `pin_new_unchecked_in_helper` and `Pin::as_mut`. Even with the budget wrapper removed, `async fn probe<F: Future>(fill: F) -> Option<F::Output> { let mut f = pin!(fill); poll_fn(|cx| once(f.as_mut().poll(cx))).await }` also fails at `PollFn` and `poll_fn` (`once` as in the callback above). The generated future is outside the result proof. Prove that `unconstrained` installs and restores the budget around exactly one poll and that `fill` and its wrappers faithfully forward the marked read. Relate the stream returned on upgrade or tunnel acceptance to consumption of the HTTP owner.
- **Redirect delivery.** Connect the [tested boundaries](tcb.md#http-redirects) around the permits: response delivery, target merging, method and body observations and serialization. Connect the [request byte proofs](#request-bytes) through the public field adapter, validation and the polled transport. For the optional pool link, even `a == b` on `&Origin` did not establish `out == (a.scheme == b.scheme && a.port == b.port && a.host@ == b.host@)` in Verus. Derived equality, hashing and map lookup remain outside `canonical`.
- **No unsafe repeat.** A replayable body is not evidence of an idempotent method. `io::Error`, `ErrorKind` and `kind()` are unsupported in the close classifier. Give that boundary a tested error mapping and relate the received-byte flag and close classification to a single fresh retry on the same origin. `redirects_are_opt_in_and_shed_credentials_across_origins` explicitly expects a same-origin POST with bytes to follow 307. The unconditional no-repeat claim therefore needs an owner decision on opt-in redirects, not a stronger solver.
- **Pool ownership and freshness.** Even `map.get_mut(&key)` for a `HashMap<u64,u64>` is unsupported. The same applies to `now.duration_since(then).as_nanos()` on two `Instant`s. Connect the indexed invariant to the concrete key, global oldest removal, stream construction and the probe. Even `q.retain(|_,v| Arc::strong_count(v) > 1)` on `HashMap<u64,Arc<u64>>` fails at both calls. The clock claim is at the sample, not after an await. No probe guarantees a later write will succeed.
- **Capacity and wake.** Connect the [checked decision sequence](#permit-delivery) to actual guard ownership at every suspension and unlock. Origin and total permits span two awaits. `retain` and `Arc::strong_count` lack contracts; `Opened::drop` needs `opens_invariants none` but the standard `fetch_sub` contract permits opening invariants. `Waker::wake` has no delivery specification. For each semaphore separately, `Acquire` must either leave the queue, pass on a pending grant or produce one `OwnedPermit`. Before the second await, cancellation must also drop the first permit. After it, `Lease` must outlive opening, connection failure or response return. A returned idle entry retains its `Opened`, not a lease; expiry and last pool drop must release the count once. [Per-semaphore steps](record/primitives.md#semaphore-grant-histories) preserve FIFO grant history from registration and conserve charges. Generated drop paths, the association of each live right with its actual owner and arbitrary interleavings across both histories remain unchecked. Notification is not eventual scheduling.

  **Wake counterexample.** `a_close_is_not_a_permit_release` queues two borrowers at limit one. Dropping `Opened` takes the count to zero without waking either while the lease is held. Dropping the lease selects the first; cancelling it before repoll selects the second. Thus a wake per open-count decrement is false. Conversely, returning a reusable stream can free a permit without decrementing either count. A borrower delayed by detached destruction already holds both permits and yields rather than registering a count waiter.

  **Pending owners.** `exchange` has both permits but no new guard at the retry yield, both permits and an `Opened` during connect, and both permits and a `Pooled` during the idle check, reused attempt or fresh send. Failure or cancellation must destroy those owners, except that retry keeps the lease. Success moves them into the response. Dropping a body-read future alone leaves that response alive. `ClientResponse::drop` must return or destroy the stream before releasing the lease. These are obligations on generated cleanup, not consequences of the ledger proof.

  Minimal failed checks in `verus!`: for `struct Place<'a>(&'a AtomicUsize);` the `Drop` implementation `fn drop(&mut self) opens_invariants none no_unwind { self.0.fetch_sub(1, Ordering::Relaxed); }` fails with “callee may open invariants that caller cannot”. For `async fn acquire<P>(a: impl Future<Output=P>, b: impl Future<Output=P>) -> (P,P) { (a.await,b.await) }`, `let mut p = std::pin::pin!(acquire(a,b)); let _ = p.as_mut().poll(cx);` fails on the three pin operations above. Polling an already pinned borrow alone checks but does not destroy the owned future or show that a pending second await releases the first grant on cancellation. `fn deliver(w: std::task::Waker) { w.wake(); }` lacks a wake contract. The semaphore result stops at the request for the selected waker.
- **URL normal form.** The verifier rejects `str::Split`, `Peekable` and `eq_ignore_ascii_case` in the iterator stack and encoded-dot classifier. Connect the segment invariant to a byte-span contract for splitting and joining, prove the encoded-dot classification and query preservation, then compose graphic-byte validation with every parse and join exit.

Assume successful allocation, standard collection and string semantics, monotonic time, Rust ownership and destructor execution, correct connector identity, cancellation-safe stream operations and conforming user callbacks. Tests in `tests/client.rs` and `src/url.rs` sample executions, not all schedules or inputs. `pool::tests::cancellation_passes_on_both_stages_of_admission` observes a waiting task's waker after cancellation between the two permits and after release of the total permit. It cancels again before consuming the grant and checks immediate reacquisition.

## Production adapter links

`python3 scripts/http-links.py` puts production bodies, without their awaits,
into templates under `crates/ritsu-http/proofs/support/` and requires Verus to
refuse a wrong edit of each. Production code is unchanged, so its instructions
are too. Source cuts hold what a template cannot, such as a map lookup under a
lock. A cut compares text and proves nothing about what the text does.

**Checkout** (`link_checkout.rs`). A request is sent over a pooled connection
only after an idle check of that connection, and only if it was opened for the
origin of the request. A response returns its connection to the queue of that
origin, and only if `is_reusable` says so. A new connection is opened for the
same origin. One pool has one connector, so the TLS settings are not part of
the key. Whether the connector verifies the peer and keeps its settings is a
premise. A pending look through `FromTokio` that did not wake its task means
that nothing waited: a socket is asked with a non-blocking receive, a duplex
stream reads its buffer in every poll and any other stream wakes. The kernel's
`WouldBlock` and the duplex stream are premises. Ownership, which Rust
enforces, is what lends a connection at most once.

**Exchange** (`link_exchange.rs`). A send waits for its response head only
with a connection that is not reusable and that refuses a body read, so a
dropped send leaves it retired. A body is read only with the decoder that the
head of the present exchange announced. A failed read or collection closes the
connection, the rest of a request goes out only after its response was read,
and a probe that saw input, an end, an error or nothing certain closes it. The
final write of a blocked upload still finds a response that one interruption
hid. The parser, the stream and the request source are models; that an interim
response leaves the decoder alone is a source cut.
