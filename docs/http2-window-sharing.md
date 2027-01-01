# Sharing the HTTP/2 receive window

**Open.** The driver keeps 1 MiB of connection credit. One unread stream
holds at most its window of 65,535 bytes and stops nobody; 16 full ones and 16
bytes more do. One larger opening grant of 100 stream windows removes this. It
was implemented and proved, and it missed its [adoption gate](#gate-result)
under the rule fixed before the run, so it is not adopted.

## What ends a stall today

It depends on whether the holders' uploads have arrived whole.

**Unfinished uploads** are paced: a stream with no DATA for 30 s is cancelled
(`body_timeout`), whether its handler does not read or the connection has no
credit left for it. The streams that stopped first are cancelled first and their
bytes become credit again. A sibling that last sent later survives. One that has
sent nothing since the same instant, as a request opened together with the
holders, is cancelled with them. The refund also has to reach the peer before
the sibling's own deadline; that is not tested.

**Whole uploads** are not paced: END_STREAM ends the stall rule, so unread
bodies keep their credit until the handler reads or answers, or until the 300 s
stream age. The sibling that waits for the credit is unfinished and is cancelled
at 30 s instead. This is the worse case.

Both are [tested](../crates/ritsu-http-proto/src/h2/streams/tests.rs):
`stalled_holders_are_reset_first_and_a_later_sibling_survives` and
`unread_whole_uploads_keep_their_credit_and_the_sibling_is_cancelled`.
A longer `body_timeout` lengthens the first case only.

## Proposal

A receiver cannot reserve connection credit for a stream: the peer decides where
to spend it. A share per stream therefore holds only if the credit of all streams
together never exceeds the connection's. There are two ways to arrange that.

| | One larger grant | Floor per stream inside 1 MiB |
| --- | --- | --- |
| Rule | Connection credit = 100 × 65,535 | Streams start at a floor f. A stream that is read grows to 65,535 from a pool P, with 100 f + P at most 1 MiB, and returns it as its bytes are consumed |
| Held by unread streams, 99 parked | Up to 6,487,965 bytes, 396 pages of 16 KiB | Within 1 MiB, as today |
| Reader beside 99 parked | 65,536 bytes read ([test](#what-the-prototype-establishes)) | At least f per round trip by construction, not built or tested |
| Throughput | Same windows and batching. Extra WINDOW_UPDATE frames: 0 in the count test | With f = 4,096 and P = 638,976 ten streams at a time can have a full window. The others move 4 KiB per round trip, so a 16 KiB upload can take one round trip more. One more stream update per growth |
| [Server budget](#when-the-server-budget-is-full) of 512 MiB | 52 connections of 100 unread bodies fit, against 111 at 1 MiB | Unchanged |
| Work | One constant for the connection, the receive total in the Verus invariant | A SETTINGS value, per-stream grant accounting, connection refunds that are not held back by the 512 KiB batch while streams have more credit than the connection, and a new proof of that sum |

The floor is smaller in memory and larger in every other respect. Its f and P are
examples, not measured values. The larger grant was tried first, with the gate
below.

## Criteria set before the run

Compare the current 1 MiB with one 65,535-byte allowance per admitted
stream. Hold the stream window, update threshold and read schedule fixed.
Predict that 17 unread bodies can stop the control but not the candidate.
A smaller increase merely moves the cutoff. Returning connection credit on
receipt would separate the windows too, but would change refund accounting.

- Require an admitted reader to consume a full window and then another byte
  with 17 and with 99 parked siblings, without their help or a timeout.
  Assume a sending peer, available storage and service of reads and grants.
- Count retained body bytes and page charges, not RSS. Require bounded
  credit, unchanged allocation checks, no new public API or default and
  no extra WINDOW_UPDATE frames for the same successful transfers.
- Before adoption, pair 1 MiB uploads at concurrency 1 and 100 on stable
  Linux x64 and arm64 in Actions (five alternating pairs per host). Require
  correct byte counts, no resets, and median throughput at least 95% of
  control on each host and workload. Check p99 completion time first
  (at most 105% of control). Repeat if pair ratios straddle a limit;
  missing counters or inconsistent runs are inconclusive. Predict no speedup.

## Gate result

The grant of commit `e39e8ae2` (100 × 65,535, batching threshold and output cap
unchanged) against its base `eb32edff`, on GitHub-hosted x86-64 and ARM64
runners with Rust 1.101.0. [perf/h2_grant.py](../perf/h2_grant.py) fixed the
rule before the first run: one plain TCP connection, 2,000 uploads of 1 MiB a
sample, five alternating pairs on one host, and one repeat of the whole gate if
the pairs lie on both sides of a limit, with both medians then required within.
Runs 53217068380 and 53217513254, group `h2-grant` of the dissect workflow. All
80 samples were valid and every upload completed with the right length.

Median ratios candidate/control, first and second run:

| Host, streams | p99, at most 1.05 | Throughput, at least 0.95 |
| --- | --- | --- |
| x86-64, 1 | 0.986, 1.003 | 1.006, 1.024 |
| x86-64, 100 | 0.897, **1.064** | 1.136, 1.012 |
| ARM64, 1 | 1.020, 1.014 | 0.972, 0.978 |
| ARM64, 100 | 0.889, 0.901 | 1.061, 1.059 |

The x86-64 p99 at 100 streams misses in the second run: a miss under the fixed
rule. No slowdown is shown, as the first run had 0.897 for the same cell, and
single pairs on the x86-64 hosts ranged from 0.56 to 1.89 in p99. Each arm was
built once, although a build at another path has other bits. A new attempt
needs duplicate builds and more hosts, both fixed before its run. Both arms of
`h2-grant` are now 1 MiB, so it stops at its check of the opening credit: branch
from main and cherry-pick `e39e8ae2` and `87dbb5bf` first.

The grant passed its other conditions: 99 unread bodies left the hundredth
stream a full window and one byte more, and the Verus invariant held with a
receive total of its own. Commit `87dbb5bf` restores driver tests that
`e39e8ae2` had cut off by mistake.

## When the server budget is full

Held bytes are charged against 16 MiB per connection and 512 MiB per server. A
connection of 100 admitted requests without a body costs 3,736,452 bytes
(counted), so 143 of them fill the server. With 100 full stream windows it costs
10,224,516 bytes (counted with the grant): 52 fit. The test
`a_reader_keeps_its_window_beside_99_unread_bodies_and_their_pages_are_charged`
at `87dbb5bf` pins the 400 pages and the bound of 52. At 1 MiB the parked bodies add
65 pages, 4,801,412 bytes (calculated): 111 fit.

While the budget is full:

- new HTTP/1.1 and HTTP/2 connections are closed at setup;
- new HTTP/2 streams are refused (REFUSED_STREAM, which a client may retry), and
  before the peer has acknowledged SETTINGS the connection also sends GOAWAY;
- an upload that needs a page has its stream reset, an honest one too;
- a response that needs memory fails in its handler. Built-in replies still go.

Nothing latches. The charges return when the holders' handlers read or answer,
when their connections close, or at the 300 s stream age; new work is then
admitted again. So **about a hundred connections can already starve the server
for up to 300 s, and again after that**, if the application's handlers do not
read or answer. The grant would have lowered the number to 52.

Commit `b4371545` holds the counter-measure for the grant's share: a whole upload
is also cancelled after `body_timeout` without a read while its connection holds
more than 1 MiB of unread bytes. It needs no setting, leaves 1 MiB per
connection as today, and passed its test and the proofs. A handler that first
reads a whole upload more than 30 s after it arrived is then cancelled if its
connection holds more than 1 MiB unread. The rule left the tree with the grant.
It does nothing about requests whose handlers never answer. No rule
without a setting covers those short of cancelling handlers that are merely
slow; `protocol_budget` and `max_connections` are the existing controls.

## Where the stall comes from

[RFC 9113 §5.2](https://www.rfc-editor.org/rfc/rfc9113#section-5.2)
requires credit at both scopes for nonempty DATA. Keep processing control
frames even when DATA cannot advance. Under [§6.9](https://www.rfc-editor.org/rfc/rfc9113#section-6.9),
both windows start at 65,535 octets. SETTINGS_INITIAL_WINDOW_SIZE changes
stream windows only. A WINDOW_UPDATE on stream 0 increases the connection
window; the result must not exceed 2³¹−1. Padding counts, frame headers do
not. An empty END_STREAM can still pass at zero credit.

Ritsu [returns consumed bytes to both scopes](../crates/ritsu-http-proto/src/h2/streams/machine.rs).
Sixteen full bodies hold 1,048,560 bytes. Just 16 bytes on the seventeenth
leave no connection credit, even with a fresh stream window. Forcing a grant
cannot release unread content. A read, discard or cancellation (including a
[deadline](http2-design.md#driver-acceptance-tests)) can end that wait.

## What other receivers do

These are source comparisons, not peer tests. A larger shared pool delays
exhaustion; it does not reserve credit for an individual stream.

| Receiver and version | When credit returns | Implication for an unread body |
| --- | --- | --- |
| [nginx 1.26.3](https://github.com/nginx/nginx/blob/release-1.26.3/src/http/v2/ngx_http_v2.c#L962-L1029) | Refills the connection to the protocol maximum below one quarter on DATA receipt. [Stream buffering](https://github.com/nginx/nginx/blob/release-1.26.3/src/http/v2/ngx_http_v2.c#L3880-L3926) has its own policy. | Reads need not release connection credit. Storage must be bounded elsewhere. |
| [Rust h2, 2026-12-14](https://github.com/hyperium/h2/blob/39a3c7c3fc511db2a402f9c93a4b1877c3cf8933/src/proto/streams/recv.rs#L506-L560) | `release_capacity` restores both; closing recovers outstanding connection credit. The [server's connection window](https://github.com/hyperium/h2/blob/39a3c7c3fc511db2a402f9c93a4b1877c3cf8933/src/server.rs#L700-L735) defaults to 65,535, one stream window. | A retained body pins shared capacity; at the default one unread stream can take all of it. No share per stream. |
| [hyper 1.6.0](https://github.com/hyperium/hyper/blob/v1.6.0/src/proto/h2/server.rs#L37-L68) | Server starts with 1 MiB at each scope. [Polling Incoming](https://github.com/hyperium/hyper/blob/v1.6.0/src/body/incoming.rs#L235-L250) releases to h2 when yielding data. | One unpolled upload can fill the default pool; holding bytes after polling is different. |
| Go [x/net/http2, 2026-12-31](https://github.com/golang/net/blob/7da33bd95475ae6783a81c3e37e5f08ec81efd6f/http2/server.go#L2419-L2427) (the file used before Go 1.27) | `noteBodyRead` refunds the connection and a still-receiving stream; [server defaults](https://github.com/golang/net/blob/7da33bd95475ae6783a81c3e37e5f08ec81efd6f/http2/config.go#L104-L111) are 1 MiB for the connection and 1 MiB for each stream. | The same coupling, and one unread stream can take the whole connection window. |
| [nghttp2, 2026-12-29](https://github.com/nghttp2/nghttp2/blob/4d0725b62fd4c1b9d950340a5e469a8ffb44a671/lib/nghttp2_session.c#L5361-L5385) | Automatic connection updates follow receipt. In manual mode [`nghttp2_session_consume`](https://github.com/nghttp2/nghttp2/blob/4d0725b62fd4c1b9d950340a5e469a8ffb44a671/lib/nghttp2_session.c#L8300-L8332) covers both scopes, and each can be consumed alone. | The embedding can return connection credit on receipt; nghttp2 reserves no share. |
| [Envoy 1.33.0](https://github.com/envoyproxy/envoy/blob/v1.33.0/source/common/http/http2/codec_impl.cc#L1007-L1019) | Reports consumption to the adapter unless reads are disabled; [resumption](https://github.com/envoyproxy/envoy/blob/v1.33.0/source/common/http/http2/codec_impl.cc#L410-L430) reports accumulated bytes. | Backpressure can delay consumption reports. The codec alone does not establish the adapter's connection policy. |
| Chromium 131.0.6778.85 [session](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_session.cc#L2798-L2812) and [stream](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_stream.cc#L462-L490) | Both attach consumption callbacks to received buffers. [Discard also counts](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_session.cc#L3132-L3143). | Retained buffers matter, not just application reads. This is a client receiving responses. |

## What the prototype establishes

[Two unit tests](../crates/ritsu-http-proto/src/h2/streams/tests.rs) on base
`721df86a`, stable 1.101.0, macOS. Reproduce with:

```sh
cargo +stable test --locked -p ritsu-http-proto --features unstable-h2 --lib h2::streams::tests -- --nocapture
```

`unread_bodies_and_a_reading_sibling` fills each parked stream as far as
both windows permit, then runs the same reader. No parked stream releases
bytes. The reader consumes each delivery and selects due updates. With 99
parked, the connection hits zero after 65,535 reader bytes; the next byte
requires the connection refund. No timer advances.

| Connection credit | Parked | Bytes held by parked streams | Reader bytes consumed |
| ---: | ---: | ---: | ---: |
| 1,048,576 | 17 | 1,048,576 | 0 |
| 6,553,500 | 17 | 1,114,095 | 65,536 |
| 6,553,500 | 99 | 6,487,965 | 65,536 |

With [16 KiB pages](../crates/ritsu-http/src/h2/mail.rs) packed from an
empty queue these parked bodies would charge 65, 68 and 396 pages respectively.
All 100 full bodies would charge 400 pages (6.25 MiB). These are calculated
charges, not allocations observed by the tests. Partial reads, other queues
and headers also matter. The [16 MiB connection](../crates/ritsu-http/src/h2/ledger.rs)
and 512 MiB server budgets still apply; a failed reservation can reset a
stream. More credit can shift contention to other connections.

`upload_window_update_counts` interleaves 16 KiB DATA frames round-robin,
reads immediately and ends on the last frame. Counting nonzero selections
including the opening grant, both arms selected 3 connection + 31 stream
updates for one upload and 201 + 3,100 for 100 uploads: **zero extra**.
The connection batching threshold stays at 512 KiB. Driver scheduling and
forced flushes can change wire counts. Neither throughput nor p99 was timed
on this shared laptop. The [existing replay](../perf/h2-native.csv) has a
serial upload, not this paired experiment.

The test increases pending credit before the first grant. It exercises real
stream transitions, not sockets, the allocator or a proof. The [Verus
invariant](../crates/ritsu-http-proto/proofs/h2_streams.rs#L124-L126) fixes
receive credit at 1 MiB. Adoption needs a separate receive total in that
invariant and the history test, without raising the output cap or batching
threshold. This experiment does not guarantee fair peer scheduling.
