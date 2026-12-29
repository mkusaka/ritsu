# HTTP/1.1 framing verification

## HTTP/1 obligations

The unit of proof matters: a proved transition does not verify the caller.
The last column gives the consequence of failure, not a finding.
The framing root checks the production loops against folds over raw bytes.
A split may change the number or size of data events, not their concatenation.
The start-line callback, application-built headers, allocator and clock have
explicit boundaries below.

| Property | Production functions | Evidence and open work (obstacle → next step) | Peer impact |
| --- | --- | --- | --- |
| Exactly one RFC 9112 §6 length rule; reject CL+TE, unequal lengths, unknown or repeated codings | `request_framing`, `response_framing`, `declared_framing`, `content_length` | `wire_decision` proves the acceptance conditions from the raw scan through ordered records and `declared`. Version, request default and response exceptions are source checked. | Smuggle a second request or misattribute a response |
| Reject bare CR/LF, obs-fold and whitespace before the colon | `scan_line`, `push_header`, `Incoming::commit_field` | Proved exact line and field decisions, including error order, token alphabet, trimming, count and preservation of prior entries. | Hide a framing field |
| Same end and untouched suffix for every split | `Head::read_head`, `ChunkedDecoder::decode`, `step`, `BodyDecoder::decode` | `scanned` and `split_head` prove head prefix, result or error. `split_chunks`, `payload` and `resumed` prove the chunk stream including trailers. `plain_split` compares fixed and EOF reads. Errors latch; the head result assumes a deterministic start callback. | Consume the next message or replay payload as a head |
| No chunk overflow; bounded extensions and trailers | `chunk_prefix`, `chunk_size`, `extension_total`, `step` | Proved checked sizes, exact extension grammar including quoted pairs, cumulative extension quota, per-byte trailer quota including CRLF, field limits and forbidden names. | Truncate a body or exhaust resources |
| No panic; bounded retention | `read_head`, `Incoming::target`, `head_size`, `Incoming::commit_field`, `step` | Proved index, progress and logical storage bounds under the representation invariants, positive body quota and successful allocation. Reservation is bounded separately; allocator capacity is not. | Stop service or force excessive allocation |
| No injected line or second message | `fields`, `write_head`, `encode_last_chunk` | Proved exact output or unchanged buffer on rejection, no application CL/TE, and one final blank under the start, field and Date contracts. The outer trailer adapter is tested. | Split a response |
| Parse back the same fields and framing | `encode_request`, `encode_response`, both head parsers | The wire round trip checks normalized records and the selected HTTP/1.1 length rule. **Open:** concrete method, target, Host and status conversions use unsupported UTF-8, split and slice-pattern operations. Public API round trips are tested. | Change routing or body boundaries |
| Bulk and scalar paths agree | `copy_plain`, `scan_line` | Proved by `bulk` and scanner refinement; controls in `http1-control.sh`. | Split-dependent line boundaries |

Responses to HEAD, 1xx/204/304 and successful CONNECT take precedence over
length fields; the parser does not promise to reject conflicting fields in
those cases. Absent framing means zero for requests and EOF for ordinary
responses. The [trusted boundaries](tcb.md) include allocation and standard
collections. Date generation assumes the clock and formatter; transport and
user code must supply the request context, honor limits and discard failed
streams. No claim here covers their behavior.

## Feasibility and trust boundary

The head invariant starts with an empty buffer or a state returned by a
successful partial call. It tracks the pending CR, start result, bytes debited,
complete fields, current line and offset of the open slot. A completed head
stops the fold. The decoder invariant tracks size, payload remainder, both
delimiter states, extension and trailer totals, trailer records and failure.
Each production call refines the fold on its consumed prefix. The split lemmas
compose those prefixes, so a terminal or failed stream cannot resume scanning.
Only a successful head is reusable.

