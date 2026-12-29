# Experimental HTTP/3 framing (`unstable-h3`)

This is the receive side of a server and a shared frame codec, **not a complete
HTTP/3 stack**. No default feature, new dependency, QUIC or I/O. The table
started with all framing claims open. Proved means the
[Verus root](../crates/ritsu-http-proto/proofs/h3_frame.rs) checks the
[production functions](../crates/ritsu-http-proto/src/h3/mod.rs) against the
stated rules, not that the rules exhaust every RFC requirement.

| Property | Production function | Evidence | If wrong, a peer could… |
| --- | --- | --- | --- |
| Width, network order, no overflow, exact end even for non-minimal integers | `varint::decode`, `encode` | proved, `integer_roundtrip` | change a frame boundary |
| Every split gives the same events, errors and untouched suffix | `frame::decode`, `Peer::open`, `control`, `Request::receive` | proved, `packet_extension`, `opening_split`, `walk`, `split` | smuggle a second message or stall the reader |
| Legal types, complete identifier payloads, bounded lengths | `frame::check`, `decode`, `validate` | proved, `packet`, `progress` | exhaust memory or reinterpret a reserved frame |
| No receive call unwinds and no wire computation overflows | all readers and state transitions | proved, `no_unwind` and bounds | abort processing with hostile lengths |
| Each setting occurs once, including unknown IDs; no HTTP/2 settings | `settings::parse` | proved, `settings_result` and loop invariant | negotiate inconsistent limits |
| Unique critical streams, no critical FIN, no client push | `Peer::open`, `Peer::close` | proved, `register` and close postcondition | replace connection state |
| SETTINGS first and once; non-increasing GOAWAY; correct push errors | `Peer::control` | proved, `advance`, `control_from` | undo drain or replay settings |
| Request order, exact DATA total at FIN, terminal error and at most one delivery | `Request::receive`, `Request::finish` | proved, `request_history`, `delivery` | confuse body ownership or invoke a handler twice |
| Only structurally legal frames emitted; decode recovers type and bytes before any suffix | `frame::encode` | proved, `legal`, `frame_roundtrip` | desynchronize the recipient |
| Error scope and wire numbers | `Error::connection`, `Error as u64` | scope proved, numeric assignments tested | terminate unrelated streams or continue after a fatal error |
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

## Using the receiver

- One `Peer` per connection. Feed each peer unidirectional stream type to
  `open` exactly once. On `Ok(None)` retry the retained prefix. An untyped
  stream can end without a registration. Ignore unknown streams; route QPACK
  streams separately. A control stream is mandatory and unique. QPACK streams
  are optional with static tables but each is unique. `close` makes FIN or
  reset of any registered critical type fatal. Do not require them all to
  arrive before a request: different QUIC streams can be reordered.
- On the control stream call `control`. SETTINGS precedes even ignored
  extensions and cannot recur. Client GOAWAY carries a push ID, not a
  request stream ID. Equality is allowed. MAX_PUSH_ID cannot decrease and
  does not enable push; CANCEL_PUSH always refers to an unpromised ID.
  Client push streams and PUSH_PROMISE are errors.
- One `Request` per ordered client bidirectional stream. Peek at HEADERS with
  `frame::decode`, validate using the budget for `stage()`, then call `receive`
  with that frame's length metadata. No Content-Length in trailers. Stop
  processing on any error. Ignore extension events but consume their frames.
  At FIN after draining complete frames, pass the retained prefix to `finish`.
  Only `Ok(true)` permits dispatch. A reset grants no delivery. Incomplete
  requests and length mismatches terminate the stream; framing errors close
  the connection. Structural errors take precedence over placement errors.
- `frame::encode` checks wire structure, not a sender's history or QPACK.
  It accepts raw payloads, so identifier frames require exactly one encoded
  integer. It emits canonical type and length and preserves payload bytes.
  STREAM type prefixes use `varint::encode` separately.

## Bounds, split theorem and trust

