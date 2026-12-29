# HTTP/1.1 server connection obligations

| Property | Production path | Before this work | If wrong |
| --- | --- | --- | --- |
| Reuse only after a complete flushed response and bounded drain through trailers | `Core::conclude`, `drain`, `Transport::send`, `resume` | Decoder steps proved separately; pipeline and short writes tested | Payload becomes another request or responses run together |
| One final response per admitted request, in order | `run_staged`, `prepare`, `begin`, `write`, `finish` | Split pipeline and handler misuse tested | Responses can be attributed to the wrong request |
| No interim after final, no payload for HEAD, 204 or 304, no HTTP return from a switch or CONNECT | `read`, `begin`, `switch`, `upgrade`, `run_staged` | Wire and upgrade tests | Protocol data can cross a message boundary |
| Stop after cancellation, panic, shutdown or failed output | `guarded`, `Desk::collect`, `send`, `may_continue`, `conclude` | Tested; stream cancellation and destruction assumed | Further service on a failed connection |
| Bound head, delivered body and buffered pipeline at each step | `next_head`, `check_limit`, `take_body`, `fill`, `consume` | Scanner proved separately; sizes tested | Unbounded retention or excess delivery |
| Bound every peer wait; retire for age or count only between requests | `next_head`, `body_limit`, `write_once`, `close`, `may_continue` | Timeout and age tests; clock and polling assumed; no count setting | A stalled peer occupies a slot or a response is cut short |

The synchronous transitions and induction over their calls are candidates for
Verus. Poll, unwind, stream and clock behavior need separate contracts and
tests. `duplex::receive` and `body::Body` drive **client** uploads; server
reads and writes alternate through `Exchange` on the shared transport.

## Across requests

[The connection client](../crates/ritsu-http/proofs/server.rs) runs the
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

This is safety at call boundaries, not verification of `run_staged`'s
future. The client counts accepted heads, not bytes observed by the peer.
The encoder, stream and decoder must report their outcomes truthfully;
a failed encoding leaves the state unchanged. In-memory completion is the
single successful write of the declared payload followed by finish. A
connection drop, failed drain or transfer of ownership ends the prefix.
A refused request or failed handler may get one fallback response via the
same gate with persistence disabled.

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

## Transport prefixes

`head_history` feeds the [scanner](http-framing.md) from an arbitrary
pipeline offset, debits its exact count and uses the real refill step.
Every partial scan consumes its buffer; the head debit stays within the
configured limit. A complete head leaves precisely the offered suffix.
Assume a well-formed scanner, deterministic start-line callback and a
conforming `read_append`: append at most the offered 8,192 bytes to the
cleared vector. This bounds live input, not spare capacity.

`output` checks the [write cursor](../crates/ritsu-http/src/transport_steps.rs)
for every sequence of short writes, starting even after part of a pending
interim. The accepted prefix equals the prefix of the concatenated slices.
A stopped send denies another send and return to parsing. On completion
the head has been cleared and the transport still needs the successful
flush path to release admission. The stream must report the actual prefix
and the async caller must not clear the poison before success. The wire
test `head_and_body_leave_in_one_call_and_survive_every_partial_write`
checks call counts on both copying paths and across vectored writes.
