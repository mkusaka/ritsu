# Static QPACK: obligations

| Property | Production function | State today | If it fails |
| --- | --- | --- | --- |
| Termination, no out-of-bounds access or overflow; bound work, output and scratch on arbitrary bytes | `decode`, `line`, `number`, `encode` | Open | Peer stalls a worker or exhausts memory |
| Only zero Required Insert Count and nonnegative Base; resolve the exact static entry or refuse | `decode`, `line` | Open | Peer changes a field or introduces a dependency on another stream |
| Sensitive values stay literal with N set | `encode`, `line` | Open | Next hop can index a secret |
| Decode after successful encode preserves order, bytes and N | `encode`, `decode` | Open | A request or response changes in transit |
| Every split gives identical state and error on each instruction stream | `feed` | Proved and split-tested | Fragments bypass an error or close an innocent connection |
| All 99 table entries equal RFC 9204 Appendix A | static table | Open, test planned | Peers disagree on field semantics |
| Huffman expansion and error mapping | HPACK `huffman::decode` | Shared, tested; not proved here | Malformed bits are accepted or exhaust resources |

## Scope and acceptance criteria

[RFC 9204](https://www.rfc-editor.org/rfc/rfc9204) §§2–5, with both SETTINGS
at zero. No waiting, dynamic state, outstanding references, acknowledgments or
inserts. Accept Set Capacity 0 and Stream Cancellation (§2.2.2); an invalid
instruction is terminal. The caller owns stream identity, critical stream
closure, frame storage, rate limits and deadlines. This synchronous codec
validates neither HTTP semantics nor which names need the sensitive flag.
Never log field bytes. Require exact round trips including that flag.

Use the HPACK budgets (64 KiB wire, 64/8 KiB decoded heads/trailers, 100
fields, 8192 name plus value bytes, 32 overhead per occurrence). Check limits
before copying peer-sized data. Require executable Verus contracts with wrong
rules rejected, independent table and wire vectors, malformed inputs, split
checks and stable corpus replay. No performance claims. Allocation, standard
collections and the verifier are trusted as in [the ledger](tcb.md).