The scanner assumes a total start-line function with the same result for
equal bytes. It does not assume that the line succeeds. For the reverse
direction, the start bytes must be nonempty and free of line breaks before
their CRLF, and accepted in the intended method, status and authority context.
The [round-trip client](../crates/ritsu-http-proto/proofs/support/http_roundtrip.rs)
requires a valid packed list of token names and text values, a Date callback
that only appends text, and room for the emitted head, field widths and counts,
including generated fields and 12-byte prefixes. It compares fields in order
with outer whitespace removed. An omitted length stays omitted before request,
response and tunnel policy. This is not a proof of Host validation or of
application header editing, the system clock or the transport.

The proof bounds live bytes of the scanner buffer, not spare capacity or
caller-owned input. A head uses at most its wire debit plus 12 bytes per
committed field and one open slot. Trailers satisfy the analogous bound;
the size line has its own limit. Initial sizing examines at most the remaining
head budget and requests at most that budget plus 12 times the field limit
plus one slot, capped at `isize::MAX`. Previously, offering 4,096 bytes
against a 64-byte budget reserved 4,096 bytes before the first rejection.
`reservation_respects_head_budget` also checks empty input. The standard
`reserve_exact` call has no contract on this pin; allocation success and
preservation of vector contents remain assumptions, as do empty defaults.

## Shared code and evidence

The [protocol functions](../crates/ritsu-http-proto/src/framing.rs) are
compiled as ordinary Rust items and checked with contracts in the
[Verus client](../crates/ritsu-http-proto/proofs/framing.rs). The line reader
and bounded body consumer call these functions directly.

* Line input split at any index gives the same bytes, pending CR, consumed
  count and completion or error. An arbitrary suffix after a clean line
  and its CRLF is untouched. The proof checks the production scan loop
  over a real slice and the mutable Vec containing the partial line.
  [copy_plain](../crates/ritsu-http-proto/src/plain.rs) first copies the
  bytes before the next CR or LF at once. A lemma shows that the scanner
  would do the same, so the contract of the loop did not change.
  A received line is collected behind the fields before it. The caller adds
  the start of the line to its limit, so the scanner sees a longer line with
  an equally larger limit. `scanned` projects the absolute scan back to the
  open line, including saturation of the adjusted limit.
  The total head budget limits that scan. A blank line after the start
  terminates the head, including when its CR arrived separately. The
  witness checks the exact one- or two-byte suffix consumption.
* A body read consumes the minimum of available bytes, remaining length
  and requested maximum. Splitting the input and carrying the unused
  quota forward conserves the total. The bound applies to fixed bodies
  and each data chunk individually. The checked data step returns a slice
  of the original input. At the end of a nonempty chunk the next two
  bytes must be CR then LF. A witness splits the payload and proves that
  the two slices reconstruct it and that the following chunk is untouched.
* The complete decimal and hexadecimal digit loop refines an unbounded
  integer interpretation. Empty fields, malformed digits and values
  larger than u64::MAX are rejected. Cumulative extension sizes reject overflow
  and limit violations, including when the configured limit is usize::MAX.
* Once the headers have been identified, a conflicting repeated length
  is inconsistent. A transfer coding and any explicit length are ambiguous.
  Repeated transfer fields now feed a constant-space state machine.
  The shared transition classifies a valid inner coding followed by
  chunked as unsupported and rejects any token following chunked.
  The list client checks that only one valid plain chunked token can
  be accepted. The packed cursor, comma iteration, trimming, token validity and ASCII
  case folding are now checked on production slices. Responses that
  deliberately omit a body bypass these decisions.
* The field-value byte test excludes CR and LF. It is also applied to
  the encoder's optional Connection value before writing any output.
* The wire encoder writes decimal lengths and lowercase hexadecimal
  chunk sizes using a 20-byte stack buffer. Its production loop cannot
  underflow the buffer index. The decoder recovers the original u64 for
  both radices, even after a nonempty output prefix. Length emission
  selects exactly the requested field and the final blank line. A nonempty
  chunk appends its encoded size, CRLF, data and CRLF. An empty data slice
  leaves output unchanged. The contracts refer to the protocol's byte
  literals. Wire tests compare the literal output against Rust formatting
  at radix boundaries and at the largest representable length.

