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

## Trial change and bounds

This describes the measured candidate, not the branch after rejection.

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

Read results with
`python3 perf/upload_reads.py --report path/to/samples.jsonl`; raw rows and
system/toolchain metadata are in the workflow artifacts. The limits above
also state what would rule out this approach. Independent review and any
qualification are separate from a pilot.

## Pilot results and verdict

[Run 53281295218](https://github.com/mkusaka/ritsu/actions/runs/53281295218)
compared the pinned main above with `7c5ca89f8fff62dc1653f560db40d1f44812b66fae135324d2f5ca82a9ad0c45`.
[Full Checks on that candidate](https://github.com/mkusaka/ritsu/actions/runs/53281291202)
passed; they do not qualify its performance. The predictions on bulk reads
held on all four hosts. The combined product change is **dropped**: small
instruction work rose in both paths, x64 TLS had a p99 miss, and the WS
allocation churn and noisy or invalid guards cannot all be explained by one
cause. The fixed-HTTP result merits a separate, independently gated trial.

### Plaintext fixed uploads by architecture

Units: server µs per checked MiB upload, client p99 ms, TCP read attempts per
MiB, and total held Rust KiB after the bulk window with 16 live peers (not
just per-peer memory). Each cell lists **main / duplicate / candidate /
Tokio** ranges of host medians, or trace and heap receipts; Tokio uses Hyper
for HTTP/1.1 and Tungstenite for WS. The pilot did not collect Tokio heap.
Native host estimates shown here have five common valid rounds. The last
column counts hosts also within both native duplicate-spread limits; read
counts and memory each have two receipts per architecture independently.

| Protocol | Architecture | Server CPU | p99 | Reads per MiB | Held Rust heap | Low-noise timing hosts / tested; verdict |
| --- | --- | --- | --- | --- | --- | --- |
| HTTP/1.1 | x86-64 | 836–1209 / 771–1177 / 476–563 / 395–480 | 14.59–22.45 / 13.45–21.30 / 7.69–9.30 / 10.09–12.17 | 130.24–131.67 / 130.10–132.07 / 26.43–27.48 / 3.02–3.05 | 174.28 / 174.28 / 174.28 / — | 0/2; timing not decidable |
| HTTP/1.1 | ARM64 | 805–818 / 792–832 / 466–491 / 427–443 | 7.78–8.02 / 7.47–8.45 / 3.96–4.31 / 6.03–6.19 | 132.04–132.20 / 131.94–132.55 / 26.27–26.39 / 3.04–3.06 | 196.94 / 196.94 / 196.94 / — | 1/2; timing not decidable |
| WebSocket | x86-64 | 771–1096 / 762–988 / 657–958 / 452–521 | 14.87–20.95 / 14.58–19.57 / 12.20–17.72 / 22.18–24.53 | 67.32–67.41 / 67.16–67.24 / 19.18–19.82 / 9.36–9.39 | 168.56–184.56 / 184.56–216.56 / 200.56–213.62 / — | 0/2; timing not decidable |
| WebSocket | ARM64 | 737–757 / 713–796 / 648–691 / 452–471 | 7.65 / 7.60–8.33 / 6.29–7.16 / 5.58–6.30 | 66.78–66.91 / 66.92–67.21 / 19.46–19.57 / 9.39–9.44 | 175.19 / 175.19–191.19 / 271.56–271.82 / — | 0/2; timing not decidable |

HTTP/1.1 gained 39–54% paired CPU and 45–58% p99 descriptively; the
ARM64 host that met both spread bounds gained 42% and 49%. WS gained
3–15% CPU and 6–20% p99 descriptively; on ARM64 host 2 the CPU effect was
below both the 5% target and its duplicate spread. HTTP read attempts fell
about 79–80%, from 7,932–8,052 B per attempt to 38,158–39,910 B. WS fell about 71–72%, from
15,555–15,702 B per attempt to 52,892–54,685 B. Positive returns covered
40–41 KiB on candidate H1 and 57–59 KiB on candidate WS. Fixing Hyper's
socket offer to 8 KiB, with the same handler and executor, raised its
count from 3.02–3.06 to 130.42–131.70. That isolates read size from an
executor or handler-buffer explanation of this count gap. The TLS and
streaming traces did not show a comparable call saving.

### Guard judgments

Valid hosts below have at least four common Ritsu rounds and at most 5%
spread in both native timing counters. Tokio is a separate reference, not
an adoption comparator; both ARM64 TLS Tokio windows and the x64 WS 16 KiB
Tokio windows lacked four qualifying rounds. A guard is not a claim of
improvement. Passing a guard cannot independently adopt the product.

| Setting | x86-64 | ARM64 |
| --- | --- | --- |
| HTTP/1.1 16 KiB | Not decidable (0/2; noisy p99) | Not decidable (0/2; client bound) |
| WebSocket 16 KiB | Not decidable (0/2; noisy or missing paired rounds) | Not decidable (0/2; client bound) |
| HTTP/1.1 chunked upload | Not decidable (1/2; p99 +10.2% on noisy host, −1.1% on valid host) | Not decidable (0/2; p99 spread) |
| WebSocket fragmented upload | Guard passed (2/2; CPU −3.0% to +1.6%, p99 −2.7% to +0.5%) | Not decidable (1/2; one noisy host) |
| HTTP/1.1 TLS upload | Drop (1/2; valid host p99 +11.2% versus 1.9% duplicate spread) | Not decidable (1/2; one noisy p99 and no valid Tokio timing reference) |
| Small GET and WS timing | Not decidable (0/2 per protocol; client bound) | Not decidable (0/2 per protocol; client bound) |
| HTTP/1.1 and WS downloads | Not decidable (0/2 per protocol; client bound) | Not decidable (0/2 per protocol; client bound) |
| Small GET / WS instruction work | Drop both (1/2, no counter on other host) | Drop both (2/2) |
| Small steady allocations | Pass both (2/2, no excess over both controls) | Pass both (2/2, no excess over both controls) |
| 32-peer idle/warmed heap | Not decidable (2/2 receipts; individual H1 and WS cuts exceed both controls) | Not decidable (2/2 receipts; one WS idle/warmed cut exceeds both controls) |
| Post-bulk held heap | H1 unchanged; WS not decidable per peer (2/2 receipts) | H1 unchanged; WS not decidable per peer (2/2 receipts) |

Instructions per reply (main / duplicate / candidate): x64 host 2 GET
14,464 / 14,475 / 14,517 and WS 8,713 / 8,739 / 8,802; ARM64 hosts 1 and 2
GET 17,564 / 17,501 / 17,660 and 17,317 / 17,470 / 17,513, WS
12,078 / 12,082 / 12,158 and 12,054 / 12,122 / 12,143. All three measured
hosts exceed both controls for both protocols. WS bulk allocations went
from 2.72–3.09 to 18.13–18.46 per upload: releasing each enlarged input
allocation bounds the pending wire buffer but makes the next wide read
allocate again. On ARM64 the WS held-heap increase against main was about
96 KiB per process, close to the two workers' extra scratch ceiling;
that total by itself does not establish no growth per peer. In the 32-peer
census, subtract each process's empty live heap before dividing by 32. Against
the greater of the two controls, x64 host 2 exceeded it by 21 B/peer idle
and 17 B/peer warm for H1 in cycle 1 (the excess did not repeat in cycle 2),
and by 4 B/peer on both WS cuts in cycle 2. ARM64 host 2 exceeded both WS
controls by 10 B/peer on both cuts in cycle 2. Do not interpret these cuts
as proof of a retained buffer. RSS is in the raw idle receipts, not a
substitute for held Rust allocations. No cutoff
was changed after the run.

### Slow-reader check

`slow_upload_memory_1000` compares the exact dropped candidate with its
pinned main, a duplicate, and Tokio. Hold 500 and then 1,000 sockets at a
96 KiB prefix of a 1 MiB upload followed by single-byte arrivals; require
all sockets open, no reply or error, and empty kernel receive queues. Record
live Rust heap and RSS separately. The 500-to-1,000 Rust-heap slope removes
constant worker scratch, and the test fails if candidate bytes per added
slow peer exceed main. This focused check is separate from the pilot's
32-peer idle/warmed and post-bulk checks. See the
[hosted memory check](https://github.com/mkusaka/ritsu/actions/runs/53288172134)
for the receipts.
