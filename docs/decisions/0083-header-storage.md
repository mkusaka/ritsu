# 0083 Storage of HTTP header fields

**Question.** How should the fields of a received or built message be stored?

| Option | Result |
| --- | --- |
| A string and a vector for each field | Replaced. 2 allocations for each field, and the list grows |
| One buffer with three lengths in front of each entry | In use, for received and built lists |
| One buffer and a table of offsets | Rejected. The same, with one allocation more (considered) |
| An enum for known names | Rejected, 0084 |
| `compact_str` for the target | Rejected, 0085 |
| `smallvec` for a few fields inside the message | Rejected. The head lives in the task of a handler, so every task would pay for them (considered) |

**What was tried.** Rust 1.101.0 on macOS arm64. The counts of a request are the same
on Linux. The requests are those of [counts.rs](../../perf/baseline/src/bin/counts.rs).

| | Before | After |
| --- | ---: | ---: |
| Allocations for a request with 1 field | 9 | 5 |
| Allocations for a request with 10 fields | 29 | 5 |
| Allocations for parsing, any number of fields | 2 for each field and more | 2 |
| Parse 10 fields | 1,366 ns | 1,368 ns |
| 8 lookups in 10 fields | 122 ns | 92 ns |
| 8 lookups in 1 field | 22 ns | 31 ns |

The times are the best of 400 rounds on a loaded machine. A local fuzz target
compared the old and the new parser and header list. 159,000 inputs gave no difference.

**Decision.** `Headers` is one type for both directions. The parser reads a line into
the place where it stays, so it copies nothing. The head decides the size of the
buffer if it arrives in one piece. In smaller pieces the buffer grows by doubling.

**Why.** The line scanner and its [proof](../http-framing.md) work on a vector and a
limit. A line behind others is the same with both moved by the start of the line, so
the proven function did not change.

**What would change it.** The parser still looks at one byte at a time, about 3 ns for
each. A scan of whole words would need a new proof. It would gain more than any
other storage.
