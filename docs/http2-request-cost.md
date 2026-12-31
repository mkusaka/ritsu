# Native HTTP/2 request cost

## Criteria before counting

Compare cleartext native HTTP/2 with Hyper 1.13.1 / h2 0.4.21 over the
same one-worker Ritsu runtime and TCP sockets. A separate peer uses a
warmed TCP_NODELAY connection. The reference sets the native initial receive
windows (65,535 per stream and 1 MiB per connection); default native abuse,
assembly, header, queue and timing bounds remain in force. The peer checks
200, END_STREAM and exact response bytes; the handlers check the complete
upload. GET has one ordinary field (in addition to the pseudo-fields), or
30 distinct fields with equal-length values. Also count a 1 KiB response,
a 16 KiB upload, a GET/1 depth-32 train, and a 100-stream GET/1 burst on one
connection. A train or burst submits all requests before awaiting replies.

On Linux ARM64 in Docker, use ordinary release code with fixed ELF addresses
and unwind tables. Count only the server process's user-space instructions
with Callgrind. Compare 128/256/512 verified requests (400/800/1,600 for the
100-stream case); flag >5% disagreement between the early and late slopes.
Rank exclusive emitted functions; inlined work belongs to its emitted body,
and shared copy and allocator functions do not identify their callers.
Instructions exclude kernel work, time, and cache and branch costs. A drop in
a local function can identify redundant work without settling the total.

Look for repeated work on ordinary fields, assembly copies for unsplit
HEADERS, and repeated stream-accounting work. Do not weaken abuse, rapid-reset,
CONTINUATION, HPACK or window limits, change handler/reply retirement, or
infer a speedup from instruction counts. A cut that moves work must charge
both old and new paths. The unchanged peer and corpus tests, affected proofs
and the paired screen are separate evidence.

For adoption, use the same validity and paired thresholds as the HTTP/1
screen: three free Linux hosts per architecture, rotated arms, a matched
control, a byte-identical duplicate, actual main and Hyper on Ritsu. No
verdict with missing/invalid cells, client saturation or duplicate drift
(3% CPU/throughput or 5% p99). Require no control-relative regression of
that magnitude on any host, and a benefit of that magnitude in the same
cell on both architectures. Main and Hyper provide context, not substitutes
for the matched control. Report CPU/request, throughput and p99 in both
windowed and paced loads.

## Cut 1: decode complete HEADERS in place

An END_HEADERS on the opening HEADERS frame now assembles zero bytes instead
of copying the full compressed fragment into the connection's block buffer.
The decoder borrows exactly the codec's content slice. Fragmented heads still
copy each piece and decode the same concatenation, with the same 16
CONTINUATION and 65,536-byte limits. A complete block still performs the
stream ID, priority, stale-stream and admission checks in the same order.
The stream proof checks which bytes reach the decoder boundary; the HPACK
proof, not the stream proof's decoder model, checks the decoder itself.

## Cut 2: omit HTTP/1 wire bytes for an empty field list

The old response adapter constructed and discarded one HTTP/1 head and,
for a whole response without trailers, one HTTP/1 chunk terminator. An
empty field list cannot name a forbidden header and these calls supplied
no connection field. Skip the temporary head for that case, and return the
identical empty HPACK block for empty trailers (two throwaway serializations
to zero for an empty whole response, one to zero for a streaming head).
Nonempty lists still use the very same checked HTTP/1 path, and HPACK still
encodes all actual response fields, including the managed status, length and
Date. No mailbox, charge, finish or flush transition changes.

## Cut 3: stop at the only static entry for an ordinary field

RFC 7541 Appendix A repeats some pseudo-field names but no ordinary name.
After the first ordinary name match, the encoder emits the same indexed
field or literal with the same static name index. A nonempty `content-length`
therefore examines 28 entries instead of 61; `date` examines 33 instead of
61. Pseudo-fields keep searching for the exact value, as before. The
round-trip proof must still establish the original bound and representation
postconditions, including the never-index marker; a table test checks the
uniqueness assumption and representative wire encodings.

## Cut 4: validate stored HTTP/2 field values once

`fields::decode` and the packed header writer used the same text rule, so
ordinary values were scanned twice. Pseudo-fields and Cookie crumbs still
use the explicit HTTP/2 check because they bypass normal field insertion.
Other values pass through the unchanged checked insert (including trailers).
Uppercase names, leading and trailing whitespace, managed field restrictions,
content-length checking, sensitivity and refusal/HPACK order are unchanged.
The field test checks acceptance or stream rejection for every body octet
inside an ordinary value and a Cookie crumb.
