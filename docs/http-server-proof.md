# HTTP/1.1 server connection obligations

| Property | Production path | Before this work | If wrong |
| --- | --- | --- | --- |
| Reuse only after a complete flushed response and bounded drain through trailers | `Core::conclude`, `drain`, `Transport::send`, `resume` | Decoder steps proved separately; pipeline and short writes tested | Payload becomes another request or responses run together |
| One final response per admitted request, in order | `run_staged`, `prepare`, `begin`, `write`, `finish` | Split pipeline and handler misuse tested | Responses can be attributed to the wrong request |
| No interim after final, no payload for HEAD, 204 or 304, no HTTP return from a switch or CONNECT | `read`, `begin`, `switch`, `upgrade`, `run_staged` | Wire and upgrade tests | Protocol data can cross a message boundary |
| Stop after cancellation, panic, shutdown or failed output | `guarded`, `Desk::collect`, `send`, `may_continue`, `conclude` | Tested; stream cancellation and destruction assumed | Further service on a failed connection |
| Bound head, delivered body and buffered pipeline at each step | `next_head`, `check_limit`, `take_body`, `fill`, `consume` | Scanner proved separately; sizes tested | Unbounded retention or excess delivery |
| Bound every peer wait; retire for age or count only between requests | `next_head`, `body_limit`, `write_once`, `close`, `may_continue` | Timeout and age tests; clock and polling assumed; no count setting | A stalled peer occupies a slot or a response is cut short |

Verus checks the synchronous decisions and induction over calls, not the
compiled future. Poll, unwind, stream and clock behavior still need separate
contracts. `duplex::receive` and `body::Body` drive **client** uploads; server
reads and writes alternate through `Exchange` on the shared transport.

## Across requests

`run_staged` starts with one `Head` permit outside its loop. The
[production transitions](../crates/ritsu-http/src/server_wait.rs) spend it
on a scan. A skipped empty line can return it without admission.
Only a parsed head can be dispatched. Only a successful handler
that returned the core can supply `Clean`. Refusal, handler failure and
transfer cannot supply it. A complete flushed persistent response with
that permit can enter `Drain`. After admission, only drain through End
without observed shutdown gives back `Head`. The permits have private fields, no `Copy` or
`Clone` and zero payload bytes. The async code passes them by value; it
stores no list of prior requests.

Layout check, not a timing: on stable 1.101.0 arm64 macOS, compare the
size of `ServerConnection::new(stream, ServerConfig::default()).run_staged(&handler)`
for a `TcpStream` and the text handler in `perf/baseline/src/bin/counts.rs`.
Use `size_of::<F>()` with `F` inferred as the closure return type, no
optimization, the same dependencies and no HTTP features. It was 1520
bytes at `7e49c22c`, 1536 passing a separate success flag to settlement,
and 1504 consuming the optional error in `complete` before awaiting
conclusion. That sample does not replace the CI allocation and idle limits.

[The connection client](../crates/ritsu-http/proofs/http_server.rs) runs the
[production decisions](../crates/ritsu-http/src/server_steps.rs) over an
arbitrary slice of calls. Before each new admission the count of accepted
final heads equals admissions. During handling it trails by one exactly
until a valid, successfully encoded head. An invalid attempt can be retried.
Interim permission is consumed once, never after a final. HEAD, 204 and
304 suppress both data and chunk termination. Fixed writes conserve the
advertised length. A successful switch requires an offer and body end;
CONNECT and unsupported expectations do not reach the handler.

A failed write stays broken even if later handler calls succeed. Only clean,
persistent, completed and flushed exchanges enter drain. Its invariant is
`discarded + left = max_drain_bytes`; only End permits another admission.
Zero progress is not End. The split test `drain_at_the_limit_waits_for_the_last_trailer_at_every_split`
checks the adapter with both a complete and a missing final blank line.
[Controls](../scripts/http-server-proof.py) run in `library-proofs`.

The proof cursor holds the actual permits across arbitrary call prefixes.
It counts accepted final heads, not eventual responses: a failed or
cancelled last request may have none. The caller must start once and use
the same core, observations and decoder throughout. Verus does not check
`run_staged`'s generated future. The proof compares offered and accepted
send prefixes, not bytes observed by the peer.
The encoder, stream and decoder must report their outcomes truthfully;
a failed encoding leaves the state unchanged. In-memory completion is the
single successful write of the declared payload followed by finish. A
connection drop, failed drain or transfer of ownership ends the prefix.
A refused request or failed handler may get one fallback response via the
same gate with persistence disabled.

