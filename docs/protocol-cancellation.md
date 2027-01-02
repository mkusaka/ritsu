# Cancellation of HTTP/1.1, WebSocket and TLS operations

A cut is a poll that returns `Pending`. The caller drops the operation, not
necessarily the object it borrows. A dropped operation cannot retract bytes
already accepted by a stream or a request already acted on by a peer. A future
dropped before its first poll has not started, but releases arguments it owns.

**Priority:** first prevent reuse across unread HTTP body bytes, then prevent
replaying a partial WebSocket frame, then prevent losing either pool permit.
A complete result must still work: the controls include reuse after the final
trailer, exact byte delivery on retry, and reacquisition at a limit of one.
Neither proof nor test below establishes eventual scheduling or native wake
delivery. The inventory follows the public exports and I/O trait impls; it
excludes HTTP/2 itself, synchronous APIs and user-supplied implementations.

**Evidence:** **P** = executable proof of a production step or linked
projection (not async lowering); **M** = bounded schedule model; **T** = test;
**—** = no cancellation-specific evidence found. “After” is additional;
“same” retains the stated prior coverage. Cuts through fresh fixtures cover
all pending polls of the named scenario, not all possible histories.

## HTTP/1.1

| Public operation | Contract when dropped while pending | Before | After |
| --- | --- | --- | --- |
| [`ClientConnection::send`](../crates/ritsu-http/src/client.rs) | Once the exchange begins it cannot be reused after cancellation. A pre-write idle probe can suspend before beginning the exchange. | **P** exchange entrance; **T** `timeouts_and_cancellation_retire_the_connection`. | **T** same exchange path replayed at each fresh and reused pool request cut. |
| `ClientConnection::{upgrade, connect}` | Own and drop the connection until returning the switched/tunnel stream or an HTTP refusal. No promise to retract the request. | **—** for cancellation; ordinary handoffs in [`upgrade.rs`](../crates/ritsu-http/tests/upgrade.rs). | Same. |
| `ClientConnection::read`, `ClientResponse::read` | No response payload lost by a pending read; an outstanding upload can progress. Framing bytes can already be consumed. | **P** body cursor; **T** body timeouts and split reads. | **P** exact cursor and no pool return on a refill cut; **T** drop and resume `read` without losing the first piece. |
| `ClientConnection::read_to_end`, `ClientResponse::read_to_end` | Already collected bytes are lost. Cancellation alone does not invalidate the actual framing cursor or permit reuse before the body ends. | **P** reuse gate; **—** for dropping the collector at body/trailer waits. | **P/T** partial payload and trailers cannot return to idle; clean completed body can be reused. |
| `ClientConnection::finish_request`, `ClientResponse::finish_request` | Keeps the unsent upload for another call. A dropped response abandons unfinished output. | **P** upload suffix and gate; **T** early response and ordinary completion, not every pending finish. | **T** resume from every source, short-write and flush cut of a known-length early-response fixture. |
| [`Client::{get, request}`](../crates/ritsu-http/src/pool.rs) | Drop closes any connection held by the pending exchange, abandons a pending open and releases admission; the peer may already have acted. Completed redirect hops are not undone. | **P** separate charge and grant steps; **M** Loom acquisition races; **T** waiting in both lines, connecting and timeouts. | **P** composed origin return and optional total withdrawal/handoff; **T** every pending poll of fresh/reused GET fixtures, including checkout, connect, short writes, flush and head. |
| `Connect::connect`, `TcpConnector::connect` | Implementors must abandon the attempt. The TCP implementation delegates to resolution and racing dials. | **T** dial cancellation in the runtime and scripted pool connectors; no connector composition proof. | Same. |
| [`ServerConnection::{run, run_staged}`](../crates/ritsu-http/src/server.rs) | Drop the running handler and close the stream without completing a response, unless the stream belongs to a retained exchange or an upgrade. | **P** admission/return permits; **T** `drop_after_each_poll` and outstanding-loan cut. | Same for lifetime; shared output gate below. |
| `Exchange::read` | No explicit drop clause; retained decoder and unfinished `100 Continue` can be resumed. Body time spent waiting stays charged. | **P** body cursor and wait decisions; **T** cancelled read, continue, elapsed charge. | Same. |
| `Exchange::read_to_end` | Drops bytes already collected; the exchange still owns the rest. | **P** cursor; **T** parent-loop cuts, not a collector-only replay. | Same. |
| `Exchange::{respond, start, write}` | Pending final output poisons the transport. Cancellation can leave a prefix on the wire, not a retryable response. | **P** poison and response prefixes; **T** loop and cancelled-write cuts. | Source checks pin one-shot and streamed body output to the shared gate; **T** a HEAD write fails after a partial response head. |
| `Exchange::{finish, finish_with_trailers}` | Chunk termination can suspend; cancelled final output prevents reuse. A fixed/omitted body needs no extra wire bytes but must still have valid output. | **P** finish/return decisions and **T** loop cuts; explicit finish incorrectly succeeded on some poisoned streams. | **P** finish through the shared output gate; **T** partial fixed write followed by explicit or automatic finish. |
| `Exchange::upgrade` | Before output an invalid switch can get a 400; after switch output begins, dropping ends HTTP service and leaves no upgraded stream. | **P** switch decision and **T** upgrade in parent-loop replay. | Same. |
| [`serve`, `serve_with`](../crates/ritsu-http/src/serve.rs) | Drop owns the listener and requests cancellation of its connections; not an acknowledgement that every handler dropped. Setup is application-supplied in `serve_with`. | **T** `dropping_the_server_cancels_its_connections`, setup/shutdown; source checks for seats. | Same; listener excluded from edits. |
| [`Events::recv`](../crates/ritsu-http/src/monitor.rs) | No event consumed; `None` only after the monitor senders close and its queue drains. | **P** underlying channel steps; **T** monitor end/wake tests, no distinct cancellation replay of this wrapper. | Same. |
| [`Upgraded`](../crates/ritsu-http/src/upgrade.rs): `read`, `read_append`, `read_owned`, `write`, `write_vectored`, `write_owned`, `flush`, `close_write` | Retained early bytes return synchronously. Pending I/O has the inner stream's contract; owned buffers return to their pool. | **—** for this wrapper; **T** early bytes and tunnel round trips. | Same. |

