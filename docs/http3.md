# Experimental HTTP/3 server boundary

`unstable-h3` enables `unstable-h2` for its field types and HPACK primitives.
Both are off by default. No transport dependency. The owner decision is
whether to prototype an adapter under these limits, not to enable a server.

| Obligation | Production function | Evidence | If wrong a peer could… |
| --- | --- | --- | --- |
| One bounded payload, exact suffix and stage budget | `frame::decode`, `qpack::decode` | [framing](http3-proof.md) and [section](qpack-proof.md) proofs separately | retain unbounded data |
| Unique ordered pseudo-fields, no CONNECT, regular fields and trailers | `validate`, `Wire::project` | structural fold proved; shared lexical checks tested | change routing or inject fields |
| One decimal agreement from these bytes, DATA at trailers and FIN | `length`, `Receiver::step`, `Request::finish` | proved for the fields returned by the codec | smuggle a different body |
| Message failures reset one stream; compression, placement and framing failures close the connection | `Receiver::step`, `Error::connection` | proved, numeric codes tested | kill unrelated requests or keep a broken connection |
| No unwinding on receive | `validate`, `Receiver::step`, `finish` | proved subject to the two operations below | abort a worker |
| Response fields and peer limit before encoding | `response` | tested | send a malformed section |

## What to call

Use `h3::fields::Receiver`, not the lower-level `streams::Request` that
accepts caller-supplied lengths. `receive` returns one borrowed frame, optional
HTTP/2 `Fields` and the unread suffix. An initial head requires method, scheme,
path and authority or Host. Only matching authorities can coexist. Both forms
of CONNECT are refused. Split Cookie values become one value separated by
`; `. Reject framing and routing fields in trailers. Errors latch. Map `Message`
(0x10e) and `Incomplete` (0x10d) to stream errors. Close the connection for all
others, including failed QPACK decompression (0x200) and local limits (0x107).
Use `response` with one leading `:status` or a trailer list without pseudo-fields,
the peer's decoded limit and sensitivity flags on credentials and private data.

The [field root](../crates/ritsu-http-proto/proofs/h3_fields.rs) checks the
production receive step, byte loops and decimal agreement for arbitrary
section results. It binds the exact payload, budget role, validation result,
length passed to the machine and suffix. It assumes deterministic, non-unwinding
QPACK decode and typed HTTP projection; see [trust boundaries](tcb.md).
QPACK uses the [verified HPACK Huffman reader](hpack-proof.md) with the same
concrete tree. Tree construction and the error translation are tested. The
projection calls the same method, host, target, header and trailer checks as HTTP/2.
The `h3_request` target compares these results with real HTTP/2 streams after
HPACK encoding the same lists. Tests and fuzzing are not proofs.

## Adapter contract

Bind one `Peer` to an authenticated QUIC connection and one receiver to each
ordered client bidirectional stream. Check the certificate for the origin, not
an alternative host. Enforce ALPN, stream identity and direction, creation
limits, flow control and shutdown. Open the local control stream with SETTINGS
first. Require the peer control stream but allow requests to race its arrival.
Register each unidirectional stream type once with `Peer::open`; route control
frames to `control` and QPACK instructions to their respective machines. Keep
dynamic capacity and blocked streams at zero. Reject closure or reset of a
critical stream, discard unknown streams within a work budget and never push.

Charge fragments (even empty ones), datagrams, tokens, retained bytes, streams,
acknowledgement queues and work per turn. Bound deadlines and cancellation.
Retain an incomplete prefix unchanged; commit only complete frames and retry
on the exact suffix. Cap buffering at 16 header bytes plus 1 MiB per frame;
HEADERS wire limit 64 KiB, decoded 64 KiB initial / 8 KiB trailers, 100 fields,
8192 bytes per pair and 32 overhead per occurrence. DATA total at most 1 MiB.
Never log fields. Discard all pending output on reset or error. Only a fresh
FIN grant after draining frames permits dispatch. Prove that cancellation,
stream reuse and user callbacks cannot duplicate a grant. Enforce the peer's
field section limit, outbound sequencing, body semantics and DATA total.
Interoperability, connection-wide budgets, clocks, scheduling, shutdown and
performance remain open. No HTTP/3 conformance claim.