`handoff` checks the real `Slot` operations before, during and after one
settlement. No number of earlier checks takes a core. A later check cannot
take the same one again. `Taken` and `Returned` stay distinct. This assumes
one settlement per loan, an unpoisoned lock and execution of `Exchange`'s
destructor on ordinary return. Notification delivery and application tasks
that retain an exchange are not covered.

`failure` maps a caught panic or error to failure independently of when
settlement happened. The connection trace requires a successful handler
outcome before drain, and runs `finish` on clean return. Dropping an
exchange is not itself a failure: a short fixed response cannot finish,
but a streamed chunk can be followed by an automatic terminal chunk and
then another request. A cancelled output *operation* is different: the
transport is broken, so explicit or automatic finish fails even if the
full fixed length was debited before the short write suspended. `exchange_drop_requires_a_clean_finish_before_another_handler`
checks both and a panic after settlement. The stronger rule that every
such drop retires the connection would change this behavior.

## Dropping a suspended connection

The table groups awaits with the same owner. A wrapper such as `run`,
`read_to_end` or `respond` suspends only at its inner operation. A cut is a
return of Pending, not a point between synchronous instructions. The
proof checks the decisions on either side, **not** that Rust stores and
then destroys precisely these locals.

| Pending operation | State and gate on resumption | Wait |
| --- | --- | --- |
| `next_head`: first fill vs shutdown | `Head` borrowed. `arrival` distinguishes positive input, EOF/error and a lost race. A lost race gets a last look, repeated in the next turn while it is interrupted, at most 256 times. | Idle; none for the last look |
| Scan, including every header refill | `Scanning` cannot dispatch. A successful scan returns `Parsed` with the head or `Head` after a skipped line. Errors and expiry return neither. | One header timeout |
| `guarded` handler; `collect` waiting for settlement | `Handler` and the monitor request guard stay with the loop. No `Clean` on panic, error or transfer. An external borrower may still hold the core. | No handler or settlement timer |
| Interim `resume`, body `read_body` and refills | Permission already consumed; a cancelled inner read can resume unsent bytes. `charge` adds elapsed body time on stopwatch drop. | Paced write and flush, then piece capped by total and rate |
| `start`, raw or chunk writes, response, switch, explicit or automatic finish | `begin_send` sets poison before the first checkpoint. Short writes, interruption retries, checkpoints and flush cannot clear it; only successful `end_send` can. A switch transfers only after output. | Progress remainder capped by rate; flush has its own paced wait. Cooperative checkpoints have no peer timer. |
| `conclude` after head failure, refusal, handler failure or success | `ending` disables persistence before fallback and permits it only without a final. Only clean started output may auto-finish. The same send gates apply. | As above |
| Drain including refill | `Drain` and remaining debit, no `Head`. `drained` preserves errors and maps expiry to false. Only End without shutdown can resume. | One drain timeout |
| `close_idle` or final `close`, half-close and `discard_input` refills | Terminal, no admission. `discard_after_close` uses half-close, unread input and close delimitation. | Write timeout, then drain timeout; `linger` subtracts idle time, zero without a prior answer |

