# HTTP/3 on Ritsu workers

**Yes for a loopback exchange. After HTTP/2, try an opt-in Quinn adapter in
ritsu-compat, not a new QUIC stack.** Leave it out of shipped crates for now.
The trial needs no new Ritsu API. The main obstacle to serving untrusted traffic
is admission: Quinn assumes spawning a driver succeeds, while a bounded Ritsu
worker can refuse it. A transport rewrite would still need that policy, plus
loss recovery, congestion control, migration and packet protection.

## What passed

On arm64 macOS, stable Rust 1.101.0, Ritsu base `9f83223e`, run from the root:

```sh
cd perf/http3
cargo +stable test --locked -p http3-trial --test loopback -- --nocapture
cargo +stable tree --locked -e features -i tokio
```

```text
server: POST 1048576 bytes verified, FIN
client: 200 1048576 bytes verified, FIN
GOAWAY, H3_NO_ERROR, both endpoints idle
test loopback ... ok
```

The [test](../perf/http3/tests/loopback.rs) runs both peers and Quinn drivers
on a two-worker Ritsu runtime. It uses IPv4 loopback, TLS 1.3 with ALPN `h3`
and an ephemeral certificate trusted only by the client. Each receiver checks
every byte against a different pattern and checks EOF. Only after the response
does the client send GOAWAY. The server checks that accept ends with no second
request; the client checks the close code. A deadline fails a stalled test.
Quinn has no default runtime here. Tokio 1.55.1 is present with `default` and
`sync` only, not `rt`, `net` or `time`. No Tokio runtime runs.

This is one same-stack test, not a proof, interoperability result or performance
measurement. It does not force send backpressure, packet loss, migration,
timer races, concurrent requests or overload. A real client must keep polling
the h3 control driver during requests, not just at shutdown as here.

## Where the adapter fits