Sources: [client and pool proofs](http-client-proof.md), [server proof](http-server-proof.md),
[`client_cuts`](../crates/ritsu-http/tests/client_cuts.rs), [`server_cuts`](../crates/ritsu-http/tests/server_cuts.rs).

## WebSocket

| Public operation | Contract when dropped while pending | Before | After |
| --- | --- | --- | --- |
| [`accept`, `connect`](../crates/ritsu-ws/src/connection.rs) | Drop the owned stream; a handshake prefix may already be on the wire. | **T** handshake timeout and flush cases; not every drop cut. | Same. |
| [`http::{accept, connect, accept_request}`](../crates/ritsu-ws/src/http.rs) | Own the exchange or client connection until handoff or refusal. Cancelled switch cannot yield a socket. `accept_request` adds an HTTP/1.1 facade and refuses HTTP/2. | **P** HTTP switch decisions; **T** refusal, early frames and client timeout, no cancellation replay of `accept_request`. | Same. |
| `WebSocket::recv`, [`Receiver::recv`](../crates/ritsu-ws/src/split.rs) | Keep the next message and the decoder; control replies and other outgoing work may progress. | **P** decoder and port transfer; **T** repeated drops, fragmented input, cancelled pump. | Same for reads; **P** outgoing poll cut also applies to the common send step (pump wiring source-checked). |
| `WebSocket::send`, `Sender::send` | Either not accepted, or accepted as a whole; check `accepted()` rather than queue it again. A later driver sends the retained suffix unless the connection stops. | **P** queue/cursor histories; **T** repeated and randomized drops. | **P/T** exact offered suffix and commit before next suspension; replay every short write and flush of both forms, including backpressure before acceptance. |
| `WebSocket::ready`, `Sender::ready` | No accepted frame discarded by cancellation; the underlying flush may progress. | **P** queue/cursor; **T** repeated drops and blocked output. | **P/T** the same cut before the second message can be accepted at a full queue. |
| `WebSocket::flush`, `Sender::flush` | Keep the remaining bytes and flush debt unless terminal; retry or have the other half drive them. | **P** loaded cursor, flush debt and return; **T** cancelled flush and split receiver takeover. | **P/T** exact offer/commit and every pending short-write/flush cut in the two-frame fixture. |
| `WebSocket::close`, `Receiver::close` | Once started, close persists. Resume with `close` or `recv`; messages already discarded by `close` are not recovered. | **P** close state, deadline and report; **T** cancelled receive and blocked close/timeout. | Same for the close loop; **P** resumed output cut. |
| `Sender::close` | Once started, does not revoke the close; the receiver observes peer closure; does not promise delivery if service stops. | **P** close and port decisions; **T** close handshake and split output. | Same for peer wait; **P** resumed output cut. |

