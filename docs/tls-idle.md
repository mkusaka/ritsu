# TLS input while parked

**Keep the default.** A private 256-byte window, released handshake storage
and a shorter server future meet the 12,000-byte census screen on both cores.
They do **not** cap memory at 12,000 after a large transfer. The extra setup
allocation and first promotion also need review before any adoption. This is
an experiment (`--cfg ritsu_tls_idle`), not a new feature or public API.
The [post-bulk screen](https-memory.md#post-bulk-idle-reclamation) found no
additional demotion rule that meets the 20 KiB and busy-work requirements.

## Screen fixed before counting

Use the [same census](connection-memory.md), stable release, same `Unsplit`,
1 KiB destination, 32 connections, first ten discarded, at least three matching
complete histograms. Compare `5d5dbbbe`, candidate and tokio-rustls. Require
**at most 12,000 live requested bytes on each Ritsu core** at the parked read,
no extra allocation, copy or transport call per busy record after warm-up,
exact bytes after every pending read cut, authenticated EOF only and no API
change. Separate setup and first promotion from repeated small/full pairs.
Check fragmented and coalesced input, both protocol versions and both read
interfaces. A shared loan must never deny another stream a buffer. A failed
criterion disqualifies a default. No local timings. Require paired Linux x64
and ARM CPU and p99 ratios ≤1.03 on at least three of four hosts per cell,
six rounds, median within host, copy/control CPU within 3% on those hosts;
otherwise inconclusive or failed. Review fragmentation and blocked-worker
help before adoption as for the earlier screen.

## Why two buffers?

[Receiver](../crates/ritsu-tls/src/wire.rs) reads once outside the session
lock. `Accepting::read` and `TlsReadHalf::feed` lend rustls the unconsumed
slice. Its `read_tls` can accept less than offered: rustls 0.23.49
`msgs/deframer/buffers.rs` requests room for 4096 more bytes at a time.
After packet processing, the adapter can feed the suffix again **without
another socket read**, even across handshake publication or a cancelled
application read. The 18 KiB offer accommodates a full encrypted record in
one ready read, not a guarantee of one read. Decision 0123 batches plaintext
for poll callers (66,000 → 4,400 reads/GiB); those are not socket counts.
0118 avoids a per-read box. 0086 and 0091 removed idle HTTP and WebSocket
space by copying from cleared thread scratch. They did not remove the TLS
ciphertext window. 0128 rules out assuming uncleared scratch is harmless.

## Alternatives

Starting from 36,401 / 34,929 bytes (current / proto), removing only 18,432
leaves **17,969 / 16,497**. None reaches the target without also addressing
the frame. Predictions below keep everything else fixed. Count successful
receives with one record ready, not readiness waits, writes or short I/O.

- **Return empty space to a worker.** Predict those residuals plus shared
  capacity. One ready receive and the existing ciphertext copy into rustls
  on a hit. A poll-only loan can return on Pending, but an `AsyncRead`
  future may borrow the slice across suspension; dropping and recreating
  it may never progress. `Unsplit` also waits for a turn. A short rustls
  take leaves a suffix owned until drained. Copying it out or allocating
  on pool misses can add work per record; keeping the loan can strand a
  bounded pool. Would need readiness before borrowing, exclusive return,
  clearing even on unwind, migration and suffix proofs beyond `poll_fill`.
- **Direct rustls input.** Same residuals; no extra allocation, one fewer
  ciphertext copy. [tokio-rustls 0.26.6](https://docs.rs/crate/tokio-rustls/0.26.6/source/src/common/mod.rs)
  bridges synchronous `Read` to poll. One small read, potentially several
  per full record. Decision 0126 already saw up to 82% more socket reads
  without CPU benefit. No new reason to retry. Partial bytes would stay in
  rustls; Pending must consume none, WouldBlock must not signal EOF. Needs
  a new ingestion/history contract, no callback under the session lock and
  an async-only transport solution.
- **Private growth.** Add the small size to both residuals, up to the old
  totals after a full offer. A saturated read (possibly several small
  records, not a TLS parser) predicts further demand. One promotion, no
  demotion loop; the first large record may need an extra receive. Predict
  one ready receive after promotion, unchanged copy into rustls and no
  recurring allocation. Prove the exact suffix against the actual offer
  and resize only when empty. Unlike [nginx keep-alive](connection-memory.md#what-can-go-away-while-a-socket-sleeps),
  do not recreate storage on every return to work.

In all three, dropping handshake setup destroys the transport. After setup,
a checkpoint or output wait must leave plaintext and the unconsumed suffix
with the stream; a suspended send stays in its slot. Dropping the inner read
must not consume transport bytes. Once ready, commit the count and feed
without an intervening await. A subsequent checkpoint may park with bytes in
rustls and a suffix still in the window. Returning plaintext is synchronous.

## Counts

Reproduction on official stable 1.101.0, macOS arm64, one host. Run once
without `RUSTFLAGS`, once with `RUSTFLAGS='--cfg ritsu_tls_idle'` exported:

```sh
cargo +stable build --release --locked --manifest-path perf/connmem/Cargo.toml
python3 perf/connmem/check.py tls
cargo +stable test --locked -p ritsu-tls --features test-clock,ritsu/internals \
  --lib --test cancellation --test duplex --test failures --test negotiation --test poll --test rhythm --test stream
```

| Arm | Frame | Idle bytes/blocks | Matches / 22 | After busy, parked | All calls (realloc) | Last 15 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Current control | 7664 | 36401/36 | 19 | 65073 | 95 (63) | 90 (60) |
| Current experiment | 3072 | 11954/35 | 19 | 58802 | 96 (63) | 90 (60) |
| Proto control | 6856 | 34929/29 | 21 | 63601 | 95 (63) | 90 (60) |
| Proto experiment | 2296 | 10514/28 | 21 | 57362 | 96 (63) | 90 (60) |
| Tokio both | 2496 | 8777/19 | 22 | 8777 | 96 (64) | 90 (60) |

The 512-byte attempt gave 12,210 / 10,770. With 256, the savings are 24,447 /
24,415. Only 46 bytes of margin on current: not a portable bound. The
changes in the live histogram explain the entire difference:

- Save 18,176 on ciphertext. Keep 18 KiB through handshake so a large Hello
  doesn't trigger promotion. Replace it only at publication with no suffix;
  otherwise keep the large window. Allocate short storage once, not on each
  wait. The first saturated offer, once drained, costs one allocation and can
  split one ready receive. No copying of old contents or repeated resizing.
- Save 1,679 on the empty output vector. Under the existing sender mutex,
  discard **only** unused capacity at publication. A suspended operation owns
  its own vector and is not interrupted. First application output may allocate.
- Save 4,592 / 4,560 on the frame. `Acceptor::accept` awaits `Accepting::read`
  (rustls acceptor and halves), then `Accepting::accept` (accepted Hello,
  connection conversion, handshake and alert states). Space for the largest
  suspended phase is still in the enclosing task during later reads. One
  temporary box around both phases isolates that cost. The remaining frame
  includes the stream, 1 KiB destination, nested read and `Unsplit` loan,
  timer and I/O futures. These fields overlap across states; they are not
  additive. The client and explicit `Accepting` APIs do not get this box.

`after` counts the same cohort parked after the last 16 KiB payload. The
adapter then retains the large window. The further 28,672 bytes in both
controls relative to initial idle are consistent with a 4,096 → 32,768
rustls allocation: `prepare_read` shrinks an empty deframer at the **next**
`read_tls`, which here follows a successful refill rather than a readiness
probe. That attribution is inference, not a trace. A peer can force promotion;
use the old admission bound, never the small census number. No pool means
no connection can pin another connection's scratch.

The [drop test](../crates/ritsu-tls/tests/cancellation.rs) forces TLS 1.2
and 1.3, queues three records per round and alternates async and poll retries
on Pending, including the wait before data. It checks exact plaintext and
clean versus truncated EOF. After warm-up, successful pipe reads equal the
wire length divided by the fragment size rounded up (37, 257 or unlimited),
including one for all three coalesced records. This is not a kernel trace.
With a fixed readiness schedule the promoted path uses the identical read
size and calls; a smaller offer can limit a receive only once before promotion.
The same `read_tls` slice copy remains. See [proof limits](tls-proof.md#what-the-verifier-checks).

## Warm work and Linux comparison

[ARM64 run 52875097690](https://github.com/mkusaka/ritsu/actions/runs/52875097690)
uploaded no CSV. Its [raw log rounds](screen-reading.md#tls-idle-log-evidence-is-narrower-than-adoption-evidence)
meet the numeric 3-of-4 threshold in all five cells; small/host 3 and
fragmented/host 1 miss p99 individually. This is log evidence for warm ARM64
traffic only. Without x64 or the separate service checks, keep the default.

With no experiment flags in the environment, run
`python3 perf/baseline.py h1cost --only tls-idle --rounds 0`. The driver
builds the same revision twice, enabling `ritsu_tls_idle` only for `after`.
The older `--only tls` compares against a pre-proof revision instead and is
not this experiment. At `d4840b2e` with the new driver, same stable and host
as above, one uncounted exchange, **both** arms per further exchange from
(2N − N) / N:

| Request / response bytes | N | Alloc / realloc | Copied bytes | Successful pipe reads |
| --- | ---: | ---: | ---: | ---: |
| 125 / 125 | 500 | 8 / 0 | 838 | 2 |
| 125 / 16384 | 81 | 8 / 4 | 49615 | 2 |
| 125 / 1048576 | 10 | 149 / 4 | 3148963 | 58 |
| 1048576 / 125 | 10 | 149 / 4 | 3148963 | 58 |
| 125 / 16384, 193-byte fragments | 81 | 8 / 4 | 49615 | 87 |

Include both endpoints. Count wire bytes into and out of the pipe plus
plaintext delivered, not rustls internals. No socket syscalls on this pipe.
The candidate had **one additional realloc total** in the small and upload
cells at each of 1, N and 2N, not one per record. The source of that fixed
cost is not established. An earlier run had four extra process allocations
in some samples on either arm, not reproduced here. Do not infer a time
or a universal allocator bound from the counts.

After integration, run both on the same revision:

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run dissect.yml --ref main -f group=h1cost -f only=tls-idle \
    -f runner="$runner" -f rounds=6 -f hosts='[1,2,3,4]'
done
```

The five cells use the [paired CPU and p99 method](tls-proof.md#warm-tls-comparison).
They exclude setup and the first exchange. They do not test socket wait
behavior, blocked-worker help or the price of opening a connection. Review
those separately and decide whether post-bulk retention rules out adoption.

### Result: ARM64 passes, x64 does not

Runs [52875097690](https://github.com/mkusaka/ritsu/actions/runs/52875097690) (ARM64) and [52875085008](https://github.com/mkusaka/ritsu/actions/runs/52875085008) (x64), both at `3cc34dd7`,
four hosts, six rounds. Neither run left an artifact, so all numbers come from the job logs. Each cell is trial CPU / trial p99 / control CPU, as median
ratio to the default within the host. A host counts for a cell if the trial is at
most 1.03 in both and the control is within 3%. A cell needs three hosts.

| x64 | Host 1 | Host 2 | Host 3 | Host 4 | Counting hosts |
| --- | ---: | ---: | ---: | ---: | --- |
| Small | 0.997 / 1.003 / 1.007 | 1.031 / 1.071 / 1.018 | 1.003 / 0.993 / 1.002 | 0.986 / 1.003 / 1.009 | 3, pass |
| 16 KiB | 0.905 / 0.903 / 0.992 | 0.990 / 0.992 / 0.983 | 1.006 / 1.042 / 1.002 | 0.997 / 0.921 / 1.001 | 3, pass |
| Download | 0.926 / 0.932 / 1.003 | 0.999 / 1.064 / 1.014 | 0.985 / 0.905 / 0.987 | 0.706 / 0.692 / 0.938 | **2, no pass** |
| Upload | 0.913 / 0.916 / 0.996 | 1.003 / 1.027 / 1.029 | 0.998 / 1.006 / 0.997 | 0.988 / 0.988 / 1.086 | 3, pass |
| Fragments | 0.941 / 0.938 / 0.979 | 1.027 / 1.015 / 1.001 | 1.009 / 1.005 / 0.995 | 1.014 / 1.013 / 0.997 | 4, pass |

On ARM64 small and fragments have three counting hosts and the other cells four.
On x64 the download has two: host 2 is over the p99 limit, and the control of host
4 is 6% off, so its ratio of 0.7 says nothing. The screen is therefore
**inconclusive on x64** and the default stays. A repeat needs four new x64 hosts with
all five cells, judged alone and not pooled with these. The review of the first
exchange, blocked-worker help and memory after bulk traffic is open in any case.
