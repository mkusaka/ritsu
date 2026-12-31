# Held HTTPS connection memory

**Keep the default; do not free or pool record buffers on every idle wait.**
The existing private-window trial cuts a small held connection by about 24 KiB,
but saves only about 6 KiB after 16 KiB uploads and adds a first-use allocation.
It passes the steady allocation screen here, not the Linux CPU or p99 gate.
The integrator can dispatch the [existing paired screen](tls-idle.md#warm-work-and-linux-comparison)
unchanged. Do not use the cold count as a peer admission bound.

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
trim on every park as well: large requests would regrow the same buffer.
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
  wait can reintroduce growth on recurring large records.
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