Sources: [session proofs](websocket-proof.md#suspension-boundaries),
[`write_order`](../crates/ritsu-ws/tests/write_order.rs), [`connection`](../crates/ritsu-ws/tests/connection.rs).

## TLS

| Public operation | Contract when dropped while pending | Before | After |
| --- | --- | --- | --- |
| [`Connector::connect`, `Acceptor::accept`, `Accepting::{read, accept}`](../crates/ritsu-tls/src/handshake.rs) | Own and drop the transport (both halves); no completion handle is returned. A suspended flight or alert need not reach the peer. | **P** handshake steps/handle flow; **T** client drop sampled and handshake timeouts. | **T** every pending poll on either end of the scripted valid handshake; server case explicitly crosses `Accepting::read` to `accept`. |
| [`TlsStream::read`, `TlsReadHalf::read`](../crates/ritsu-tls/src/stream.rs), `read_append`, `read_owned` | No plaintext lost from a pending read; underlying ciphertext and queued output can progress. A dropped owned read returns its buffer. | **P** receiver/poll history; **T** cancelled refills and appends; no separate owned-buffer adapter replay. | Same. |
| `TlsStream::read_exact`, `TlsReadHalf::read_exact` | Can consume a prefix; use `Transfer` to keep the count. | **T** `one_dropped_read_at_any_cut_loses_nothing` with a retained `Transfer`. | Same. |
| `TlsStream::write`, `TlsWriteHalf::write`, `write_vectored`, `write_owned` | No *new* plaintext accepted on Pending. A prior ciphertext batch can progress. Owned buffer returns to its pool. | **P** acceptance and slot history; **T** short writes and dropped single write, not every wrapper. | Same. |
| `TlsStream::write_all`, `TlsWriteHalf::write_all` | Can accept a prefix; use `Transfer` to keep the count. | **T** repeated cuts with `Transfer`, which is the underlying combinator. | Same. |
| `TlsStream::{flush, shutdown, close_write}`, `TlsWriteHalf::{flush, shutdown, close_write}` | Keep remaining records on flush. Once shutdown starts, stop accepting writes and resume the same close; `close_write` also ends the inner writer if supported. Reads remain usable. | **P** suspended record slot, shutdown/loan steps; **M** split wake schedules; **T** resumed shutdown/reader takeover. | **T** every pending flush and close-write poll with a writer that suspends after moving bytes; checks plaintext, flush count, authenticated EOF and inner close. |
| [`UnsplitHalf`](../crates/ritsu-tls/src/transport.rs): `read`, `read_append`, `read_owned`, `write`, `write_vectored`, `write_owned`, `flush`, `close_write` | Pending loan/acquire cleanup returns or frees the turn. Byte promises are those of the supplied stream (read/write must be safe to retry); after a cancelled flush/close, call again. | **P** locked role, turn return and wake requests; **M/T** production handoff/paused writer and duplex service, not all native drops. | Same. |
| [`HttpsConnector::connect`](../crates/ritsu-tls/src/http.rs) | Cancels the dial or drops the stream during TLS setup; pool limits span both. | **T** client connect timeout and stalled handshakes. | Same; the TLS handshake replay does not drive this wrapper. |
| `HttpsStream`: `read`, `read_append`, `read_owned`, `write`, `write_vectored`, `write_owned`, `flush`, `close_write` | Same as the plain or TLS stream selected by the enum. | **T** HTTPS reuse, idle probe, duplex and shutdown; no separate cancellation matrix for the forwarding methods. | Same. |

The `ritsu` I/O traits supply the default owned-buffer adapters and blanket
`PollRead`/`PollWrite` adapters; those are not additional protocol futures.
Sources: [TLS proof](tls-proof.md#open-compositions-and-attempted-checks),
[`cancellation`](../crates/ritsu-tls/tests/cancellation.rs) and the [TCB](tcb.md).
