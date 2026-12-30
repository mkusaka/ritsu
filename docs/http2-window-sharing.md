# Sharing the HTTP/2 receive window

**Recommendation for the owner:** keep 1 MiB as the default while evaluating
one larger opening grant of 6,487,965 bytes (6,553,500 total). It lets a
reader finish a full stream window and start another even beside 99 unread
bodies. The price is up to 5,504,924 more bytes of outstanding body data
per connection. The prototype changes only a test fixture.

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
| [Rust h2 0.4.12](https://github.com/hyperium/h2/blob/v0.4.12/src/proto/streams/recv.rs#L373-L446) | `release_capacity` restores both; closing recovers outstanding connection credit. | A retained body can pin shared capacity. |
| [hyper 1.6.0](https://github.com/hyperium/hyper/blob/v1.6.0/src/proto/h2/server.rs#L37-L68) | Server starts with 1 MiB at each scope. [Polling Incoming](https://github.com/hyperium/hyper/blob/v1.6.0/src/body/incoming.rs#L235-L250) releases to h2 when yielding data. | One unpolled upload can fill the default pool; holding bytes after polling is different. |
| Go [x/net/http2 v0.35.0](https://github.com/golang/net/blob/v0.35.0/http2/server.go) | `noteBodyRead` refunds connection and still-receiving stream; [server defaults](https://github.com/golang/net/blob/v0.35.0/http2/config.go#L99-L109) are 1 MiB each. | The same coupling, with separate upload limits. |
| [nghttp2 1.64.0](https://github.com/nghttp2/nghttp2/blob/v1.64.0/lib/nghttp2_session.c#L5510-L5565) | Automatic updates track receipt. In manual mode [consume functions](https://github.com/nghttp2/nghttp2/blob/v1.64.0/lib/nghttp2_session.c#L8188-L8254) cover both scopes or either alone. | The embedding can separate connection receipt from application reads. |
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
