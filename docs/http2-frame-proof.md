# HTTP/2 frame codec: proof obligations

[Verus](../crates/ritsu-http-proto/proofs/h2_frame.rs) checks the production
[codec](../crates/ritsu-http-proto/src/h2/frame.rs), [byte operations](../crates/ritsu-http-proto/src/h2/frame_bytes.rs)
and [settings fold](../crates/ritsu-http-proto/src/h2/settings.rs). A proved
step below means a contract on the Rust body, not a parallel implementation.
`initial_codec` is the body called by `new`. `valid` is its postcondition
and an invariant of receive, advance, advertise and send.

| Property | Production functions | Evidence and boundary | Consequence of failure |
| --- | --- | --- | --- |
| No panic or out-of-range read; logical storage at most 9 + local limit | `receive`, `Input::collect`, `payload`, `decode` | Proved from `valid`, including bounds at each payload read, the capacity request and `used <= input.len()`. Allocation success assumed. | A peer can stop a worker or exhaust memory. |
| Same events, errors, consumed prefix and untouched suffix for every partition | `receive`, `collect`, `finish` | `receive` refines `turn`. `same_trace` proves arbitrary finite partitions through successive events, including the untouched tail. `finish` checks EOF separately. | A transport split can change message boundaries. |
| RFC 9113 §6 framing decisions, including length, flags, stream ID, padding and error scope | `read_header`, `Header::check`, `content`, `decode` | Proved against `parsed`, `decision` and `decoded`, including stream errors. The server profile rejects push and even HEADERS IDs and caps SETTINGS. Undefined receive flags are ignored. | Malformed input can reach a stream or close an unrelated stream. |
| Only same-stream CONTINUATION until END_HEADERS | `check`, `next_block`, `collect`, `commit` | Admission and successor proved. Incomplete input retains the lock; accepted output updates it and rejected output preserves it. | Field blocks can mix streams. |
| Connection error repeats without consumption | `receive`, `finish` | `received` and `eof` proved. Both collection and decoding latch errors; `Payload::StreamError` is an event, not a connection failure. | Parsing can resume on an ambiguous suffix. |
| Legal output, whole and in order | `initial_codec`, `send`, `advertise`, `commit`, `valid_output` | Initial bytes proved. `eligible` checks an empty suffix, legal fields and zero padding. `committed` proves exact header and payload bytes. Failure leaves the state unchanged. Stream and flow-control policy are caller obligations. | A peer can receive mixed frames or invalid control fields. |
| Pending suffix conserved | `pending`, `advance` | `advanced` proves the exact suffix on success, rejection without change on over-report and no alteration of receive state. | Replay or loss on short writes. |
| Bounded control work | `check`, `collect`, `decode`, `send` | Proved per call: one event or committed frame, at most 32 SETTINGS entries, no storage of skipped bodies, checked ACK debt. No rate bound without caller budgets. | A peer can monopolize a worker. |
| SETTINGS values validated and applied in wire order | `settings::apply`, `decode` | Proved for aligned input against `ordered`, including duplicates, first error, no publication on validation failure and exact prior peer and raw bytes for replay. `decode` discharges alignment. External window replay through `Changes::entries` is tested, not proved. | Invalid limits or missed intermediate window changes. |
| One ACK per successful peer SETTINGS | `receive`, `decode`, `send` | `owed` starts at zero, increases once per accepted non-ACK SETTINGS, decreases only on committed empty ACK, never underflows or wraps. `sent` checks eligibility in both directions. Eventual sending requires driver service. | Missing or unsolicited acknowledgements. |
| Local limit synchronized with ACK | `advertise`, `advance`, `decode`, `receive` | Proved one outstanding change. A literal ACK-only change is false for increases: the final write enables the larger limit; ACK installs the exact value. Peer limits constrain output immediately. | Early tightening rejects in-flight frames; late tightening permits excess buffering. |

## Invariants and controls

`ready` distinguishes partial preface, short header and `collecting`. The
last requires an admitted header with a bounded length and either nine bytes
plus a skip counter or a buffer between nine bytes and the declared end.
`payload` consumes the lesser of bytes left and offered. It preserves the
invariant on partial input or clears the counters and updates the block lock.
`valid` distinguishes this state from a delivered buffer cleared on reuse
and a terminal error. The bound is logical length, not allocator capacity.

`refines` relates the actual return value, consumed count, new receive state
and input suffix to one `turn`. It keeps every observable field, including
raw flags, declared length, SETTINGS records and stream error scope. A
returned buffer is treated as empty for the next read, not compared by
capacity or address. `matched` relates the preface loop to the first wrong
byte. `scan_cut` composes the preface, header and payload cuts. `receive_cut`
either resumes a partial read or appends the second slice to the unconsumed
tail. `partitions` inducts over cuts and `same_trace` over events, allowing a
fresh partition of that tail after each event. This compares receive-only
traces, not executions that interleave different writes or settings changes.

`apply` keeps the full ordered fold equal to the fold of the remaining suffix
from the staged peer. [Controls](../scripts/sync-control.sh) change production
text, not contracts: lose a priorities setting or earlier discard count, drop
a lock, change a size bound, ignore padding, swap wire fields, lose a failure,
miscount an ACK or tighten a limit early. Each checks a proof diagnostic.

Trust Rust, allocation success, standard collections and slices, Verus, vstd
and the solver. The [ledger](tcb.md#http2-vector-reservation) records the
sole additional library specification. No clock or callback runs in the
codec. Reporting actual writes, deadlines and stream policy belong to callers.

## Implementation references

The locked hyper 1.13.1 server passes limits to h2 0.4.21. Its `framed_read`
checks the open stream and separately counts continuations; here the driver
budgets events. Its changelog records overflow at 255 padding bytes, now a
split regression here. Its SETTINGS loader retains the latest field value;
we keep the raw entries too, because intermediate window updates matter.
As in tokio-util 0.7.20 `length_delimited`, length is checked before reserve;
a generic length decoder would also reserve for extensions we discard.
These are design comparisons, not timing measurements.
