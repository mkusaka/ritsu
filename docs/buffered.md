# Bounded stream reads

`ritsu::io::BufReader::with_capacity` wraps an `AsyncRead` source in one fixed-size initialized byte buffer. Use `AsyncBufRead::fill_buf` to inspect the unread region and `consume` to advance by a checked count. An oversized consume fails without discarding bytes. `into_parts` returns the source and any unread bytes, which must be processed first.

`read_until(delimiter, &mut prefix, limit)` counts the delimiter and the existing prefix toward a byte limit. A full prefix without a delimiter returns `InvalidData` immediately, even if the next read would have reported EOF. A shorter final record at EOF succeeds. The result counts bytes appended by this call. To continue after reaching the limit, increase it and pass the same prefix. Protocols that require a terminator should check the last byte on success.

Cancellation preserves all bytes already appended. Copy and consume run together without an await. A pending refill inherits cancellation behavior from the source. In particular, a running blocking file operation can still move its cursor. See [filesystem semantics](fs.md). Socket cancellation and resumption have a dedicated Unix stream test.

## Evidence

- `cargo +stable nextest run --locked -p ritsu --test buffered` exercises capacities 1 through 16, EOF, a malformed read count, limit errors, recovery, unread suffix extraction and socket cancellation. The same suite runs under Ohm.
- `verus crates/ritsu/proofs/buffered.rs` checks the production cursor step used for both refill and consume. It proves exact acceptance, overflow safety, equivalence of split consumption and single consumption, and remaining length after refill. A mutation replacing the inclusive upper bound with a strict one fails the acceptance postcondition.
- Source behavior, byte contents, vector allocation, wakeups and protocol progress remain outside the cursor proof. A buffered workload comparison is pending.
