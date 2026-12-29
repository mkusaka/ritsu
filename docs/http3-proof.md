# Experimental HTTP/3 framing (`unstable-h3`)

## Obligations before implementation

| Property | Production function | Initial evidence | If wrong, a peer could… |
| --- | --- | --- | --- |
| Width, network order, no overflow, exact end even for non-minimal integers | `varint::decode` | open | change a frame boundary |
| Every split, including partial type and length, gives the same first event or error and untouched suffix | `frame::decode` | open | smuggle a second message or stall the reader |
| Legal types, complete identifier payloads, bounded lengths and no allocation on receive | `frame::decode`, `frame::validate` | open | exhaust memory or reinterpret a reserved frame |
| Each setting occurs once, including unknown IDs; no HTTP/2 settings | `settings::parse` | open | negotiate inconsistent limits |
| Unique critical streams, no critical FIN, no client push | `Peer::open`, `Peer::close` | open | replace connection state |
| SETTINGS first and once; non-increasing GOAWAY; correct push errors | `Peer::control` | open | undo drain or replay settings |
| Request order, exact DATA total at FIN, terminal error and at most one delivery | `Request::receive`, `Request::finish` | open | confuse body ownership or invoke a handler twice |
| Only structurally legal frames emitted; decode recovers type and bytes before any suffix | `frame::encode` | open | desynchronize the recipient |
| Ordered stream identity, validated fields, application dispatch, deadlines and total connection budget | future adapter | assumed | replay a stream or retain resources indefinitely |

## Design and acceptance criteria

There is no HTTP/3 implementation in the baseline. Follow [option A](proof-roadmap.md)
and [RFC 9114](https://www.rfc-editor.org/rfc/rfc9114), with the integer format
of [RFC 9000 §16](https://www.rfc-editor.org/rfc/rfc9000#section-16). Unlike the
HTTP/2 gatherer, borrow one contiguous prefix: on incomplete input retain it
and append, never commit partial state. Reject excessive lengths from the header
alone. A retry must not scan the body until complete. Compare every cut against
a contiguous read, check suffixes and error scope, and require Verus to reject
wrong production rules. No performance or transport claim.

No datagrams, packet processing, tokens, origin authentication, retransmission
queues, clocks, blocking QPACK or stream creation by frames. The eventual QUIC
adapter must charge fragments (including empty ones), limit concurrent streams,
retained bytes and work per turn, time out partial frames, authenticate the
origin and deliver ordered bytes once per stream. No request is dispatched on
HEADERS alone. Discard the affected state on error. Do not log field bytes.

The QPACK boundary is `qpack::decode(kind, &[u8]) -> Result<Vec<Field>, Error>`
and `qpack::encode(kind, &[Field]) -> Result<Vec<u8>, Error>`. Use the HPACK
field type and block budgets (64 KiB head, 8 KiB trailers, 100 fields) where
possible. The adapter must validate fields and supply the agreed Content-Length
from the initial section only. Compressed bytes are opaque here.
