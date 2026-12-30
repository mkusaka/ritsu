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
| Preserve request bytes | `Headers::append_bytes`, `write_request`, `write_head` | For complete packed storage and a representable field size, a successful append preserves the records and adds exactly the supplied name and trimmed, validated value. The writer emits the supplied method and target separated by one space, HTTP/1.1, the records in order and the managed suffix. See [client boundaries](http-client-proof.md#request-bytes). | Change the requested resource or fields |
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

### HTTP/1 proof costs

**Reject cost equivalence for round 16.** The chunked upload cost 5.2% more
CPU and masked binary receive cost 14–149% more. The other six cases passed.
These are component measurements, not network latency or proof results.

[Run 52632992290](https://github.com/mkusaka/ritsu/actions/runs/52632992290)
used `dissect.yml` at `a5a16a53`, group `h1cost`, ubuntu-24.04 x64, stable
1.101.0, hosts `[1,2,3,4]`, 12 rounds each. `git log --first-parent` on the
protocol sources after `7d67975c` puts the first WebSocket proof merge at
`ae206d86`; its first parent `25b88bb1` is before. The earlier connection-age
change is already in both. After is `b1b7600b` (integrate/round-16 at start).
This includes concurrent work, not just proof edits.

Rule set before measuring: alternate before and after, rotating a byte-identical
copy of before through all positions. Divide process CPU ns per operation by
before in the same round. Take medians within host then across at least three
hosts. Accept at most 1.03, reject above, inconclusive without three hosts or
if the copy median falls outside 0.97–1.03. Each cell is after/copy, both
relative to before. Hosts 1 and 3: Xeon 6975P-C; 2: EPYC 7763; 4: EPYC 9V74.

| Case | 1 | 2 | 3 | 4 | Median | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| GET, eight fields | 0.9736/0.9997 | 0.9935/0.9950 | 0.9702/0.9983 | 0.9945/1.0046 | 0.9836/0.9990 | accept |
| Eight pipelined GETs | 0.9558/0.9989 | 0.9987/0.9913 | 0.9619/1.0021 | 0.9810/0.9987 | 0.9714/0.9988 | accept |
| Four 1 KiB chunks | 1.0726/1.0006 | 1.0306/1.0025 | 1.0733/0.9990 | 0.9826/1.0053 | 1.0516/1.0016 | reject |
| Fixed 1 MiB | 0.9982/0.9996 | 1.0303/0.9978 | 0.9999/1.0018 | 1.0304/1.1615 | 1.0151/1.0007 | accept |
| Reused client GET | 0.9921/1.0025 | 0.9947/1.0001 | 0.9916/1.0059 | 0.9994/1.0084 | 0.9934/1.0042 | accept |
| WS 125 B | 1.1527/0.9997 | 1.1176/0.9924 | 1.1471/0.9990 | 1.1411/1.0043 | 1.1441/0.9994 | reject |
| WS 4 KiB | 2.2001/0.9970 | 2.3658/0.9989 | 2.3145/1.0005 | 2.3993/0.9970 | 2.3402/0.9980 | reject |
| WS 1 MiB | 2.0066/1.0167 | 3.1394/1.0285 | 2.0372/1.0126 | 2.9457/0.9986 | 2.4914/1.0147 | reject |
| TLS 125 B | 1.0157/1.0026 | 1.0189/1.0101 | 1.0139/0.9991 | 1.0094/0.9806 | 1.0148/1.0009 | accept |
| TLS 16 KiB | 1.0036/1.0016 | 0.9978/0.9978 | 1.0038/1.0007 | 0.9996/0.9975 | 1.0016/0.9993 | accept |

Host 4's fixed-body copy is noisy. With only hosts 1–3 that case still passes
(0.9999). Do not infer a win on every CPU from the median.

Run `python3 perf/h1cost.py` for counts only. The same [driver](../perf/h1cost.rs)
runs in temporary archives of both revisions. Counts on arm64 macOS below are
allocations/reallocations and logical bytes copied **per operation** at the
named boundaries, not allocator moves, internal header storage, compiler
spills or crypto internals. Callgrind user instructions on host 1 use the
2N minus N method of `perf/baseline.py`; the timed build has no counting
allocator. The client and TLS include the in-memory pipe and executor;
handshake and one warm-up record are outside TLS CPU and allocation counts.

| Operation | Alloc/realloc, before → after if different | Copied, both | Instructions before → after |
| --- | --- | ---: | ---: |
| GET, parser and body sink | 2/0 | 0 | 6497 → 6517 |
| Pipeline per request | 2/0 | 0 | 6504 → 6524 |
| Chunked to sink | 5/0 | 4096 | 7196 → 7229 |
| Fixed to sink | 2/0 | 1048576 | 1054861 → 1054880 |
| Client, both pipe edges | 5.062/2.002 → 5.044/2.002 | 130 | 35907 → 36023 |
| WS to message, 125 B | 1/0 | 125 | 1238 → 1204 |
| WS to message, 4 KiB | 1/0 | 4096 | 2980 → 6741 |
| WS to message, 1 MiB | 1/0 | 1048576 | 362628 → 1377968 |
| TLS pipe edges and destination, 125 B | 4/0 | 419 | 12556 → 12003 |
| TLS pipe edges and destination, 16 KiB | 4/4 | 49196 | 443201 → 445913 |

Client counts include startup over 500 requests; do not attribute nine fewer
calls to the phase change. The large WS instruction increase scales with the
number of 16-byte appends in `93e4e08b`, not reallocations. Try one append
and mask its suffix in place under the same contract. This adds a memory pass;
vector XOR alone does not establish cost equivalence. For chunked, test the
head and body loop change `7b915438` against its parent separately: the 33
additional instructions alone do not explain the host split.

#### Follow-up: isolate the regressions

[Run 52638551740](https://github.com/mkusaka/ritsu/actions/runs/52638551740)
at `cce7294f`, same settings plus `only=followup`. Hosts 1 and 3 were Xeon
6975P-C, 2 Xeon Platinum 8573C and 4 EPYC 9V74. The first four rows compare
that commit with `25b88bb1`; the last compares only `7b915438` with its parent
`a654d9a0`. Same CPU rule, duplicate control and column order as above.

| Case | 1 | 2 | 3 | 4 | Median | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| WS 125 B | 1.0007/0.9976 | 0.9803/1.0015 | 1.0081/1.0021 | 1.1623/0.9969 | 1.0044/0.9995 | accept |
| WS 4 KiB | 1.3233/1.0019 | 1.1813/0.9946 | 1.3184/0.9982 | 1.6632/0.9937 | 1.3209/0.9964 | reject |
| WS 1 MiB | 1.3986/0.9975 | 1.3800/0.9912 | 1.3633/0.9849 | 1.6349/1.0058 | 1.3893/0.9943 | reject |
| Chunked repeat | 1.0197/0.9990 | 1.0342/0.9994 | 1.0167/0.9991 | 0.9556/1.0140 | 1.0182/0.9993 | accept |
| Chunked loop change alone | 1.0552/0.9980 | 1.0283/1.0041 | 1.0519/1.0020 | 0.9897/0.9761 | 1.0401/1.0000 | reject |

One append followed by in-place masking reduces host 1 instruction counts to
1094, 3679 and 608764 with the same allocations and message sizes. Keep it as
a partial mitigation, not a pass for large messages. The two runs used
different machines, not a direct pairing of the two verified implementations.
Next test a verified single-pass append without a capacity check per block.

The repeat does not erase the original chunked rejection. With only the loop
change, instructions rose from 7057 to 7142 per upload. In 2000 operations on
host 1 `ChunkedDecoder::decode` accounted for 3008000 → 3082000 exclusive
instructions and `valid_extensions` appeared separately with 50000 despite
all five size lines having no extension. Function boundaries can change with
inlining. This identifies avoidable work, not a complete CPU attribution.
After both runs, skip the validator only on an empty suffix, proving that the
grammar accepts it and rejecting the inverted guard. **Inconclusive** for
this guard's CPU effect until the paired test is repeated against the original
control. Neither change relaxes the parser or mask contract.

#### Mask and chunk follow-up obligations

| Property | Production function | Before trial | Failure impact |
| --- | --- | --- | --- |
| Preserve first error, limits and exact payload boundary across splits | `ChunkedDecoder::decode`, `step`, `chunk_size` | Proved against byte fold | Peer can desynchronize requests |
| Preserve prefix and append exactly the masked suffix | `extend_masked` | Proved assuming successful vector growth | Peer can corrupt a fragmented message |
| XOR at arbitrary phase including the tail | `apply_mask`, `blocks` | Proved including inverse | Split changes payload |

Keep the same four-case gate and duplicate control against `25b88bb1`.
Screen 1 KiB pieces for extra capacity checks and fixed widths for vector
instructions per branch on both targets. Neither counts nor assembly can
establish the CPU gate.

Stable 1.101.0, `1479874f` plus this trial. In isolated `rustc +stable -O
--emit=asm` builds of the mask module on x86_64 Linux and arm64 macOS,
1 KiB pieces still call memcpy and the mask loop per piece (four times for
4 KiB, 1024 times for 1 MiB). They may improve locality but do not fuse the
passes. Changing the fixed slice directly to 64 or 128 bytes lost vector
XOR on both targets. Instead test the last legal start after guarding the
subtraction. The old remaining-length test left a second comparison and
failure branch per 16 bytes. `cargo +stable rustc --release -p ritsu-ws
--target TARGET --lib -- --emit=asm` now shows four `pxor` per loop branch
in x86_64 append, one `eor.16b` on arm64 and one vector per branch in both
in-place loops. Append still does one memcpy followed by a read and rewrite
of the destination, unlike the fused `25b88bb1` iterator. No new trusted
adapter without paired evidence that the verified alternatives miss.

For the upload, the old Callgrind totals above imply +37 exclusive decoder
instructions and +25 validator instructions out of +85 per operation; the
remaining net +23 spans other functions. These are not CPU percentages.
In `rustc +stable -O -Ccodegen-units=16 --edition 2021 --crate-type lib
--crate-name ritsu_http_proto --emit asm` builds, `7b915438` calls the
validator even on empty extensions and returns the completed head through
a separate `Head::parse` result. The current guard skips all five calls.
Hint inlining of parse, reservation and finish together: parse alone moved
both helpers out of line. The caller now calls `feed` directly and no longer
reloads the intermediate completed head. `RequestParser::parse` stack
subtraction falls from 280 to 184 bytes on x86_64 and 368 to 256 on arm64
versus `1479874f`. This does not measure total stack depth or isolate the
cause of the 4% CPU difference. The byte loop and error checks are unchanged.

`perf/h1cost.rs` with `--cfg=counts`, 20 operations per case in each of the
control, pieces, both widths and final builds: one allocation per WS message,
five per upload, no reallocations, logical bytes 125, 4096, 1048576 and 4096
respectively. These counters do not see the extra memory pass.

[Run 52643722589](https://github.com/mkusaka/ritsu/actions/runs/52643722589),
12 rounds on four x64 hosts. Columns are job ID suffixes. Each cell is
median CPU ratio / duplicate ratio against `25b88bb1`, except the final
row (`7b915438` against `a654d9a0`). Require median CPU ≤1.03 with
controls in 0.97–1.03 on at least three hosts.

| Case | 609704 | 610146 | 610235 | 610290 | Median CPU |
| --- | --- | --- | --- | --- | --- |
| WS 125 B | 1.0563/1.0053 | 1.0113/1.0017 | 1.0129/0.9962 | 1.1675/1.0044 | 1.0346 |
| WS 4 KiB | 1.5912/0.9990 | 1.1348/1.0013 | 1.1394/1.0071 | 1.2159/0.9902 | 1.1776 |
| WS 1 MiB | 1.6214/0.9975 | 1.2961/0.9933 | 1.3354/1.0158 | 1.5607/0.9984 | 1.4480 |
| Chunked | 0.9149/0.9863 | 1.0130/0.9967 | 1.0066/0.9972 | 0.9116/1.0003 | 0.9608 |
| Loop alone | 0.9995/0.9994 | 1.0615/1.0000 | 1.0566/1.0050 | 0.9794/1.0113 | 1.0280 |

Keep the empty-extension guard and inlining together: all four uploads pass;
the comparison cannot assign separate savings. Reject the bounds change
alone as an append solution. Even 125 B misses on two hosts. Both larger
sizes miss on all four despite equal or lower instruction counts. This
points to destination traffic, not the removed check. Test a fused append
under the same gate; leave in-place masking alone.

| Property | Function | Before fusion | Failure impact |
| --- | --- | --- | --- |
| Preserve prefix and append every complete block in order | `extend_masked` | Proved in two passes | Peer can change earlier fragments or payload |
| Start the remainder at the correct phase, including empty input | `extend_masked`, `turned` | Proved | Split payload decodes differently |

The direct Verus trial rejected `as_chunks`, `Vec::extend`, `FlatMap` and
its `flat_map` method for missing specifications. Limit the [trusted
adapter](tcb.md#websocket-mask-append) to complete blocks. The caller
reserves once, proves the split is a multiple of 16 and establishes the
masked-prefix invariant for the remaining 0–15 pushes. `apply_mask` is
unchanged. The two negative controls pass a zero key and omit tail XOR.

With the same stable release assembly command above, the bulk loop handles
32 bytes per branch on both targets. x86_64 uses two `movdqu` / `pxor` /
`movdqu` sequences; arm64 uses `ldp`, two `eor.16b` and `stp`. Neither
reads the destination nor tests capacity inside the loop. One odd block
uses the same operations outside the loop. This predicts less memory
traffic, not a CPU result. Repeat the four-case gate without changing it.

[Run 52646901835](https://github.com/mkusaka/ritsu/actions/runs/52646901835)
at `179e05df`, same comparison and 12 rounds, hosts 1–4:

| Case | 1 | 2 | 3 | 4 | Median CPU |
| --- | --- | --- | --- | --- | --- |
| WS 125 B | 1.1183/0.9989 | 1.1455/0.9982 | 1.0845/1.0033 | 1.0876/0.9960 | 1.1029 |
| WS 4 KiB | 1.0070/0.9980 | 1.0145/1.0010 | 1.0717/0.9992 | 1.0310/0.9977 | 1.0228 |
| WS 1 MiB | 0.9814/0.9847 | 1.0153/0.9810 | 1.0038/1.0006 | 0.9961/0.9983 | 0.9999 |
| Chunked | 0.9753/1.0058 | 0.9695/0.9967 | 0.8919/0.9860 | 0.8957/1.0077 | 0.9326 |

125 B fails everywhere despite 1238 → 1228 instructions on host 1. The
13 tail pushes each check capacity and publish length in x86_64 assembly.
Test a verified 16-byte stack buffer to replace them with one bounded copy.
This cannot directly fix aligned 4 KiB (2980 → 3205 instructions; median
passes but only two hosts ≤1.03). 1 MiB passes despite 362628 → 460493
instructions. Instruction count alone predicts neither result.

[Run 52650004640](https://github.com/mkusaka/ritsu/actions/runs/52650004640)
at `b78bdc10`, staged tail, same settings. All duplicate ratios are valid.

| Case | 1 | 2 | 3 | 4 | Median CPU | Hosts ≤1.03 |
| --- | --- | --- | --- | --- | --- | --- |
| WS 125 B | 1.0699/1.0036 | 1.0990/0.9872 | 1.1126/0.9964 | 1.0986/1.0013 | 1.0988 | 0 |
| WS 4 KiB | 1.0211/1.0017 | 1.0808/1.0079 | 1.0161/1.0064 | 1.0364/1.0004 | 1.0287 | 2 |
| WS 1 MiB | 1.0025/1.0018 | 1.0096/1.0005 | 0.9920/0.9966 | 0.9968/0.9972 | 0.9996 | 4 |
| Chunked | 0.9808/1.0044 | 0.8976/0.9935 | 0.9420/1.0010 | 0.9326/1.0008 | 0.9373 | 4 |

**Do not adopt as a gate pass.** Host 1 now executes 1179 instructions at
125 B against 1238, but scalar XOR into the stack and a 13-byte memcpy
remain. Removing per-byte capacity checks was insufficient. Aligned 4 KiB
skips the tail and still takes 3206 instructions against 2980 (+7.6%).
The isolated baseline also processes 32 bytes per branch on x86_64. The
whole receive benchmark does not separate code generation in context from
codec overhead; attribute neither miss solely to the tail. Next isolate
append from receive with matched aligned and unaligned lengths.
