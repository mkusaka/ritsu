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