The [public operation inventory](protocol-cancellation.md#http11) separates
dropping an operation on a borrowed exchange from dropping the connection.
The [poll driver](../crates/ritsu-http/tests/server_cuts.rs) replays fresh
connections through each poll count from zero to Ready. It checks status
prefixes, the request counter, stream release and unchanged output on drop,
including a split head, Continue, automatic finish, large writes, a trailer
split before the next request, incomplete drain, panic, refusals and switch.
A separate pending collection retains the exchange until after loop drop.
`cancelling_a_read_does_not_refund_elapsed_body_time` cancels at two seconds
and observes expiry at five, not seven, on the test clock. These are tests,
not exhaustive schedules. Inner-operation cancellation can leave a live
exchange; dropping the entire loop has no continuation. Cancelling a body
read does not reset its elapsed debit. There is no shared byte reservation
in this loop: the remaining drain budget is local and the admission permits
are zero-sized. Monitor decrement, stream destruction and timer removal
remain [drop assumptions](tcb.md#http-server-waits-and-return).

## From bytes to End

[The framing root](../crates/ritsu-http-proto/proofs/framing.rs) also loads
[the transport's body operations](../crates/ritsu-http/src/server_input.rs).
`BodyDecoder::consumed` relates the actual before and after cursors to an
exact wire prefix and a payload length. For chunks this is the byte fold
including the last trailer blank line, not just a predicate on the final
state. Its wire debit equals the prefix length, so a fold that stops early
cannot justify consuming a following head. `join_prefix` composes any two
successful reads or drains. `take` copies the indicated payload and advances
exactly that cursor. `drain_buffer` checks the loop up to the next refill,
including each debit and the distinction between exhausted input and End.
`drain_history` composes arbitrary buffers starting at any well-formed body
cursor. Success gives the exact cut in the last buffer, End and total
payload discarded equal to the initial budget minus the final balance.
The [direct-body trial](h1-direct-body.md) verifies the offer against the
contiguous payload of a fixed-length body or one admitted chunk. The linked
transport must finish its buffered cut before lending that slice, and it
commits each returned prefix through the existing decoder before awaiting
again. A one-byte overread mutation fails the offer's upper-bound proof.

This assumes refill supplies the next bytes in order, without loss on
cancellation. A decoder or drain error does not certify a boundary.

`read_then_drain` passes the cursor and the rest of the same buffer from
arbitrarily many reads to the drain, then composes further refills. A
successful positive read never takes total delivery over the current
limit, even when the handler changes it. The charge includes already
consumed bytes, not just an announced remainder. The rate counters
saturate. An unlimited request has no delivery bound. A rejected call can
have written into the destination; the limit is on successful delivery,
not on bytes examined before rejection. Discard has its own budget.
On End in the current buffer or a later refill, the proof now calls the
transport's `buffered` and offers the result to the next `Head::feed`.
The prefix charged through End concatenated with that suffix recovers
the last buffer exactly. An empty suffix supplies no bytes; `head_history`
checks the refill case separately. The caller must retain that buffer and
cursor unchanged between drain and scan.

## Transport prefixes

`head_history` feeds the [scanner](http-framing.md) from an arbitrary
pipeline offset, debits its exact count and uses the real refill step.
Every partial scan consumes its buffer; the head debit stays within the
configured limit. A complete head leaves precisely the offered suffix.
The head and body constructors now establish their initial invariants.
Assume a deterministic start-line callback and a conforming `read_append`: append at most the offered 8,192 bytes to the
cleared vector. This bounds live input, not spare capacity.

`output` checks the [write cursor](../crates/ritsu-http/src/transport_steps.rs)
for every sequence of short writes, starting even after part of a pending
interim. The accepted prefix equals the prefix of the concatenated slices.
A stopped send denies another send and return to parsing. On completion
the head has been cleared and the transport still needs the successful
flush path to release admission. The stream must report the actual prefix
and the async caller must pass the actual `resume` result to `end_send`.
That step releases poison only on success. `respond`, `write` and `finish`
all obtain their body framing through `body_output`, which refuses a poisoned
transport before any body action, including a discard. Source checks pin the
buffered and streamed paths to the gate. The projected `finish` returns an
error without modifying a poisoned core, even when the fixed length is zero.
Removing the shared guard or bypassing it in `finish` fails verification.
The fixed-body regression sends two of four bytes, drops the write and
checks explicit and automatic finish. The HEAD regression cancels after two
response-head bytes and checks that even a discarded write reports the error.
`connection` carries the poison gate through
all sends: at every admission the concatenation of their receipts equals
the concatenation offered, including any previously sent interim prefix
once per send. This assumes the adapter supplies one send record for each
send in order, with the actual encoded bytes. The proof does not derive
these records from the handler calls. The wire
test `head_and_body_leave_in_one_call_and_survive_every_partial_write`
checks call counts on both copying paths and across vectored writes.

## Wait and shutdown boundaries

[Wait selection](../crates/ritsu-http/src/server_wait.rs) borrows `Head`
for idle and consumes it for the header scan. `connection` checks these
budgets, the write budget at send and the drain budget on entry to drain.
A buffered head skips the idle timer.

`SplitBlank` checks the transition back to `Head` without changing admission
or response counts. With no head, `refill` keeps a partial scan under the
same deadline. Once the parser reports no partial input either, `scanned`
returns the idle permit. The adapter must supply those observations and
stop refilling at that cut. The `split_empty_line` tests in `age` use a
virtual clock: CR, one second, LF, then twenty seconds idle used to give
408 instead of a second 200. They also check shutdown at two seconds,
400 for CR followed directly by a request, and the ten-second header
limit for a stalled CR or a partial request in the LF read.

For body reads the result is the largest nonnegative wait allowed by the
piece limit and the remaining total and rate credit, zero when exhausted.
`deadline` checks any monotone pair of samples: charging their difference
cannot increase the same budget, and reaching total or rate leaves zero.
See the [duration assumptions](tcb.md#http-server-waits-and-return).

`next_head` races idle fill against shutdown, then times the whole scan.
`read_body` times all framing steps until payload or End. The total and rate
budgets exclude the handler's own time. A write has one timer across
interruptions until positive progress. Interim output, including a resumed
permission, must flush before waiting for the body. The flush loop, drain,
write close and final discard each have a timeout. Tests exercise these
paths; the proof does not establish timer registration. The operation wins
if ready at expiry. A nonreturning poll cannot be interrupted, and durations
outside the clock's range need not expire. `ready_pipeline_wins_even_with_no_wait_budget`
gets two successful responses with all four waits set to zero. Thus a
clock sample alone does not imply close or 408. After a reported body
timeout, `reject` stores the supplied fallback (408 here) and denies reuse;
the handler may still answer. A head timeout takes the terminal refusal
path. `scanned` propagates the supplied expiry error; its translation into a
status and the body error adapter are tested, not proved.

The age sample at response start can deny persistence but never cuts a
response short. It is not an idle timer. There is no request-count limit
in `ServerConfig`. The return gate also samples shutdown after drain. A
shutdown observed there prevents another admission even for a streamed
response. In contrast, shutdown during an idle wait deliberately permits
one already-arrived request, found by a last look that does not wait. That look
does not establish a physical arrival time relative to cancellation. Idle
expiry, unlike shutdown, ends the wait without a separate last look; a read
that completes in the expiry poll can still win the timer race.

`last_look` runs the production decisions over any sequence of answers. The
first poll that was not interrupted decides, so a request that arrived before
it is answered. The server closes on a confirmed empty stream, EOF or an error.
**Closing after 256 interruptions is a bound, not evidence of silence.** That
the adapter stops at this poll and at this count is not proved. The proof uses
the [rule for a pending read](tcb.md#http-idle-probe) as the client does.

### Longest hold

[hold.rs](../crates/ritsu-http/proofs/support/hold.rs) runs the production decisions
over any sequence of events and proves that a connection ends within the
[bound B](overload.md#how-long-a-connection-keeps-its-seat) after its setup, for all
limits, body and response sizes. Each step keeps `hold`, the longest time still to
come, plus the time that passed at or below its old value. A limit that passes also
leaves fewer waits. Every timeout comes from one `match` over `Wait` in production,
and the proof matches the same enum without a wildcard, so a new kind of wait does not
compile without its share of B.

Trusted: `Load` and `World` in that file, which are a monotone allowance of the rate
(production computes it with `f64`), a limited time of the handler, a clock whose
steps never pass a limit without a turn of the task, and an adapter that charges every
wait to the right budget. The [replay](system-models.md) tests the adapter: its times
match the model to the tick, and it fails if a byte clears the blocked time.

The remaining proof boundary includes the concrete request-line, Host,
Expect and Upgrade adapters, response serialization around the verified
[wire operations](http-framing.md), allocation and standard collections,
stream prefix and flush reports, and the ordering of calls across poll,
panic and drop. Minimal Verus probes: `async fn drive() { async {}.await; }`
rejects the coroutine type, `std::panic::catch_unwind(|| ())` the closure's
`UnwindSafe` bound, and `a.saturating_sub(b)` on `std::time::Duration`
the unsupported method. A proof across these cuts needs coroutine state
and cancellation semantics, unwind and destructor contracts and a clock
model for polling. No end-to-end service or liveness proof is claimed.

Recheck the server decisions, scanner composition and negative controls:

```sh
python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/http_server.rs crates/ritsu-http-proto/proofs/framing.rs scripts/http-server-proof.py
cargo +stable test --locked -p ritsu-http --test server --test server_cuts --test close --test upgrade --test duplex
cargo +stable test --locked -p ritsu-http --features test-clock --test age --test recovery
```

## Production adapter links

**Keep-alive** (`link_server.rs` of `python3 scripts/http-links.py`). Each
head starts a new body decoder and fresh byte, time and length allowances. The
connection awaits another head only after a complete response, with nothing
unsent or broken, and after the request body was consumed to its end. A body
whose allowance is spent is read no further from the transport and still yields
buffered data, and a failed read closes the connection. The decoder and the
response writes are models with the contracts of their own proofs.

Source cuts, which compare text only: both counters are reset in one place, the
drain consumes the connection's own input, the seat of `max_connections` owns
its permit and is destroyed with its task, a failed accept drops the permit, and
a dropped HTTP/2 charge refunds the counters that it charged. That these return
exactly once rests on Rust ownership and destructors.
