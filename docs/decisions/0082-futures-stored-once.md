# 0082 Futures stored once

**Question.** Why is a task much larger than the futures it holds?

An async function keeps an argument in its state for as long as it lives. If it
then pins or awaits that argument, the future is moved to a second place, and the
first one stays. Each level of nesting doubles again.

| Option | Result |
| --- | --- |
| Async functions that take a future by value | Replaced. Simple, but with the sizes below |
| Structs with pinned fields, from pin-project-lite | In use for combinators and time limits |
| A closure that makes the future where it is awaited | In use inside ritsu-http. Needs no type and no dependency |
| Boxing the argument | Rejected. One allocation for each call (considered) |

**What was tried.** Bytes with Rust 1.101.0 on macOS arm64, each future of 1,025 bytes.
The tests of `combinators.rs` fix the order of polls and drops, and passed before and
after the change.

| Wrapper | Before | After |
| --- | ---: | ---: |
| `race`, `either` of two | 4,136 | 2,052 |
| `try_join` of two | 4,168 | 2,057 |
| `join` of two | 10,328 | 2,060 |
| `select!` of two | 12,520 | 2,060 |
| `Spawner::spawn_wait` | 4,224 | 1,096 |
| `TaskGroup::spawn_wait` | 5,272 | 1,112 |
| `JoinSet::spawn_wait` | 4,240 | 1,120 |
| `Spawner::shield` | 6,296 | 1,104 |

It was found in the HTTP server. Waiting for a request with a time limit and a
cancellation took 1,776 bytes for a read of 352 bytes, and the whole task of a
connection, 2,608 bytes, was stored twice.

**Decision.** A function that takes a future by value stores it once. The test
`wrappers_store_their_futures_once` and the
[limits](../../perf/baseline/limits.csv) of the baseline guard the sizes.

**Why.** Tasks are allocated at the size of their future, so every idle connection
pays for the copies.

**What would change it.** A compiler that reuses the place of a moved argument. Then
the plain async functions are enough.
