# Bounded reads for plaintext uploads

The control is main at `aa667bd49ca78f7c19569d89e24928635fed32b5aba8b882d277f0d110b29901`.
The [stage 2 attribution](https://github.com/mkusaka/ritsu/blob/ab0f082fe23dec1376c4f08428e47835a38e98f78c6aa1f43c1cd2b9e097786d/docs/stage2-attribution.md#closed-uploads-on-arm64)
observed about 132 vs 3 TCP read attempts per checked plaintext HTTP/1.1
MiB and 66 vs 9.5 for WebSocket, on one ARM64 host. Those are not main
measurements. The equivalent TLS control had about 60 Ritsu and 76 Tokio
attempts, so plaintext counts do not motivate a TLS buffer change.

## Where the read size comes from

| Implementation and source | What applies here |
| --- | --- |
| [Hyper 1.13.1](https://github.com/hyperium/hyper/blob/v1.13.1/src/proto/h1/io.rs), `Buffered::poll_read_from_io`, `ReadStrategy::record` | The H1 read buffer starts at 8 KiB, doubles on a full read up to 417,792 bytes by default, and shrinks after two sufficiently short reads. The fixture's `check` walks and verifies `Incoming` frames; it never lends a large buffer. [TokioIo in hyper-util 0.1.22](https://docs.rs/crate/hyper-util/0.1.22/source/src/rt/tokio.rs) forwards Hyper's offered capacity to Tokio 1.55.0. A separate diagnostic caps Tokio's read slice at 8 KiB without changing the handler or executor. Hyper's `max_buf_size(8192)` alone was rejected for this intervention: it limits the reservation policy, while `poll_read_from_io` offers the spare capacity of its `BytesMut`. |
| [Tungstenite 0.30.0](https://github.com/snapview/tungstenite-rs/blob/v0.30.0/src/protocol/mod.rs), [frame codec](https://github.com/snapview/tungstenite-rs/blob/v0.30.0/src/protocol/frame/mod.rs) | The reference WebSocket has a 128 KiB default input buffer. The fixture checks the completed binary message, not its transport reads. |
| Go 1.24.0 [server](https://github.com/golang/go/blob/go1.24.0/src/net/http/server.go), [body](https://github.com/golang/go/blob/go1.24.0/src/net/http/transfer.go), [bufio.Reader](https://github.com/golang/go/blob/go1.24.0/src/bufio/bufio.go) | The connection uses a buffered reader; fixed request bodies put `io.LimitReader` in front of it. With no buffered bytes and a large caller slice, `bufio.Reader.Read` bypasses its internal buffer. The request-body limit remains in force on the direct path. |
| nginx 1.28.0 [request-body reader](https://github.com/nginx/nginx/blob/release-1.28.0/src/http/ngx_http_request_body.c), [core configuration](https://github.com/nginx/nginx/blob/release-1.28.0/src/http/ngx_http_core_module.c) | `client_body_buffer_size` defaults to two pages (usually 8 or 16 KiB); small known bodies can use a sized buffer. The read loop also caps `recv` by body bytes remaining, and can spill large buffered bodies to a file. It is not a general grow-until-full connection buffer. |
| Linux 6.12 [TCP receive](https://github.com/torvalds/linux/blob/v6.12/net/ipv4/tcp.c), `tcp_recvmsg_locked` | Ordinary nonblocking TCP reads can gather several queued packet buffers, up to the offered length. Without `MSG_WAITALL` there is no promise to fill it; no bytes ready means `EAGAIN`, and a read with partial progress can return short. The user-space cap is a ceiling, not the driver's receive window or the wire packet size. |

## Change and bounds

- HTTP/1.1 first consumes the verified buffered prefix as before. With no
  buffered input and more than 8 KiB of fixed-length body left and caller
  space available, it reads into the caller's slice (at most 64 KiB and
  never across the body end). `read_to_end` can only offer spare capacity
  it earned by collecting real bytes; a length announcement allocates
  nothing. The existing decoder commits the completed prefix before another
  suspension; EOF, count validation, cancellation, body accounting, rate
  allowance and trailer handling stay at their old boundaries. Chunked
  bodies and bounded drain keep the same refill. A larger HTTP connection
  buffer was not chosen: a caller can stop immediately after a short read.
- WebSocket asks for at most 16 KiB normally. An explicit receive may ask
  for up to 64 KiB (or the smaller configured maximum) only after a read of
  at least 16 KiB and only inside the remaining payload of an admitted data
  frame. Native byte streams advertise an append that holds no destination
  allocation while pending. Other streams, headers, controls, and blocked
  send read-ahead use ordinary reads. Slow/short reads switch back to the
  ordinary offer; a larger wire allocation covers only received bytes and
  is dropped on consumption or error, before the next input wait or message
  delivery. It can exist while a receive is cooperatively suspended with
  undecoded bytes; it cannot be pinned by declaring a length or by waiting
  for more bytes. It is bounded to a 64 KiB input offer, in addition to the
  existing decoded payload limit and at most 64 KiB cleared scratch per
  native worker instead of 16 KiB. Decoding still offers at most 16 KiB per
  step. Do not grow a generic pending `read_append` destination: its default
  implementation allocates the offered length before any bytes arrive.

The HTTP [framing proof](http-server-proof.md#from-bytes-to-end) and
[WebSocket codec and session links](websocket-proof.md#decoder-invariant-and-scope)
cover the unchanged parsing and the successful payload cuts. They trust the
ordered transport, `read_some`/`append_some` contracts, clock and scheduler;
none predicts syscall batching, elapsed time or allocator behavior.

## Criteria fixed before dispatch

Run `gh workflow run receive.yml --ref perf/upload-reads -f upload_base=aa667bd49ca78f7c19569d89e24928635fed32b5aba8b882d277f0d110b29901`.
Use two `ubuntu-24.04` and two `ubuntu-24.04-arm` hosts, physical server/client
separation, stable Rust 1.101.0, identical checked fixture and dependencies.
The native window uses five rotated rounds, 16 persistent lanes, the same
main binary started twice plus candidate and Tokio. Pair within round and
host. Keep rows only with exact payload/identity/reply/connection checks and
at most 90% client CPU. Require four common valid rounds per host and both
hosts of an architecture. Use trace windows separately: require at least
one MiB of TCP bytes per checked one-MiB upload and report attempts, bytes
per attempt and per positive return, and the receipt's full size histogram.
Failed and zero-byte attempts contribute no bytes. Run the fixed Hyper arm
only under tracing. Timing under `strace` is not native timing.

- **Predictions:** main has 110–160 H1 and 55–85 WS read attempts per MiB and
  the default Tokio arm uses less than a quarter as many. Capping Hyper at
  8 KiB brings its H1 count to at least 100. Candidate successful read size
  grows and attempts fall by at least 40% for H1 and 45% for WS. Chunked and
  TLS are negative controls, not adoption blockers for the syscall effect.
- **Adoption screen:** at least 5% less server CPU per checked 1 MiB upload
  for each protocol, on both architectures. No more than 5% higher p99 on
  those uploads or 5% higher CPU/p99 on 16 KiB uploads, streaming (16 KiB
  chunks in H1 and 16 KiB fragments in WS), TLS, small GET, small WS or downloads. If duplicate
  median spread exceeds 5%, or meets/exceeds the claimed effect, call the
  applicable comparison inconclusive. No new steady-state allocation or
  instruction work per small request; count Rust allocations/reallocations
  separately and report missing hardware instruction counts as inconclusive.
  No increase in held Rust heap per connection in the 32-peer idle and warmed
  census, or after a large message compared with the same number of warm
  connections on main, separating worker scratch from per-peer growth.
  Report RSS separately; it includes free allocator pages. No allowance for
  weaker framing, size bounds or timeout rules. Reproduce or leave open on
  a noisy or unavailable host instead of changing a threshold.

This branch is a pilot, not an adoption verdict. Read results with
`python3 perf/upload_reads.py --report path/to/samples.jsonl`; raw rows and
system/toolchain metadata are in the workflow artifacts. The limits above
also state what would rule out this approach. Independent review and any
qualification are separate from a pilot.
