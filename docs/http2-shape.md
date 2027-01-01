# Native HTTP/2 field and selection experiments

**Five of six late instruction ratios are below 1.2 in the first replay and
by the median of three replays.** The 100-stream burst still costs 1.325×
Hyper/h2 in the first replay. Its excess above target is 2,875 instructions
per request. The [profile](#where-the-gap-remains) now points to allocation,
byte handling and driver work rather than grant searches. The train is close
to the line and one upload repeat misses it. Do not infer CPU or p99 from
these counts. The paired screen [52935601035](https://github.com/mkusaka/ritsu/actions/runs/52935601035)
gave no verdict, and [52976756504](https://github.com/mkusaka/ritsu/actions/runs/52976756504)
failed its original rule on ARM64 reply1k-paced CPU/request and post16k-paced
p99. The [revised rule](https://github.com/mkusaka/ritsu/blob/2841a283158fec363b2616172795ea362354d1d5fc13accfec3a8234296c8860/docs/http2-measure.md#rules)
has an estimated 90% detection threshold of 10% for p99 losses. Run
[53044209220](https://github.com/mkusaka/ritsu/actions/runs/53044209220) passed 27
of 30 cells, missed none, and left all three burst100-paced metrics undecided
with 19 of 25 valid ARM64 hosts. The
[repeat](https://github.com/mkusaka/ritsu/actions/runs/53089023203) will be judged
together with the first run.

## Criteria before counting

Keep `e888620e` as the control. Use the [same six cases, slope checks and
paired adoption criteria](http2-request-cost.md#criteria-before-counting).
Target at most 1.2 times Hyper/h2 on Ritsu in **each** case. The following
are predictions in thousands of late server instructions per verified
request, not measurements or promotion thresholds. Charge the entire server,
including moved work. Flag early/late drift above 5%.

| Case | Control (previous replay) | A | A+B | 1.2 × previous reference |
| --- | ---: | ---: | ---: | ---: |
| GET 1 | 37.9 | 35 | 35 | 35.1 |
| GET 30 | 97.1 | 65 | 65 | 59.4 |
| Reply 1 KiB | 42.3 | 39 | 39 | 41.0 |
| POST 16 KiB | 52.2 | 49 | 49 | 51.9 |
| Train 32 | 37.4 | 34 | 30 | 27.7 |
| Burst 100 | 62.3 (unstable) | 59 | 35 | 27.6 |

## A: packed decode

Reuse the HTTP/1 length prefix and a connection scratch arena with checked
spans. Copy the validated regular run once into an exactly sized message,
not through owned name/value pairs and another mailbox clone. Retain the
owned codec API for callers that ask for it. Keep dynamic bytes separate
from the message so eviction cannot invalidate a decoded reference. As in
QPACK, charge the decoded length including 32 bytes **per occurrence**
before storing, never reserve a wire-supplied length. Reject this design
if the 30-field allocator and second-writer costs do not fall together.

Try to break it with the 101st field, 8193-byte payloads, repeated indexed
fields, Huffman expansion, trailers, a name evicted by its own insertion,
shrink then grow, empty fields, malformed pseudo-fields, Cookie joins and
never-index marks. Complete HPACK even for HTTP errors and refused streams;
keep the 16-fragment continuation limit, compressed cap, timeouts, reset
buckets and poison-on-codec-error rule. No arena per idle stream. Bound
retained scratch independently of the number of messages. Do not change
handler or receipt lifetimes to make an allocation disappear.

### Storage and trust

`Arena::store` writes the 12-byte prefix and payload after `charge` succeeds.
A prefix costs 20 bytes less than the field charge, so even the last end
fits in 16 bits. The decoded list uses at most 100 eight-byte spans. Table
insertion shifts offsets, not payloads. Above 8 KiB of table log space,
copy just the surviving newest-first prefix into a spare arena and swap.
Both logs reuse capacity. The active charge remains at most 4,096, even
when a name is evicted by its own insertion. An over-limit insert empties
the table; old log bytes cannot be looked up. This is not secure erasure.

No decoder heap before the first complete block. During use, budget for a
64 KiB decoded log and two 8 KiB table logs plus span arrays and vector
slack, not a 64 KiB reservation for each stream. Under stable's doubling
policy the three byte buffers retain less than 160 KiB combined. The
[connection allowance](http2-api.md) already includes 256 KiB for decode.
Each published list allocates one compact field and URI buffer; the private
URI suffix is never cloned into mutable `Headers`. The unstable HTTP/2 and
HTTP/3 request type returns borrowed `scheme()`, `authority()`, `target()`
and `headers()`; the service API is unchanged. Extension methods and explicit
sensitivity marks still use the shared HTTP types' separate ownership.
The low-level `Decoder::decode` still returns owned fields when requested.
These exceptions matter for allocation claims beyond the six cases.

The [codec proof](hpack-proof.md) covers the stored octets and flag, not
HTTP validation, mailbox accounting or allocator behavior. The stream proof
still takes a decoder result at the original complete-block boundary.

## B: ready rows

[h2 0.4.21 Store and Queue](https://docs.rs/crate/h2/0.4.21/source/src/proto/streams/store.rs)
separate identity from queue links. [nghttp2 and QUICHE](research-http2.md)
defer blocked DATA and schedule writable IDs. Use the existing driver
collection pass to index candidates, not a new shared queue. Within one
output batch the row indices are stable. Seek cyclically after the last
winner, try stream grants only after DATA or consumption, and keep the
connection grant separate. Reject if grant probes or rotations still scale
with idle siblings per selection.

Refute with a reset between writes, removed first and middle rows, a late
receipt, padding with no body, zero and negative windows, connection-only
updates, a failed gather, same-stream pairs and continuously ready siblings.
A grant hint never confers credit. Only the existing debit and grant rules
can spend it. The 32-operation and byte budgets, control alternation, peer
abuse limits and covering flush must survive. Do not assume the driver has
only 100 rows: a protocol ID can retire before its driver's join or flush.

### Index and selection rules

A tree map looked attractive, but the available Verus `get` contract could
not discharge the existing `no_unwind` obligation. Instead, append one byte
per admission in increasing wire-ID order. Each byte addresses the dense
protocol table. Binary search takes at most seven probes for 100 live IDs;
the connection epoch still has to match. On swap removal, update the old
tail's slot and erase the removed ID's byte. This moves at most 99 index
bytes, not 99 stream records. The [stream proof](http2-proof.md) checks
coverage, bounds, strict ID order, lookup, swap repair and the original
credit and stale-key contracts. This is not a proof of driver scheduling.

Only DATA (including padding) and release can make a stream grant newly
due. Preserve the DATA stall indication across a write stall, mark nonzero
consumption for recheck and clear the hint on examination. A connection
grant still runs first, after control arbitration. A missed hint cannot be
inferred from a zero count: the padding, coalescing and stall tests matter.
Only `grant_coalesced` can transfer credit. SETTINGS and WINDOW_UPDATE affect
send capacity; the next collect indexes commands anew. Within a write turn
send windows only shrink, so a zero-credit payload can wait until then.

The existing collect pass builds a 128-bit ready mask, with a tree set for
higher driver indices. Seeking a candidate is constant inside the mask,
logarithmic outside it. A cursor starts at row zero and visits the next
candidate, wrapping exactly once. A failed bulk gather leaves the cursor
at the predecessor; a pair cannot skip a smaller ready frame. Re-index a
returned partial command after write. Apply one physical rotation before
receipts, so reset, removal and admission see the old cyclic order. The
indices do not survive the turn. The sparse-lap test compares against the
full rotation order through 301 rows. No persistent driver queue or new
notification contract is needed.

These are lookup and candidate bounds, **not** a logarithmic bound on a
whole driver turn. Collection, expiry, receipt and route lookups still
visit rows; failed candidates can require more than one probe. The index
shifts on removal and the one final rotation are bounded moves, not free.
On the tested 64-bit build `Streams` is 336 bytes after A and 360 after B
(376 previously); a protocol row stays 112. A connection with no admitted
streams has no directory allocation; the first admission reserves 100
bytes. The mask is turn-local. A retained driver row adds a grant flag,
not a per-stream allocation.

### First B replay and one follow-up

The first B build wrote a membership bit on every row during collection,
even when clearing an already empty bit. Late counts in the table's order
were 34,798 / 57,217 / 38,790 / 50,302 / 28,089 / 32,392. The last two
were 1.212× and 1.408× the matched reference. The upload and burst slopes
differed by over 5% between intervals. `Ready::set` alone accounted
for 351 and 804 instructions in those two cases. During collection the set
starts empty and a retired row is not entered, so a position cannot have
been set before it is visited. Try inserting only candidates in that pass;
expect fewer instructions in `set`, not necessarily in the whole server.
During writes continue to clear old bits as well as set new ones.

## Server instruction results

Use the [reproduction commands and fixture](http2-request-cost.md#reproduce-and-decide)
with native control `e888620e`, A `1da34914` and A+B `d7e00b69`. Use the
control binary in `ritsu` mode for Hyper/h2. One Linux ARM64 Docker guest,
Rust 1.101.0, Valgrind 3.24.0, locked release build, static relocation and
unwind tables. A was counted before a proof-only visibility repair; the
repair has no compiled code. Server-only Callgrind Ir per verified request,
early → late (128/256/512 requests, or 400/800/1,600 for burst). `*` marks
over 5% slope disagreement. Ratios use unrounded late slopes.

| Case | Hyper/h2 | Native control | A | A+B | A+B / h2 | vs native control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| GET 1 | 29,212 → 29,078 | 37,618 → 37,793 | 33,931 → 34,235 | 34,996 → 34,522 | 1.187 | −8.7% |
| GET 30 | 49,592 → 49,419 | 96,921 → 96,879 | 57,366 → 57,187 | 57,549 → 57,146 | 1.156 | −41.0% |
| Reply 1 KiB | 33,867 → 34,095 | 41,515 → 41,000 | 38,934 → 38,244 | 38,960 → 38,430 | 1.127 | −6.3% |
| POST 16 KiB | 43,023 → 43,093 | 50,932 → 53,162 | 48,223 → 48,470 | 48,598 → 49,652 | 1.152 | −6.6% |
| Train 32 | 22,855 → 23,182 | 37,224 → 38,284 | 31,680 → 34,167* | 28,189 → 27,535 | 1.188 | −28.1% |
| Burst 100 | 22,925 → 23,001 | 58,995 → 51,816* | 56,945 → 50,937* | 30,577 → 30,477 | **1.325** | −41.2%* |

Two more runs of the same binaries, reference first then candidate first,
give the following late ratios. These are sensitivity checks on the same
host, not independent timing hosts. The first run stays in the table above.

| Case | Repeat 2 | Repeat 3 | Median of three | First run early ratio |
| --- | ---: | ---: | ---: | ---: |
| GET 1 | 1.190 | 1.181 | 1.187 | 1.198 |
| GET 30 | 1.158 | 1.156 | 1.156 | 1.160 |
| Reply 1 KiB | 1.133 | 1.137 | 1.133 | 1.150 |
| POST 16 KiB | 1.224* | 1.141 | 1.152 | 1.130 |
| Train 32 | 1.198 | 1.182 | 1.188 | 1.233 |
| Burst 100 | 1.388 | 1.318 | 1.325 | 1.334 |

The train clears the late threshold by only 39–408 instructions, and its
early ratios are 1.2334, 1.2228 and 1.2003. GET 1 reaches 1.2012 early in
repeat 2. The second POST costs 53,204 vs 43,459 late, 1,053 over target;
its early ratio is 1.146. Compared with the first native POST, `step` rises
342, `Instant::now` plus `elapsed` 311, `Signal::transition` 152 and
`read_into` 135. The fixture's `bcmp` is unchanged at 5,454. This suggests
extra poll and readiness work, not a new body comparison. The count does
not establish what changed the poll boundaries.

## Where the gap remains

Change in exclusive Ir/request, final native minus Hyper/h2, first late
slopes. Sum emitted variants after removing a trailing apostrophe and digits.
Allocator = `malloc`, `_int_malloc`, `free`, `_int_free_chunk`. Memory =
`__GI_memcpy`, `__GI_memmove`, `__memset_zva64`, `bcmp`. UTF-8 =
`core::str::converts::from_utf8`. Signal = Ritsu `Signal::transition`.
Clock = `std::time::Instant::{now,elapsed}`. Other is the signed sum of all
remaining bodies, including inlined work. Each profile's exclusive counts
sum to its trace total before rounding.

| Case | Allocator | Memory | UTF-8 | Signal | Clock | Other | Total gap |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GET 1 | 1,896 | 80 | 974 | 458 | 529 | 1,508 | 5,444 |
| GET 30 | 1,732 | 1,574 | 3,846 | 449 | 534 | −408 | 7,727 |
| Reply 1 KiB | 1,732 | −60 | 1,309 | 405 | 484 | 464 | 4,335 |
| POST 16 KiB | 1,619 | −400 | 1,549 | 503 | 641 | 2,647 | 6,559 |
| Train 32 | 2,110 | 969 | 974 | 280 | 332 | −311 | 4,353 |
| Burst 100 | 2,405 | 1,095 | 1,094 | 257 | 329 | 2,296 | 7,476 |

- **Fields.** At 30 fields the four native allocator bodies fall from 31,323
  to 3,184 with A, unchanged with B. The same bodies cost 3,185 on GET 1.
  Lookup, storing spans, field checks and publishing the compact buffer
  still cost work: `Arena::store` is 5,817 and `Headers::from_hpack` 7,163
  on GET 30. Unlike sharing byte slices, this design copies out of reusable
  storage and exposes checked text. UTF-8 costs increase rather than vanish;
  URI accessors also check their suffix. The reference uses typed fields,
  `Bytes` and `HeaderMap` with different limits.
- **Selection.** In the burst `grant_coalesced` plus `credit::grant` costs
  10,712 → 13,686 → 72. `Driver::select`, `Ready` and row-deque rotation
  bodies together cost 4,845 → 5,276 → 348. `memmove` falls 2,747 → 260
  between control and final. Skipping empty membership writes cuts
  `Ready::set` from 804 to 39 and `step` from 2,566 to 1,647 vs first B;
  train `set` falls 351 → 38. Scheduling variation affects these deltas.
- **Burst residual.** Native uses 30,477 against a 27,602 budget. On the
  other two passes the excess is 4,308 and 2,712. The four allocator
  bodies alone account for 2,405 / 2,638 / 2,405 of the respective gaps
  to parity. The native path still owns a mailbox, commands, compact
  request and handler lifecycle. The memory and UTF-8 deltas add about
  2,189 on the first pass. In the 2,296 net other instructions, the native
  driver still pays 1,647 in `step`, 357 in `tick_with`, 354 in `consume`
  and 262 in `Mail::take_dirty`, against different reference scheduling
  and bookkeeping. Both arms use Ritsu, not the same notification and
  receipt contract. These symbols locate costs, not exact call-site or
  allocation counts; they are not all removable. Measure allocation sites
  and row visits next, without changing handler or flush retirement.

## Verification

`bash scripts/check.sh affected` passed with matching cached inputs reused.
Verus checked HPACK, stream and output roots (127, 145 and 372 verified,
respectively); the nested QPACK and HTTP/3 roots also passed their gates.
The initial tree lookup and oversized inline decoder were discarded, not
excused by weakening the unwind or layout checks. Stable targeted tests
passed: 70 protocol HTTP/2 units, 2 corpus tests, 15 HTTP/2 clients, 5 shared
HTTP/3 field tests, 79 HTTP driver units, 1 memory test and 84 compatibility
tests. `scripts/h2spec.py` separately exercised the ignored listener: 139/146
passed, all seven documented differences matched, no skips, and the live
6.3/2 check passed. These are not a clean 146/146 or a general proof of
interoperability. Clippy with warnings denied and workspace formatting
passed. Full suites, Miri and soaks remain separate from this check.

The first review found that `scripts/streams-control.sh` stopped at the lookup
negative control: the binary search already proved the ID, so the original
mutation changed nothing and the following 21 rules and 5 controls did not run.
The mutation now breaks the search; all 47 wrong rules and 5 controls were rejected.

A five-minute `h2_driver` fuzz run timed out after 19,065 inputs. The input took
246,500 polls before and after the redesign and 0.15 s without instrumentation.
The [scripted peer](ci.md#current-fuzz-targets), not the redesign, accounted
for the poll count.

### Comparison with the code before both changes

A later review ran both versions on the same inputs. This is a comparison on
samples, not a proof of equality.

- **Protocol.** 1.2 million random connections (42 million steps) gave the same
  actions, fields, sensitivity marks, windows and errors. They mix table size
  changes, evicted names, repeated indices, joined cookies, fragments, resets
  with new streams in one read, and up to 100 streams.
- **Driver.** The scripted peer of the fuzz target gave the same frames in the
  same order and as many polls for 60,019 inputs. Field blocks were compared by
  length only, because they hold the date.

The comparison notices three planted scheduling faults that no test saw: a small
batch that costs the next large body its turn, a refilled row that is not
entered again, and a rotation after the receipts. A lost hint for a window that
padding alone has used up escaped both. Tests in
[pipeline.rs](../crates/ritsu-http/src/h2/pipeline.rs) and
[acceptance.rs](../crates/ritsu-http/src/h2/acceptance.rs) now fail for all four.
The bound of 160 KiB on retained decoder bytes also has a test, with blocks that
double each buffer just before it is full.
