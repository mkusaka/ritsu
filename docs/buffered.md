# Bounded stream reads

`ritsu::io::BufReader::with_capacity` wraps an `AsyncRead` source in one fixed-size initialized byte buffer. Use `AsyncBufRead::fill_buf` to inspect the unread region and `consume` to advance by a checked count. An oversized consume fails without discarding bytes. `into_parts` returns the source and any unread bytes, which must be processed first.

`read_until(delimiter, &mut prefix, limit)` counts the delimiter and the existing prefix toward a byte limit. A full prefix without a delimiter returns `InvalidData` immediately, even if the next read would have reported EOF. A shorter final record at EOF succeeds. The result counts bytes appended by this call. To continue after reaching the limit, increase it and pass the same prefix. Protocols that require a terminator should check the last byte on success.

Cancellation preserves all bytes already appended. Copy and consume run together without an await. A pending refill inherits cancellation behavior from the source. In particular, a running blocking file operation can still move its cursor. See [filesystem semantics](fs.md). Socket cancellation and resumption have a dedicated Unix stream test.

## Evidence

- `cargo +stable nextest run --locked -p ritsu --test buffered` exercises capacities 1 through 16, EOF, a malformed read count, limit errors, recovery, unread suffix extraction and socket cancellation. The same suite runs under Ohm.
- `verus crates/ritsu/proofs/buffered.rs` checks the production cursor step used for both refill and consume. It proves exact acceptance, overflow safety, equivalence of split consumption and single consumption, and remaining length after refill. A mutation replacing the inclusive upper bound with a strict one fails the acceptance postcondition.
- The cursor proof and scanner cover bytes after a successful refill. Source behavior, vector allocation failure and wake delivery remain trusted.

### Bounded progress and byte order

The production scan skips an eight-byte group only when all eight
comparisons miss. The tail includes the first matching byte. Verus checks
the skipped prefix, the exact bytes appended, and advancement of the
unread cursor for an arbitrary chunk and an existing destination. A
negative control checks that omitting byte seven breaks the invariant.
The shared [temporal proof](../crates/verus-async/temporal/transfer.rs)
uses one plus the remaining byte budget until a call returns. It covers
positive exact-transfer counts, delimiter progress and error termination.
It assumes service eventually yields bytes or a terminal outcome.
Permanent Pending, endless interruptions and caller cancellation are
outside that assumption. A return can be a limit error or EOF.

### In-memory comparison

On a shared AMD EPYC 9V74 Linux host with nine visible CPUs and stable
Rust 1.101.0, the release benchmark drove both futures on the same
local executor. Each of seven measured rounds after warmup checked
2,048 identical terminated records with preallocated destinations.
No measured round allocated. Smol receives valid input without a
destination limit. Values are median p50 / p99 in nanoseconds.

| Record / capacity | [Before](../perf/buffered-before.csv) | [Scalar](../perf/buffered-scalar.csv) | [Eight-byte scan](../perf/buffered.csv) | Smol in final run |
| --- | ---: | ---: | ---: | ---: |
| 64 / 256 | 50 / 80 | 60 / 90 | 40 / 61 | 40 / 50 |
| 512 / 127 | 220 / 260 | 630 / 832 | 170 / 211 | 211 / 231 |
| 4096 / 8192 | 1282 / 1663 | 2403 / 3095 | 1021 / 1602 | 1572 / 2764 |

The scalar attempt regressed large records and was discarded. Host
variation also affected Smol. Repeat with
`cargo run --release --locked --manifest-path perf/Cargo.toml --bin buffered`.
These measurements exclude sockets, disk and parsing.