The [wire tests](../crates/ritsu-http-proto/tests/proto.rs) run the full request
corpus at each split. Encoded fixed and chunked responses are decoded at
every split with quotas of 1, 3 and usize::MAX. The payload includes an
apparent ending and the exact next response must remain unread. The test
suite also exercises malformed values, permanent errors and refusal to
modify preexisting output on rejection. The [controls](../scripts/http1-control.sh)
require the verifier to reject mutations of the byte step, body debit,
framing conflict, extension budget, scan result, numeric fold, final
blank line, chunk delimiter, length field and chunk output for their
expected postconditions.

Run the checks from the workspace root.

```sh
.tools/verus-x86-linux/verus crates/ritsu-http-proto/proofs/framing.rs
cargo +ohm nextest run --locked -p ritsu-http
cargo +stable clippy --locked -p ritsu-http --all-targets -- -D warnings
```

### Field lines in heads and trailers

The [field root](../crates/ritsu-http-proto/proofs/field_line.rs) checks
[production code](../crates/ritsu-http-proto/src/field_line.rs) on arbitrary
slices. Leading SP or HTAB wins even without a colon. Otherwise the first
colon determines the whitespace check, then the field count is checked.
A colon at offset zero still needs the separate empty-name rejection.

`field_roundtrip` calls the actual writer and scans its output without the
final CRLF. For a nonempty name of bytes above space excluding colon, and a
value without CR, LF or NUL, it proves no such control occurs before that
terminator, the first colon is at the name length and the original slices
survive on either side of `: `. This is before trimming, not a claim that
all such names are valid tokens. Five controls change fold handling,
pre-colon whitespace, field quota, terminator and value respectively.

### Repeated lengths and coding lists

The list clients check flattened field values in encounter order. The
length client accepts a nonempty list only when every trimmed field is
the same bounded decimal. On error it identifies the first malformed
or conflicting item and proves every earlier item valid and equal.
The coding client can accept only a single case-insensitive chunked
token. The [source check](../scripts/http-fields.py) guards the calls from
request and response framing, including the version and response exceptions.
The [production loops](../crates/ritsu-http-proto/src/declared.rs) now have
separate executable contracts. `Items::next` removes precisely one trimmed
item from the remaining list, including leading, adjacent and trailing empty
items. `content_length` maintains agreement for every processed item.
`declared` accepts chunked only for one matching item, no lengths and a
non-legacy version. Controls change the radix, comparison, comma, token
check and transfer-presence flag.

### From a collected line to the decision

`collect::commit_field` starts with any valid packed prefix, a 12-byte open slot and
one complete line. On success the old sequence gains exactly its token name
and trimmed value, in order. `record` checks the three stored lengths and
`append_fields` proves by induction that adding an entry does not change
any preceding one. `collected_decision` passes the resulting bytes directly
to `declared`. The private prefix is three little-endian u32 lengths, not
part of the protocol. `Entries::split` requires valid storage, not trusted
peer-supplied offsets. Header editing by applications is not verified here.

### Composed field decision

The declared client links repeated decimal fields, the shared boundary
decision and the coding fold. Each list follows the parser's encounter
order and includes empty comma components. A fixed length requires
unanimous bounded values and no transfer coding. Chunked framing requires
a single valid chunked token, no length and a non-legacy version.
Absent framing requires both lists empty. Rejections collapse to one
outcome in the proof. The wire corpus separately checks error precedence
at every split, including empty transfer fields and conflicting lengths.

### A nonempty chunk and an arbitrary suffix

