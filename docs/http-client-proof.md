# HTTP/1.1 client and pool obligations

The reuse gate is shared by direct sends and pool returns. A clean local
snapshot does not certify future socket silence. HTTP/1.1 has no response
identifier: binding also requires a peer that answers in order and sends
nothing unsolicited after the idle probe.

| Property | Production functions | Evidence and scope | Consequence of failure |
| --- | --- | --- | --- |
| One outstanding exchange; close admission before writing and through cancellation or head failure | `transact`, `next_head`, `leave` | Proved for every phase-event prefix; tested cancellation, timeouts, invalid requests; async ordering open | A prior response can answer a new request |
| No reuse before final persistent head, complete flushed upload, body end including trailers and empty input | `is_reusable`, `read`, `finish_request`, `ClientResponse::drop` | Proved gate; tested multiple framings and early responses; decoder and upload observations assumed | Unread bytes can cross borrowers |
| Exclude stale input, errors, upgrades and tunnels | `check_idle`, `is_stale`, `exchange`, `leave` | Proved the idle decision given an unconstrained read; tested budget exhaustion, stray bytes and closed idle sockets; transport and ownership assumed | Protocol bytes can enter the response parser |
| No Authorization, Cookie, Proxy-Authorization or original body across origins | `follow`, `Origin::same_as`, `port`, `forward`, `compact` | Proved parsed origin equality, stable selection and no restoration across hops; body decision proved separately. URL parsing and async wiring tested | Another server can read secrets |
| No unsafe repeat | `exchange`, `transact`, `follow` | Proved retry selection; tested unanswered idempotent retry; redirect policy separate | Duplicate side effects |
| One borrower, matching origin, live at checkout | `take`, `put`, `update`, `exchange` | Proved checkout from a distinct age-ordered deque; tested reuse, expiry and replacement; origin map, mutex, clock and connector assumed | Wrong-origin delivery or stale connection |
| Conserve permits, open slots and notify eligible waiters on every exit | `acquire`, `open`, `Opened::drop`, `ClientResponse::drop` | Tested: queued requests, cancellation, timeouts and failures; semaphore and Drop assumed | Resource exhaustion or stranded waiters |
| Dot-free, idempotent target path and no CR, LF, NUL or space anywhere in target | `Url::parse`, `join`, `normal`, `dots`, `remove_dots` | Proved graphic input scan and conditional segment normal form; tested URL and reference examples; string operations assumed | Path confusion or malformed request line |

## Exchange state machine

[Production steps](../crates/ritsu-http/src/client_steps.rs) replace `open` and `used` with one phase. `Begin` leaves fresh or answered for waiting before upload. Only a persistent, framed final head can move waiting to answered. An error before that transition leaves waiting nonreusable; `Fail` closes, and closed is absorbing. Fresh or answered still requires a complete upload, no pending flush, a finished decoder and no buffered input. No extra I/O or allocation is involved.

The [Verus root](../crates/ritsu-http/proofs/client.rs) counts starts minus persistent answers for every prefix. Unless closed, that count is one in waiting and zero otherwise. `admission` checks both directions after a transition, even with a previous decoder reporting done. `prefix` calls the production steps, not a second transition function. [Controls](../scripts/http-client-proof.py) change the bodies, not their contracts. Run `python3 scripts/run-proofs.py crates/ritsu-http/proofs/*.rs scripts/http-client-proof.py`.

## Redirects and retries

The [pool root](../crates/ritsu-http/proofs/pool.rs) composes the two [production retry decisions](../crates/ritsu-http/src/pool_steps.rs) around an attempt. The result is exactly the original replay option for an unanswered idempotent attempt and absent otherwise. The redirect loop invariant says that after any origin change the body is replayable and empty for all remaining hops. It uses arbitrary methods, status codes and origin observations; a stream has no replay. A downgrade stops. The six pool controls include bypassing each retry gate and forwarding a body on a move.

### Redirect fields

The [redirect proof](../crates/ritsu-http/proofs/redirects.rs) calls the [production comparison and policy](../crates/ritsu-http/src/origin_steps.rs). `origins` takes parsed schemes, host strings and optional ports. Equality is exactly equal schemes, equal host bytes after folding ASCII A–Z and equal effective ports (80 or 443 when omitted). Brackets and colons are ordinary bytes: IPv6 hex case is immaterial, but alternate spellings of an address are not merged. `canonical` shows that for already folded hosts this agrees with exact host bytes.

On a move the allowlist is six preference fields and three content fields. A rewrite to GET removes the latter, even without a move. `disjoint` rules out all case variants of the three credential names. Unknown names are not safe by default. The [production compactor](../crates/ritsu-http-proto/src/compact.rs) maintains the retained prefix followed by the selection of the unread suffix. `hop` proves the resulting list is the stable filter of name/value pairs, including repeats, not just a subset. `history` passes that same vector through arbitrary origin pairs and rewrite decisions. Every prefix containing a change is credential-free, including a return to the first origin. Both loops decrease by unread input. The [controls](../scripts/http-client-proof.py) include skipping a move, losing duplicates and leaving discarded bytes for a later hop.

## Idle checkout