[ritsu-compat](../crates/ritsu-compat/src/lib.rs) adapts byte streams and
provides hyper's executor and timer, not Quinn's traits. There is no stream
conversion to do: h3-quinn bridges h3 to QUIC streams. The trial implements
[Quinn's runtime contracts](https://docs.rs/quinn/0.11.12/quinn/trait.Runtime.html)
directly, following the [hyper timer](../crates/ritsu-compat/src/hyper.rs)
and Quinn's `src/runtime/async_io.rs` as references.

| Quinn needs | Ritsu today and smallest remedy |
| --- | --- |
| `now`, `new_timer`, `AsyncTimer::poll/reset` | Use monotonic `Instant` and `Timer::at/set_at`. Latch completion until reset: a Ritsu timer alone returns to pending. |
| `spawn` with no error return | `Spawner::spawn` returns a result; detach accepted drivers or dropping the handle cancels them. The test fails on refusal. Before shipping, reserve bounded driver capacity before accepting work, track driver exit and drain on shutdown. Do not silently discard a refused future. If capacity cannot be guaranteed, defer the feature. |
| `wrap_udp_socket`, `AsyncUdpSocket` | Ritsu's `UdpSocket` sends and receives payloads and addresses, not ancillary data. Wrap the supplied nonblocking standard socket in `io::Async` instead. Keep one `PollState` for the endpoint reader across `poll_read_with` calls and one independent `writable()` wait per `UdpPoller` after `WouldBlock`. |
| UDP metadata and batching | Use Quinn's re-export of quinn-udp on that same socket. Pass `Transmit` and `RecvMeta` through, including source/destination information, ECN marks and receive stride. Forward current GSO send and GRO receive segment limits and `may_fragment`; do not assume a batch is one datagram or hard-code MTU discovery. |

Ritsu uses kqueue on macOS and epoll on Linux. quinn-udp 0.5.16's Unix
backend can batch Apple sends with `sendmsg_x` under `apple_fast`; this is
not Linux UDP segmentation. Linux can probe GSO and enable GRO when supported;
allow single-segment fallback. Other Ritsu targets use async-io readiness;
Windows has a separate Winsock ancillary-data path. ECN depends on socket and
path support. Only macOS was run; no offload or ECN negotiation was verified.

## Limits a server still needs

These are protocol and pinned-source observations, not attacks tested here. The
[design review](security-design.md#http3-through-quinn) lists what else to settle.

| Pressure | Library boundary | Server responsibility |
| --- | --- | --- |
| Reflection before address validation ([RFC 9000 §8](https://www.rfc-editor.org/rfc/rfc9000#section-8)) | quinn-proto `connection/paths.rs` checks the three-times-received byte budget on unvalidated paths. Quinn exposes validation state and Retry. | Require Retry when appropriate before expensive work. Cap handshake rate, outstanding handshakes, bytes and lifetime; the ratio is not a CPU or aggregate traffic limit. |
| Connection IDs and connection floods (§5.1) | quinn-proto limits active IDs per connection (`CidQueue` length 5, local issuance capped at 8 and by peer credit). `ServerConfig` defaults allow 65,536 pending incoming connections and 100 MiB total incoming buffering. | Lower pending and buffer limits to a deployment budget. Limit new connections and churn by source and globally, cap live connections and expire idle state. Pending limits do not cover admitted connections. |
| Stream floods and rapid resets (§4.6) | Quinn enforces stream credit (default 100 each for bidirectional and unidirectional streams) and byte windows. h3 handles request and critical stream rules. | Set smaller windows and concurrency while allowing control and QPACK streams. Bound opens/resets per interval, active handlers, queued work, body bytes and deadlines. Recycled credit is not a rate limit. |
| QPACK blocking ([RFC 9204 §2.1.2](https://www.rfc-editor.org/rfc/rfc9204#section-2.1.2)) | h3 0.0.9 uses stateless header encoding and decoding (`server/request.rs`, `server/stream.rs`); no waiting for dynamic inserts is needed. The field section limit defaults to `VarInt::MAX`. | Set `max_field_section_size`, bound buffered bytes and header time separately. Keep dynamic capacity and blocked streams at zero; revisit both limits and cancellation if codec support changes. |

## Dependency cost and trust

The independent [manifest](../perf/http3/Cargo.toml) pins direct registry
versions. The [lock](../perf/http3/Cargo.lock) contains 119 registry packages
across targets, including certificate generation for the test. No dependency
was added to a shipped crate. The trial lock passed cargo-deny 0.22.3 with
[the repository flags](../scripts/deny.sh) and unchanged `deny.toml`:
advisories, bans, licenses and sources all OK at the time of the run.
That is not a security review.

| Locked source | Rust lines | Lines containing `unsafe` |
| --- | ---: | ---: |
| quinn 0.11.12 | 5,703 | 5 (tests) |
| quinn-proto 0.11.19 | 31,209 | 5 |
| quinn-udp 0.5.16 | 2,337 | 69 |
| h3 0.0.9 | 20,590 | 1 |
| h3-quinn 0.0.12 | 709 | 0 |
| rustls 0.23.49 | 49,676 | 5 |
| ring 0.17.14 | 24,681 | 230 |
| All 86 registry packages in the macOS graph | 934,298 | 6,221 |

Method: in `perf/http3`, use `cargo +stable metadata --locked --format-version 1
--filter-platform aarch64-apple-darwin`. For packages with a registry source,
count `splitlines()` in `src/**/*.rs` beside each manifest and count lines
matching `\bunsafe\b`. Includes comments, tests, unused features and other
platform branches; excludes native code, build scripts and generated output.
These are review-surface counts, not linked size, incremental cost or numbers
of unsafe blocks. The test forbids unsafe Rust; it still trusts the OS, socket
control-message code, unchecked varint conversions and cryptographic libraries.
The loopback ring provider lacks post-quantum exchange; do not infer a shipped
TLS provider choice from it.
