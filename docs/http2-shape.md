# Native HTTP/2 field and selection experiments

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
were 1.212× and 1.408× the matched reference. `Ready::set` alone accounted
for 351 and 804 instructions in those two cases. During collection the set
starts empty and a retired row is not entered, so a position cannot have
been set before it is visited. Try inserting only candidates in that pass;
expect fewer instructions in `set`, not necessarily in the whole server.
During writes continue to clear old bits as well as set new ones.
