# Held HTTPS connection memory

**Keep the default; do not free or pool record buffers on every idle wait.**
The existing private-window trial cuts a small held connection by about 24 KiB,
but saves only about 6 KiB after 16 KiB uploads and adds a first-use allocation.
It passes the steady allocation screen here, not the Linux CPU or p99 gate.
The integrator can dispatch the [existing paired screen](tls-idle.md#warm-work-and-linux-comparison)
unchanged before considering promotion to default. Do not use the cold count
as a peer admission bound. The [post-bulk screen](#post-bulk-idle-reclamation)
finds no trim rule that meets both the memory and busy-path requirements in the
current adapter.

## Screen fixed before counting

Keep the default unless a candidate saves memory without changing the public
API, limits, stream isolation, cancellation or proof contracts. Use the same
[allocation census](connection-memory.md) on stable, 32 connections per
process, single worker, three matching complete histograms after the first ten
connections. Record the accepted TLS connection before an HTTP request, after
one small request and after repeated small and 16 KiB uploads, all parked at the
next read. Use TLS-only and plain H1 as source attribution controls, not as
additive models for the HTTPS future. Report the requested bytes, not RSS;
this is not the [replacement gate](task-core-swap-checks.md) heap slope.

Compare default with the existing `ritsu_tls_idle` experiment. Predict that
the private short window saves up to 18,176 bytes until promotion, not after
bulk traffic. Look for at least 1 KiB saved in the small parked phase on both
cores and no increase in repeated exchanges' allocation/reallocation counts.
A mismatch between warm histograms is inconclusive; do not average it into a
saving. No local timing. The [existing paired screen](tls-idle.md#warm-work-and-linux-comparison)
is required for CPU and p99 (within 3% on both Linux x64 and ARM64), and it
must not be read as testing kernel read readiness or the first exchange.

## Reproduction

```sh
cargo +stable build --release --locked --manifest-path perf/connmem/Cargo.toml
python3 perf/connmem/check.py h1 tls https
RUSTFLAGS='--cfg ritsu_tls_idle' CARGO_TARGET_DIR=perf/connmem/target/experiment \
  cargo +stable build --release --locked --manifest-path perf/connmem/Cargo.toml
CONNMEM_BIN=perf/connmem/target/experiment/release/connmem \
  python3 perf/connmem/check.py tls https
```

The two Ritsu HTTPS arms use native TCP halves and an HTTP/1.1
`ServerConnection`, and the Tokio arm uses tokio-rustls and hyper. Unlike the
TLS-only control, HTTPS disables server tickets and caching to match the
replacement hold. The peer verifies the 200 for each POST; the handler checks
all body bytes. A wake-and-poll barrier samples after parking, not merely
after seeing the reply. After the 1-byte request, send 16 pairs of 1-byte and
16 KiB uploads; steady allocation counts exclude the first pair. These are
one-worker marginal censuses with a different handler and certificate from
the aggregate replacement run, not a decomposition of its slope by subtraction.

## Allocation census

Official stable 1.101.0, release, macOS arm64, one host. Requested bytes per
additional server connection. Each triple is **idle / small / bulk**; a single
number is unchanged across all three phases.

| Default allocation site or phase | Current Ritsu | Prototype Ritsu | Tokio |
| --- | ---: | ---: | ---: |
| Runtime task bookkeeping outside frame | 712 | 312 | 448 |
| Socket registration | 320 | 80 | 256 |
| Boxed connection future, including handshake, HTTP and handler state | 6,656 | 5,984 | 1,928 |
| Ritsu ciphertext input (`Receiver::new`) | 18,432 | 18,432 | 0 |
| Ritsu ciphertext output (`Sender::buffer`) | 1,679 | 1,679 | 0 |
| Rustls receive deframer (`DeframerVecBuffer::prepare_read`) | 4,096 / 4,096 / 32,768 | 4,096 / 4,096 / 32,768 | 4,096 |
| Remaining TLS setup allocations, including shared session | 2,882 | 2,850 | 1,129 |
| HTTP and read-wait allocations after publication | 1,432 / 1,856 / 1,800 | 1,432 / 1,856 / 1,800 | 16,665 / 16,809 / 25,001 |
| **Total** | **36,209 / 36,633 / 65,249** | **34,865 / 35,289 / 63,905** | **24,522 / 24,666 / 32,858** |
| Matching full samples out of 22 | 15 | 12 | 6 |

The census preserves the allocation's original phase tag on realloc. The same
setup cohort that contains the 4,096-byte block gains a 32,768-byte block and
loses the 4,096-byte one after bulk. The association with the rustls deframer
comes from the rustls 0.23.49 source and the plain H1/TLS controls, not from
collecting a stack trace. The remaining TLS setup row includes `handshake`'s
`Arc<Shared>` (which embeds the rustls connection) and deeper rustls state;
small same-size blocks are not assigned to individual fields by size alone.
The drained rustls plaintext queue has no retained body-sized chunk in these
samples. Ritsu has no HTTP input/output allocation at the first park; after
one POST the histogram adds two matching capacities (56 bytes for the 55-byte
head and 1-byte body, and 144 bytes for output as in the plain H1 control)
along with 224 bytes of smaller state. After bulk the 56-byte block is gone;
`Transport::relax` does not retain a large empty input vector. Tokio's HTTP
buffers are 8 KiB each at first; after bulk one has grown to 16 KiB.

The connection frame is one allocation, not the sum of live sizes of every
suspended state. Shared worker scratch, credentials, listener and already
allocated runtime tables are not per-connection charges. Allocator metadata,
thread stacks and kernel buffers are outside the census. Incoming data
fragmentation varies; these are modal histograms, not maxima or universal
bounds on either implementation. In particular, the otherwise identical
Tokio arm in the second build had a 32 KiB HTTP read buffer after bulk (49,242
bytes total; 10/22), versus 16 KiB in the control build (32,858; 6/22). The flag
changes no Tokio code; those bulk modes are not a measured candidate effect.

## Private-window comparison and decision

`ritsu_tls_idle` trades one setup box for a smaller resident future, discards
empty handshake output at publication and starts with a private 256-byte
receive window. Compare against the default on the same checkout:

| Ritsu | Idle, default → trial (saved) | After small (saved) | After bulk (saved) | Matching trial samples |
| --- | ---: | ---: | ---: | ---: |
| Current | 36,209 → 11,986 (24,223) | 36,633 → 12,507 (24,126) | 65,249 → 59,299 (5,950) | 14/22 |
| Proto | 34,865 → 10,610 (24,255) | 35,289 → 11,131 (24,158) | 63,905 → 57,923 (5,982) | 13/22 |

The trial drops the 1,679-byte handshake output capacity and 18,176 bytes of
receive capacity at publication. The frame shrinks by 4,368 / 4,400 bytes.
The first response creates a 97-byte ciphertext output buffer. After bulk,
the 18 KiB ciphertext receive window and 32 KiB rustls deframer are both
resident again, explaining the smaller net saving. Tokio retains neither the
Ritsu window nor the boxed Ritsu handshake state.

Both Ritsu cores take **345 calls (90 reallocations)** over the final 15
request pairs in both arms, or 23 calls per pair including 6 reallocations.
Across all 16 pairs the trial takes **367 vs 366 calls** (95 reallocations in
each). Raw TLS corroborates the shape: 90 calls (60 reallocations) on the final
15 pairs, 96 vs 95 calls overall. These are allocation counts, not peak memory,
copy counts, transport syscalls or timing; the test handlers are not identical
between hyper and Ritsu.

Reject returning an empty receive window on every park: the next request
would need new storage, or the bounded pool would have to keep loans across
suspensions with suffix ownership and exhaustion rules. Reject asking rustls to
trim on every park as well: a probe adds a session call even to busy reads.
Keep the existing trial opt-in because a peer can force promotion and the
post-promotion memory still exceeds the ordinary held count, while the
first-use cost and actual socket p99 and CPU costs have not been cleared. No
limits, proof assumptions or runtime defaults changed in this lane.

## What can be returned when a connection parks?

- The adapter's `wire::Receiver::new` vector keeps its capacity even when its
  unread interval is empty. `wire::Sender::poll_idle` clears the sent
  ciphertext logically but retains the vector for `Sender::start`. Early
  release at each park would turn the next fill/send into another allocation.
  If rustls has accepted only part of the input offer, the remainder still
  belongs to the connection, including across a cancelled application read.
- Rustls owns its receive deframer and its plaintext queue. The deframer's
  `prepare_read` can shrink an empty large vector, but only at the next
  `read_tls` call. Ritsu normally calls that after receiving ciphertext, not
  on every park; there is no public trim operation. Forcing trim before every
  wait adds a session call even during active, fragmented reads.
- The HTTP input vector holds plaintext (or just its capacity when drained).
  `Transport::relax` already releases empty HTTP buffers above 1 KiB. TLS does
  not allocate a second persistent plaintext scratch buffer per connection:
  `TlsReadHalf::read_append` borrows cleared worker scratch through `append_from`.
  `Shared::drop` zeros the entire offered slice even when the caller errors
  or unwinds, and the synchronous loan cannot cross an await. The next
  connection never receives the previous connection's plaintext from scratch.
- A new shared record pool would have to return on Pending without losing
  read progress or a short-take suffix. A bounded pool must also have a
  behavior on exhaustion that neither stalls other connections nor adds an
  allocation each time a hot connection needs a loan. The existing
  [private-window experiment](tls-idle.md) does not share buffers, change the
  maximum allocation that a peer can force, or demote repeatedly.

## Post-bulk idle reclamation

**Do not add a demotion rule to `ritsu_tls_idle`.** Even returning both
adapter record buffers in the promoted trial saves at most **18,529 bytes**
in this upload workload. The rustls deframer can account for another
28,672 bytes, but the adapter has neither a supported trim operation nor a
pre-expiry idle notification. A synthetic read can move the existing shrink
forward; doing it at each park adds work, and a separate deadline adds timer
work even to busy connections that wait for another fragment.

### Screen and size bound

Use the same promoted opt-in as the control, not the unflagged build or the
cold connection. Require at least 20 KiB (20,480 requested bytes) less **with
the connection still open and no more input**. In bulk / idle / bulk, allow
at most one extra allocation or reallocation per idle period relative to the
control, exact bytes and unchanged EOF, and no extra per-record or per-wait
work on busy connections. Keep private record storage, plaintext clearing
and all limits. This section counts retained capacity and operations, not
RSS or time.

| Reclamation at the measured post-bulk park | Bytes saved | Current bytes left | Proto bytes left |
| --- | ---: | ---: | ---: |
| Promoted opt-in, unchanged | 0 | 59,299 | 57,923 |
| Reset private input from 18,432 to 256 | 18,176 | 41,123 | 39,747 |
| Free all adapter input and 97 bytes of output (upper bound) | 18,529 | 40,770 | 39,394 |
| Shrink empty rustls deframer from 32,768 to 4,096 (prediction) | 28,672 | 30,627 | 29,251 |
| Shrink the deframer and reset private input (prediction) | 46,848 | 12,451 | 11,075 |

These are deltas applied to the earlier census, not new HTTPS candidate
measurements. Even the adapter upper bound misses 20 KiB by 1,951 bytes
(and 20,000 bytes by 1,471). It also ignores the two buffers' next-use
allocations. The large adapter offer can go away only once the receiver has
no unread suffix and no read is borrowing its slice; returning to 256 bytes
can split the first ready receive and costs one promotion when the offer
fills. A suspended send owns its output; only an empty idle send buffer may
be released. Neither the HTTP vector (already relaxed) nor the drained
rustls plaintext queue has another large block in this census. Persistent
frame and session bookkeeping are not empty record storage. The bound applies
to reclamation of the current adapter's idle buffers for this workload, not
to a replacement ingestion design or workloads with large retained output.

### What rustls exposes

In rustls 0.23.49, [`read_tls`][read-tls] calls `prepare_read` on its private
[deframer][deframer] before calling `Read::read`. When empty, that can shrink
its existing allocation to 4,096 bytes. `process_new_packets` and draining
`reader()` do not shrink it; `set_buffer_limit` governs the two **outgoing**
queues. An empty adapter slice or `wants_read()` does not tell the caller
whether there is a partial record inside rustls. The unbuffered rustls API
uses caller-owned buffers from handshake onward; it is not a conversion of
this established buffered connection. A switch would change the adapter's
handshake, read, write and cancellation paths, not just idle handling.

A synthetic `Read` that returns `Err(WouldBlock)` without touching the
socket runs the same preparation. With a drained deframer, the next real
read would have run the shrink anyway. This can **move** the 32,768 → 4,096
reallocation earlier without adding a whole growth cycle to bulk / idle /
bulk. It is not a supported trim contract: on partial input preparation
can grow capacity, and no call should substitute `Ok(0)` for `WouldBlock`
because that sets rustls's transport EOF flag. Ritsu's normal ingest path
expects a nonempty offer and maps read errors to a record-path failure; a
synthetic probe would have to be separate from it under the session lock.

A direct rustls allocation probe on stable 1.101.0 confirmed this for TLS
1.2 and 1.3: feed and drain a 16 KiB record, run one synthetic read (or none
for the control), then feed and drain a second record. The deframer held
32,768 → 4,096 → 32,768 bytes with the probe versus 32,768 throughout the
control's three snapshots. Both arms counted ten allocation calls including
seven reallocations through the second drain. Probing after just one byte
of the second record grew the buffer from 4,096 to 8,192 bytes instead.
The probe checked exact plaintext and authenticated EOF; it did not run
inside Ritsu's HTTP waits or measure whole-connection savings.

### Hysteresis and why the trigger matters

- **On `Pending` or every HTTP boundary:** no extra clock, but at least one
  extra session lock and `read_tls` call per qualifying wait. `Pending`
  also occurs in a busy fragmented transfer, while sending TLS output,
  after an interruption, or on a cooperative yield. A wait is not an idle
  period. Moving the shrink does not remove the extra call.
- **After two small reads/records:** a counter needs an observation and
  update/reset on the busy path. The two-small threshold avoids reacting to
  one short read but never fires if the peer stops right after bulk. If the
  next real read begins with an empty deframer, rustls already shrinks on it.
- **One quiet deadline after parking:** gets the desired trigger with at
  most one trim attempt per wait that reaches the threshold, not a release
  on every park. With no suitable existing notification, even the
  Pending-only version needs a deadline and one registration/removal pair
  for each busy wait that arms the timer and finishes before it fires. A
  worker sweep would likewise need tracking and visiting live connections.
  The existing HTTP/1 idle timer closes the connection, so trimming on that
  expiry saves no live memory. Reusing
  its slot for an earlier first deadline could avoid a second timer on busy
  HTTP/1 waits, but needs a transport idle hook and an original-deadline
  handoff (including ready input, shutdown and the final idle probe); it is
  not a TLS-local rule or an unchanged busy path.

### Comparable implementations

- **Hyper 1.13.1** lowers the *next reserve target* after [two small reads][hyper]
  and grows it on a full read. The poll path calls `BytesMut::reserve` as
  needed; this strategy does not directly shrink retained HTTP capacity.
  The census uses [tokio-rustls 0.26.6][tokio-rustls] below Hyper, whose
  direct `read_tls` adapter reaches preparation even on a socket poll that
  returns `Pending`/`WouldBlock`, without a second ciphertext input vector.
- **Deno v2.6.8** [uses][deno] `rustls-tokio-stream` 0.8.0. Its
  [read loop][deno-loop] calls `read_tls` with a [direct `try_read`
  adapter][deno-adapter] before registering read readiness on `WouldBlock`.
  Empty deframer storage can shrink during that ordinary read attempt;
  there is no post-bulk idle timer in that loop. Ritsu's direct-read trial
  saw up to 82% more socket reads without a CPU benefit (decision 0126).
  The generic `AsyncRead` transports cannot all use this synchronous bridge,
  and Ritsu does not call transport code under its session lock.
- **Chromium 142.0.7444.175** uses a [17 KiB per-direction BIO
  capacity][chromium-socket]. Its [BIO adapter][chromium-bio] releases the
  read buffer on `ReadIfReady` Pending or when consumed, and the write
  buffer when the write ring drains. It creates storage on the next read
  or write that needs it. Its pinned [BoringSSL][boring-buffer] also clears
  the empty internal allocation after a read attempt and when [pending
  application data is drained][boring-lib]. That relies on readiness and
  buffer ownership contracts at both layers and accepts allocation at reuse;
  it is not idle hysteresis with a warm private window.

### What would reopen the decision

An upstream buffered-rustls operation should shrink only a fully unused
receive deframer under exclusive connection access. It should report
whether it released storage, neither allocate/grow on a partial record nor
poll I/O, and leave EOF, alerts, unread bytes and clearing unchanged. The
existing next-read growth can then remain the control. This solves the
storage ownership problem, not the idle signal: pair it with an existing
owner-level notification that precedes close, or explicitly budget the
extra timer/dispatch work. Do not change the adapter or proof boundaries
on the strength of a private `prepare_read` side effect. If reopened, count
warm reads, allocations and resumed bulk on both cores, then check idle
versus arrival/shutdown, pending partial records, authenticated EOF and
cancellation in both async and poll paths, and extend the transport proof
for the new ownership/transition rule. No measurement here changes the
admission bound or warrants changing the opt-in's default.

[read-tls]: https://docs.rs/crate/rustls/0.23.49/source/src/conn.rs
[deframer]: https://docs.rs/crate/rustls/0.23.49/source/src/msgs/deframer/buffers.rs
[hyper]: https://docs.rs/crate/hyper/1.13.1/source/src/proto/h1/io.rs
[tokio-rustls]: https://docs.rs/crate/tokio-rustls/0.26.6/source/src/common/mod.rs
[deno]: https://github.com/denoland/deno/blob/7ab62a769be154c0926fe8be640d48674eb79614/ext/net/ops_tls.rs
[deno-loop]: https://docs.rs/crate/rustls-tokio-stream/0.8.0/source/src/connection_stream.rs
[deno-adapter]: https://docs.rs/crate/rustls-tokio-stream/0.8.0/source/src/adapter.rs
[chromium-socket]: https://chromium.googlesource.com/chromium/src/+/302067f14a4ea3f42001580e6101fa25ed343445/net/socket/ssl_client_socket_impl.cc#84
[chromium-bio]: https://chromium.googlesource.com/chromium/src/+/302067f14a4ea3f42001580e6101fa25ed343445/net/socket/socket_bio_adapter.cc
[boring-buffer]: https://boringssl.googlesource.com/boringssl/+/91f3df0a20f6d3dd3e2f749b4a2730b68c3d585e/ssl/ssl_buffer.cc
[boring-lib]: https://boringssl.googlesource.com/boringssl/+/91f3df0a20f6d3dd3e2f749b4a2730b68c3d585e/ssl/ssl_lib.cc#921
