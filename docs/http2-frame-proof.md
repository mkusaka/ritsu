# HTTP/2 frame codec: proof obligations

The [Verus root](../crates/ritsu-http-proto/proofs/h2_frame.rs) checks
[production byte operations](../crates/ritsu-http-proto/src/h2/frame_bytes.rs).
It does not yet establish a theorem for arbitrary calls to `Codec`.
The table distinguishes those contracts from examples in `frame_tests` and
generated traces in `frame_properties`. Each open row gives the missing link
and the next proof step.

| Property | Production functions | Evidence and open work | Consequence of failure |
| --- | --- | --- | --- |
| No panic or out-of-range read; at most 9 + receive limit bytes of frame data | `Codec::receive`, `Input::collect`, `decode` | Open. `Input::payload` proved under `collecting`; capacity tested. Prove the header path establishes that invariant and clears delivered buffers before reuse, then discharge each `decode` slice and conversion. | A peer can stop a worker or exhaust memory. |
| Identical frames, errors, consumed prefix and untouched suffix for every partition | `receive`, `collect`, `finish` | Open. Two-way splits proved for magic, both gathers and the production payload phase (`payload_cut`). No relation yet joins `current` to `delivered` across events. Prove one cut preserves the residual state and event, then induct over cuts with identical intervening output actions. | A transport split can change message boundaries. |
| Exact RFC 9113 §6 framing decisions, including length, flags, stream ID, padding and error scope | `Header::read`, `check`, `content`, `decode` | Open. `check` proved against `decision` for all parsed fields, including error precedence; `content` proved for a full payload meeting the minimum prefix, including exact padding rejection. Relate `read` to wire octets, then specify payload branches including zero window increments and the stream error for wrong PRIORITY length. | Malformed input can reach a stream or close an unrelated stream. |
| Only same-stream CONTINUATION until END_HEADERS | `Header::check`, `next_block`, `collect`, `commit` | Open. Admission and successor proved for arbitrary headers and lock values. `payload` preserves the lock until completion. Show the pre-header path and rejected output preserve each direction’s lock. | Field blocks can mix streams. |
| First connection error repeats without consumption | `receive`, `finish` | Open. Collection and decode fail on separate paths; prove both store the returned error and every later call preserves it, unlike `Payload::StreamError`. | Parsing can resume on an ambiguous suffix. |
| Legal output, one frame at a time, in order | `new`, `send`, `advertise`, `commit`, `valid_output` | Open. Short writes and shape tested. Prove the busy guard preserves pending bytes and the four appends encode exactly the checked header and payload, including zero padding. | A peer can receive mixed frames or invalid control fields. |
| Pending suffix conserved | `pending`, `advance` | Byte cursor and exact suffix proved, including no change on over-report. Codec composition open: establish `written <= output.len()` initially and after replacement, then lift the cursor contract through SETTINGS bookkeeping. | Replay or loss on short writes. |
| Bounded control work | `check`, `collect`, `decode`, `send` | Open. Discard storage tested. The 32-entry SETTINGS cap and discard decision are proved. Prove the checked ACK debt transition; a rate bound needs the caller’s event budget, not just a per-frame bound. | A peer can monopolize a worker. |
| SETTINGS values validated and applied in wire order | `Changes::entries`, `settings::apply` | `apply` proved for aligned input against `ordered`: six-byte records in wire order, first error and no publication on failure, original bytes and prior peer on success. `entries` uses the same proved record decoder, but external replay through `as_chunks` lacks a Verus specification. Test that iterator against the original records. | Invalid limits or missed intermediate window changes. |
| One ACK per successful peer SETTINGS | `decode`, `send` | Open. Receipts tested. Prove `owed` equals accepted frames minus committed ACKs on live connections, including failed commits and overflow. Eventual sending needs driver service. | Missing or unsolicited acknowledgements. |
| Local limit synchronized with ACK | `advertise`, `advance`, `decode` | Open. Decrease tested. A literal ACK-only change is false for increases: final write enables the larger limit; ACK installs the exact value. Prove the `sending` to `awaiting` transition and rejection of unsolicited ACKs. Peer limits constrain output immediately. | Early tightening rejects in-flight frames; late tightening permits excess buffering. |

`decision` gives connection errors for interleaving and wrong stream IDs
before checking lengths. Incorrect PRIORITY length instead goes through
`discards_payload` to a stream error. Undefined receive flags are ignored; the
outbound mask is a separate check. [Negative controls](../scripts/sync-control.sh)
change production code, not specifications: invert admission or END_HEADERS,
reject entry 32, discard valid PRIORITY, ignore the pad count, forget earlier
skipped bytes or drop the new lock. Each must fail a postcondition.

`apply` maintains equality between the full ordered fold and the fold of the
remaining suffix from the staged peer. Controls change the window bound,
lose the first priorities setting or replace a table size with zero. Verus
must reject the changed result or loop invariant.

## What the payload proof starts with

`collecting` requires a current header admitted under the current block lock,
a 24-bit length, and either a nine-byte buffer with a bounded skip count or
a buffer between nine bytes and the declared end with zero skipped bytes.
The prior consumption count plus the input length must fit `usize`.
`payload` consumes exactly the lesser of remaining length and offered bytes.
It either preserves the invariant with less work left (unless input is empty)
or returns that header and updates the lock. `payload_cut` compares all input
state fields, the event and the unconsumed suffix for any cut, including cuts
after completion. It does not compare decoded payloads or allocator capacity.

`collect` still calls `Vec::reserve_exact`, unsupported by this Verus build.
Keep that call and allocation policy intact. Next verify the preface and
header phase up to the reserve, with an explicit boundary for preservation
of vector contents across allocation. No replacement allocator contract is
assumed by the current proof.

The storage bound is logical length, not allocator capacity. Trust Rust,
allocation success, standard collection and slice semantics, Verus, vstd and
the solver as in [the trust ledger](tcb.md). No clock or user callback runs
inside the codec. Transport progress, reporting actual writes, stream state,
window replay and scheduling control work belong to callers.