The chunk_roundtrip client feeds write_chunk output to scan_line and
number in base sixteen. It then invokes payload_split with the decoded
length and a split strictly before the last payload boundary. The
postcondition identifies the original data range and every untouched
byte after the closing CRLF. A mutation advances into the suffix.
This covers an individual nonempty chunk without extensions. The zero
chunk, trailer handling and transport remain separate obligations.

### Terminal chunk without trailers

The no-trailer branch writes one fixed five-byte terminator. The
terminal_suffix proof reads its size, enters the trailer state and
checks a second complete empty line before returning the untouched
suffix. The decoder test splits at every byte through a pipelined
response and checks repeated calls at End. Nonempty trailer encoding
still follows validation and field serialization.

### Chunk size and extension boundary

The decoder now folds hexadecimal digits until a semicolon or an
error. Previously it searched for the end and then folded the same
digits. The prefix contract bounds the consumed index and checks
the mathematical value of the scanned bytes. For an emitted size,
encoded_size requires that the whole line is scanned. Separate tests
exercise overflow, leading zeros, quoted semicolons and permanent
error precedence. The [extension parser](../crates/ritsu-http-proto/src/extensions.rs)
checks the remainder against a terminating token and quoted-pair grammar.
No throughput claim follows from eliminating the preliminary scan.

The delimited_size client takes the first semicolon index or the end
of the line. It checks equality with the independent number call on
that entire prefix. An earlier stop on an invalid digit or overflow
implies the longer prefix is invalid too. Success requires the exact
delimiter index. Source controls check extension validation and byte
accounting at the parser call site.

### Chunk prefix measurements

[Run 52057745597](https://github.com/mkusaka/ritsu/actions/runs/52057745597/job/160963379863)
at 982c95a used x86-64 Linux, Intel Xeon Platinum 8573C and stable
Rust 1.101.0 with -O. The two functions agreed on all 177,156 byte
strings of length zero through five over the eleven-byte test alphabet.
The [probe](../perf/src/bin/chunk_prefix.rs) warms both scans once per
case, then alternates order over 12 paired rounds of 50,000 repetitions
of each list. Each result is consumed by black_box. The job later failed
the diagnostic location check for a deliberately broken delimiter.
The recorded scanner comparison completed before that separate check.

[Raw nanosecond totals](../perf/chunk-prefix-982c95a.csv) give medians
per line and the median and range of paired baseline / fused times.

| Input | Previous ns/line | Single pass ns/line | Ratio | Paired range |
| --- | ---: | ---: | ---: | ---: |
| short | 5.98 | 3.59 | 1.69 | 1.51–1.98 |
| extension | 6.38 | 3.86 | 1.63 | 1.41–1.92 |
| wide | 34.15 | 18.18 | 1.87 | 1.74–2.14 |
| invalid | 9.76 | 4.92 | 1.95 | 1.77–2.21 |

This isolates the size prefix on a shared CI host. It does not measure
extension validation, the decoder loop, network latency or throughput
against another runtime. To replay, run the following from the root.

```sh
mkdir -p .tools
rustc +stable --edition 2021 -O perf/src/bin/chunk_prefix.rs -o .tools/chunk-prefix
.tools/chunk-prefix
```

A second [I/O controls run](https://github.com/mkusaka/ritsu/actions/runs/52058362252/job/160965366344)
at 54733c6 passed with the same compiler and 177,156 decisions on a
Xeon 6973P-C. All 48 [paired samples](../perf/chunk-prefix-54733c6.csv)
favored the single pass. Keep the two hosts separate.

| Input | Previous ns/line | Single pass ns/line | Ratio | Paired range |
| --- | ---: | ---: | ---: | ---: |
| short | 4.69 | 2.96 | 1.58 | 1.52–1.70 |
| extension | 5.46 | 2.87 | 1.88 | 1.83–2.03 |
| wide | 31.01 | 14.54 | 2.15 | 1.29–2.49 |
| invalid | 8.16 | 3.92 | 2.10 | 1.89–2.30 |
