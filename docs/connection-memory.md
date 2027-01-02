# Idle connection memory

**Keep 18 KiB for now.** The 17 KiB TLS window passed the allocation screen
on both cores. It saves 1,024 bytes per connection but has not passed the
multi-host latency screen. The larger question is why the adapter needs a
second input window alongside rustls at all. The [follow-up](tls-idle.md)
explains the transport read savings and tests a shorter private window. See
[held HTTPS](https-memory.md) for the composed HTTP/TLS allocation census
before HTTP, after a small request and after bulk uploads.

## Linux replacement census

[Run 52845615067](https://github.com/mkusaka/ritsu/actions/runs/52845615067)
is a separate multi-connection hold/drain census, not a repeat of the local
allocation histogram below. [Both completed ARM64 hosts](screen-reading.md#connection-memory-cleanup-and-retention-are-different)
returned native objects at 2 and 8 workers, but the second drain retained
more RSS. Host 3 and the bounded-overload and trivial-task gates have no
verdict from these artifacts.

## Live bytes / allocations for one more server connection

Official stable 1.101.0, release, macOS arm64, one host, base `721df86a`.
These are exact counts for the indicated warm observation, not universal
constants. A dash is zero separate allocations. Each allocation belongs to
one column only. Frame is the boxed connection future, including inline
parser, timer and I/O state. State is the remaining protocol heap: parser,
queues, cancellation and waits for HTTP/WS, session and adapter for TLS,
and the read wait for TCP. Reg is socket construction; task includes the
runtime's allocations outside protocol polling. Timer controls below.

| Stack | Case | Task | Reg | Frame | Read | Write | State | Total | Matches / 22 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Current | TCP | 552/7 | 320/1 | 480/1 | – | – | 64/1 | 1416/10 | 18 |
| Proto | TCP | 216/1 | 80/1 | 112/1 | – | – | 64/1 | 472/4 | 21 |
| Tokio | TCP | 256/1 | 256/1 | 64/1 | – | – | 64/1 | 640/4 | 22 |
| Current | H1 | 680/9 | 320/1 | 1648/1 | 35/1 | 144/1 | 1544/11 | 4371/24 | 14 |
| Proto | H1 | 280/2 | 80/1 | 1280/1 | 35/1 | 144/1 | 1512/11 | 3331/17 | 18 |
| Tokio | H1 | 320/2 | 256/1 | 728/1 | 8192/1 | 8192/1 | 155/5 | 17843/11 | 22 |
| Current | H2 | 680/9 | 320/1 | 4016/1 | 16393/2 | 5152/2 | 2080/16 | 28641/31 | 16 |
| Proto | H2 | 280/2 | 80/1 | 3920/1 | 16393/2 | 5152/2 | 1888/14 | 27713/22 | 18 |
| Tokio | H2 | 320/2 | 256/1 | 1608/1 | 8192/1 | 16384/1 | 5000/7 | 31760/13 | 22 |
| Current | TLS | 680/9 | 320/1 | 7664/1 | 22528/2 | 1679/1 | 3530/22 | 36401/36 | 19 |
| Proto | TLS | 280/2 | 80/1 | 6856/1 | 22528/2 | 1679/1 | 3506/22 | 34929/29 | 21 |
| Tokio | TLS | 320/2 | 256/1 | 2496/1 | 4096/1 | – | 1609/14 | 8777/19 | 22 |
| Current | WS | 552/7 | 320/1 | 1888/1 | – | – | 64/1 | 2824/10 | 16 |
| Proto | WS | 216/1 | 80/1 | 1464/1 | – | – | 64/1 | 1824/4 | 18 |
| Tokio | WS | 256/1 | 256/1 | 672/1 | 131072/1 | – | 192/3 | 132448/7 | 22 |

The prototype core uses fewer bytes in every pair, but cannot erase the
protocol costs. Both Ritsu stacks use fewer bytes than hyper for H1 and H2
with **more** live blocks. Both use about four times the TLS bytes of
tokio-rustls. The WS difference is mostly tungstenite's default read size,
not a property of Tokio. TCP changes rank with the core.

| 60 s timer instead of read | Task | Reg | Frame including timer | Dedicated timer blocks outside frame | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| Current | 552/7 | 320/1 | 232/1 | 0/0 | 1104/9 |
| Proto | 216/1 | 80/1 | 168/1 | 0/0 | 464/3 |
| Tokio | 320/2 | 256/1 | 184/1 | 0/0 | 760/4 |

The control polls the same sleep used by the Ritsu protocols on each core,
not a second per-connection watchdog. The [timer](../crates/ritsu/src/io/time.rs)
is inline and enrols in shared storage. Zero is the separate allocation
count during that warm poll, **not** zero bytes for deadlines or a claim
that timer table growth is free. The frame cannot be split additively by
field: the compiler reuses space across suspension points.

## Screen fixed before counting

Measure live Rust allocation requests (bytes and blocks, not RSS) on official
stable after warming shared tables. Compare a parked read, a completed H1 GET,
H2 with settings exchanged and no streams, a completed TLS handshake waiting
for more plaintext and an upgraded WebSocket waiting for a frame. Compare both
cores with Tokio and its protocol stack. Separate shared capacity steps from
repeatable marginal cost. Require three matching warm observations per row;
inconsistent counts are inconclusive, not evidence of a saving.

Try a 17 instead of 18 KiB TLS receive window: still fits one maximum TLS 1.3
ciphertext record plus header. Predict 1,024 fewer bytes, unchanged block
count. Screen in only if both cores save at least 512 bytes, pass integrity
checks, add no copy step and do not increase allocation or reallocation calls
on a busy sequence of small and full records. Reject a change that needs a new
buffer lifecycle. Keep the control by default: adoption additionally requires
paired Linux x64 and ARM runs on several hosts, no more than 3% worse CPU,
p99 or blocked-worker help, and review of fragmentation and TLS 1.2. Local
counts cannot establish those conditions.

## What can go away while a socket sleeps?

The [baseline](../perf/baseline/src/bin/counts.rs) already measures aggregate
used and new H1 connections and idle WebSockets. Decisions 0086 and 0091
already traded an input copy for lower retention. The [H2 budget](http2-api.md#connection-memory)
is an admission bound, not an observation of allocated storage. Here the unit
is one more live server connection, not a request, a limit or an RSS slope.

- [Go 1.24 netpoll](https://github.com/golang/go/blob/go1.24.0/src/runtime/netpoll.go)
  parks a reader or writer on a poll descriptor. A shared poller does not
  remove the descriptor or suspended computation. Count both, separately.
- [nginx keep-alive](https://nginx.googlesource.com/nginx/+/c15717285d2157a603bb1b130b26d7baa549be7e/src/http/ngx_http_request.c)
  can free an empty request buffer and recreate it on the next read. That
  fails the busy allocation rule if applied at each request boundary.
  [Envoy 1.33](https://github.com/envoyproxy/envoy/blob/v1.33.0/source/common/buffer/buffer_impl.cc)
  drains slices; a retained tail and an empty queue need not cost the same.
- [workerd WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
  separates socket lifetime from resident application state. A generic Rust
  future has no equivalent reconstruction contract. [PostgreSQL idle sessions](https://blog.anarazel.de/2020/10/07/measuring-the-memory-overhead-of-a-postgres-connection/)
  also illustrate why shared mappings and private session memory must not be
  added together as if all pages were private.
- [FaaSMem, ASPLOS 2024](https://mivenhan.github.io/publication/2024faasmem/2024faasmem.pdf)
  moves cold pages out of local memory; [REAP, ASPLOS 2021](https://arxiv.org/abs/2101.09355)
  prefetches a recorded working set on restore. Neither changes requested
  heap bytes by itself. Both motivate testing the return to activity rather
  than treating idle savings as free.

## Reproduce and interpret

```sh
cargo +stable build --release --locked --manifest-path perf/connmem/Cargo.toml
python3 perf/connmem/check.py
perf/connmem/target/release/connmem current h2  # all individual histograms
```

The [isolated lock](../perf/connmem/Cargo.lock) follows `perf/receive`:
Tokio 1.55.0, hyper 1.13.1, h2 0.4.21, tokio-rustls 0.26.6, rustls 0.23.49.
No previous perf lock pinned tungstenite; this one pins it and its Tokio
adapter at 0.30.0. Each process holds 32 loopback peers open, one detached
server task per accepted socket on a single worker of the selected runtime.
Use the socket and scheduler of that core. Native H2 uses the replay driver
with the current spawner for stream tasks even on Proto; no streams start.
This is not a measurement of a complete replacement server. Native TLS uses
`Unsplit` on both to keep the adapter constant.

TCP waits for one byte. H1 waits after a 200 response to an empty GET. H2
sends the preface and SETTINGS, acknowledges the server's settings and sees
an ACK. WS starts in server mode after upgrade with no leftover bytes. TLS
uses a generated Ed25519 identity, no resumption, one received application
byte and a 1,024-byte application destination in the frame. These are
separate stacks, not HTTPS or WSS. Keep protocol defaults, including
different deadline policies. Force another poll through the saved waker
and sample after Pending, not at accept or on first reply alone.

The [allocator](../perf/connmem/src/count.rs) records successful allocation
addresses and requested sizes since each spawn, removes frees even across
threads and updates reallocations. Tags distinguish task, socket conversion,
frame and poll. Exclude the client thread after spawn, pre-existing runtime,
listener, credentials and observation signal, native allocations outside
Rust, allocator overhead, stacks and kernel buffers. This counts the actual
instrumented task shape, including its signal handle and one explicit frame
box, not `size_of` estimates for arbitrary handlers. Unrelated concurrent
runtime work can enter the task bucket. Discard ten warm-ups, report the
most common complete histogram and busy counts, require at least three
matches and check the sums. A seven-sample pilot had only two matching H2
rows; table growth is visible, e.g. two extra 256-byte blocks at Proto TCP
index 8. An earlier current H1 mode was 4307/23 (one fewer 64-byte task
block); do not resolve effects that small from these samples. Variable-length
ECDSA signatures also moved the retained send capacity, hence Ed25519.

Buffer ownership uses source and capacity checks, not whole-process deltas.
Temporary `capacity()` prints at H1 `relax`, H2 `Codec::pending` and TLS
`Sender::poll_idle` confirmed 35/144, 9/32 and 1679 bytes respectively.
[Wire](../crates/ritsu-http/src/h2/mod.rs) also holds a 16384-byte page and
128 control entries (5120 bytes, charged to write). TLS adds rustls's 4096
byte deframer. For the references see hyper `proto/h1/io.rs` (two 8192
buffers), h2 `codec/framed_write.rs`, `hpack/decoder.rs` (4096 in state)
and tokio-util `codec/framed_read.rs`, and tungstenite `protocol/frame/mod.rs`.
Smaller poll allocations remain with their protocol rather than guessing
which equal-sized object was a parser field or a waker.

## Prototype and decision

Three large potentially avoidable reservations on the Ritsu side, ranked by
whole reservation, **not** by proven savings:

1. TLS input, 18432 bytes alongside the deframer. Trim slack without changing
   ownership. Sharing scratch instead would need a lifetime and clearing rule.
2. H2 input, 16384 bytes. Deferral until the first frame does not help after
   SETTINGS; releasing it between frames risks allocating on every turn.
3. H2 control queue, 5120 bytes. Lazy growth can move or reallocate controls
   during bursts. Reducing the bound would change backpressure.

For the experimental arm change only `INPUT` in
[window.rs](../crates/ritsu-tls/src/stream/window.rs) from `18 * 1024` to
`17 * 1024`, rebuild as above, run `python3 perf/connmem/check.py tls`,
then restore. The [TLS 1.3 limit](https://www.rfc-editor.org/rfc/rfc8446#section-5.2)
is 16640 plus five header bytes. After the idle snapshot, alternate one and
16384 bytes 16 times, flushing and waiting for each payload. Check all
262160 further bytes and the final length. Calls include reallocations.

| Arm | Idle 18 KiB | Idle 17 KiB | Busy calls (reallocations), before → after |
| --- | ---: | ---: | ---: |
| Current | 36401/36 | 35377/36 | 95 (63) → 95 (63) |
| Proto | 34929/29 | 33905/29 | 95 (63) → 95 (63) |
| Tokio control | 8777/19 | 8777/19 | 96 (64) → 96 (64) |

The only changed live request was 18432 → 17408. This meets prediction and
allocation screen. No copy step was added by inspection: the same vector
feeds the same decoder. This is not a copy counter or a guarantee of the
same number of reads for coalesced records. The 15 TLS stream tests passed
on the smaller window, not a proof of equivalent fragmentation behavior.
Keep the original default pending the adoption checks above.