The [production loop](../crates/ritsu-http/src/idle_steps.rs) moves an expired prefix to deferred destruction. Its invariant conserves the concatenation of the removal list and the deque. The [checkout proof](../crates/ritsu-http/proofs/idle.rs) uses the closure contract: if an earlier entry is live, no later entry can be expired at the same sample. Given distinct entries, the returned newest entry is live at that sample and absent from the retained queue. This is per deque, before probing the stream, not a proof of global ownership or permit counts. Controls invert expiry and remove from the wrong end during eviction and checkout.

### One-poll input check

For a used connection, `checkout` in the [client root](../crates/ritsu-http/proofs/client.rs) composes `clean`, `stale` and `advance` for an otherwise valid request. Incomplete exchanges cannot start. Given a clean return, the [production decision](../crates/ritsu-http/src/client_steps.rs) accepts exactly `None` with an empty buffer after the poll. `Some(Ok(n))` for any count including zero, `Some(Err(_))` and buffered input all fail. Direct sends retire the connection on failure; the pool skips it. Five controls change these observations independently. This checks the decisions, not the async call sequence.

`None` has meaning only at the [unconstrained poll boundary](tcb.md#http-idle-probe). In `bytes_sent_between_requests_never_answer_the_next_one`, after spending the entire budget an ordinary checkpoint returns Pending but the very first poll of a second send rejects waiting input. The pooled POST gets a fresh connection. No extra poll, future or allocation is needed.

## URL normalization

The [production byte scan](../crates/ritsu-http/src/url_steps.rs) accepts exactly bytes 33 through 126, excluding CR, LF, NUL and space. The [stack proof](../crates/ritsu-http/proofs/url.rs) applies the production push/pop operation to arbitrary segment sequences. For any stable classification treating empty segments as ordinary, only ordinary segments remain, and a normal sequence is unchanged. Four controls exercise space admission, parent removal, the trailing slash and ordinary segments. This is not a proof of splitting and rejoining a URL string.

## Open composition obligations

- **Response binding and cancellation.** A return contract on an async function does not cover a poll followed by drop. A cancellation proof attempt stopped at unsupported `pin!` and `Pin::as_mut` in the poll harness. Connect each suspension and drop to a checked exchange step, with a byte consumption contract for the [framing decoder](http-framing.md), including trailer termination, and a completion contract for `Upload` and `Transport`. Track accepted upgrades as ownership transfers, not HTTP returns. Cancellation before writing need not retire a clean idle connection; a cancelled body read can resume, not skip the body.
- **Stale input and protocol exits.** The one-poll `now` path uses `pin!`, `Pin::as_mut` and `poll_fn`, for which the pinned library lacks the needed specifications. Prove that `unconstrained` installs and restores the budget around exactly one poll and that `fill` reports a pending read faithfully. Relate the stream returned on upgrade or tunnel acceptance to consumption of the HTTP owner.
- **Redirect wiring.** Connect raw authority parsing, `Url::join`, the `Headers::retain` text adapter and the async loop to the two history proofs. The [boundary tests](tcb.md#http-redirects) exercise those calls. For the optional pool link, even `a == b` on `&Origin` did not establish `out == (a.scheme == b.scheme && a.port == b.port && a.host@ == b.host@)` in Verus. Derived equality, hashing and map lookup remain outside `canonical`.
- **No unsafe repeat.** A replayable body is not evidence of an idempotent method. `io::Error`, `ErrorKind` and `kind()` are unsupported in the close classifier. Give that boundary a tested error mapping and relate the received-byte flag and close classification to a single fresh retry on the same origin. `redirects_are_opt_in_and_shed_credentials_across_origins` explicitly expects a same-origin POST with bytes to follow 307. The unconditional no-repeat claim therefore needs an owner decision on opt-in redirects, not a stronger solver.
- **Pool ownership and freshness.** Verus lacks specifications for `HashMap::get_mut`, `Instant` and `duration_since` in the checkout path. Lift deque distinctness to stream identities across the origin map, connect age order to the sampled clock and require the nonblocking probe before use. No probe guarantees a later write will succeed.
- **Capacity and wake.** Origin and total permits span two awaits. `retain` and `Arc::strong_count` lack contracts; `Opened::drop` needs `opens_invariants none` but the standard `fetch_sub` contract permits opening invariants. `Waker::wake` has no delivery specification. Attach a linear permit to each partial acquisition and a separate token to `Opened`, then check cancellation, transfer and release against a semaphore wake contract. Notification is not eventual scheduling.
- **URL normal form.** The verifier rejects `str::Split`, `Peekable` and `eq_ignore_ascii_case` in the iterator stack and encoded-dot classifier. Connect the segment invariant to a byte-span contract for splitting and joining, prove the encoded-dot classification and query preservation, then compose graphic-byte validation with every parse and join exit.

Assume successful allocation, standard collection and string semantics, monotonic time, Rust ownership and destructor execution, correct connector identity, cancellation-safe stream operations and conforming user callbacks. Tests in `tests/client.rs` and `src/url.rs` sample executions, not all schedules or inputs. `pool::tests::cancellation_passes_on_both_stages_of_admission` observes a waiting task's waker after cancellation between the two permits and after release of the total permit. It cancels again before consuming the grant and checks immediate reacquisition.