The two header integers occupy at most 16 bytes. A short read needs less
than 1,048,592 bytes. Even unknown frames are subject to the 1 MiB policy.
HEADERS are capped at 65,536 encoded bytes per frame; DATA totals at 1 MiB
per request. SETTINGS uses 64 fixed u64 slots and at most 1,024 wire bytes;
at most 2,016 earlier-ID comparisons. The decoder borrows all payloads and
has no heap buffer (source inspection). The encoder returns at most 1 MiB
plus 16 logical bytes. Integer emission recurses at most seven times. Vec
capacity, allocation success and standard library behavior are trusted, not
an assertion about physical memory. See [TCB](tcb.md).

The receive path uses `split_at` after proving the length, explicit error
matches and a literal empty settings array. These let Verus check `no_unwind`
through every callee. On the output path the proof bounds each append by
`isize::MAX` and checks the returned bytes. An additional `no_unwind` attempt
on integer output stopped at `Vec::push`: pinned vstd `std_specs/vec.rs:153`
specifies the sequence change but not unwinding. No local axiom fills that
gap. Unlike malformed input, allocation failure is not a protocol error.

The [transition contracts](../crates/ritsu-http-proto/proofs/specs/h3.rs)
cover arbitrary input states, including invalid order, truncation, excessive
lengths and failed states. A rejected frame is not consumed. An incomplete
read changes nothing. The [trace client](../crates/ritsu-http-proto/proofs/specs/h3_trace.rs)
executes the two receivers until a short read or error, recording events
only in ghost state. `split` proves that draining A and then draining its
remainder plus B gives exactly the events, final state (including latched
error) and remainder of draining A+B. Apply the equality repeatedly for
more cuts, holding per-frame metadata fixed. FIN is a function of this state
and remainder. `delivery` is the inductive step: a grant seals the machine,
and neither more bytes nor another FIN can unseal it. This is per instance,
not per arbitrary caller-provided integer ID.

## Open integration obligations

These are premises outside the framing layer, not verifier exceptions:

1. Bind one state to each actual QUIC stream, open the local critical streams,
   enforce peer control-stream presence, route resets and connection errors,
   bound connection resources and prove scheduling and shutdown of the adapter.
2. Connect static QPACK, validate pseudo-fields and field semantics (including
   conflicting repeated lengths) and show that the length metadata used by
   the receiver is derived from those exact bytes. Respect the peer's field
   section size when sending. No sender sequence or client machine is claimed.
3. Show one real handler invocation per grant, including cancellation and
   failure of user code. No clock, collection of streams, callback or transport
   implementation is in this layer. No `assume`, external body or admission
   was added. Interoperability and performance remain unmeasured.

## Reference implementations

Read at the repository's locked versions, without copying code:

- `tokio-util` 0.7.20 `codec/length_delimited.rs` checks u64 lengths before
  narrowing. Keep that check but not eager reservation or a second read state.
  `smol` 2.0.2 reexports `async-io` 2.7.0; its `Async::poll_read` retries
  WouldBlock at the I/O boundary. No readiness or executor logic belongs here.
- `hyper` 1.13.1 `body/incoming.rs` separates data from trailers. `h2` 0.4.21
  `proto/streams/recv.rs` and its changelog highlight conflicting lengths and
  nonzero remaining length at end of headers. Check end-of-body at trailers
  and FIN; field-list agreement is a prerequisite, not a framing decision.
- `h3` 0.0.9 (`perf/http3/Cargo.lock`) `proto/frame.rs` checks identifier
  widths before reading, and `frame.rs` streams DATA and skips extensions in
  chunks. That can use less memory for large frames; this bounded prototype
  trades that flexibility for a borrowed frame and a retry with no rollback.
  Unlike the push TODOs in `server/connection.rs`, enforce both ID rules now.

## Reproduce

```sh
cargo +stable test --locked -p ritsu-http-proto --features unstable-h3 --test h3_frame --test corpus
python3 scripts/run-proofs.py crates/ritsu-http-proto/proofs/h3_frame.rs
bash scripts/h3-control.sh  # VERUS set as in scripts/check.sh
bash scripts/check.sh affected
```

`stable` replays the stored `h3_frame` inputs. `library-proofs` discovers the
root; `io-controls` runs the [production mutations](../scripts/h3-control.sh).
The [fuzz harness](../crates/ritsu-http-proto/tests/common/h3_frame.rs) compares
contiguous, bytewise and variable-stride reads and round trips successful frames.
Corpus replay is not a live fuzz campaign.
