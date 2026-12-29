# Static QPACK: obligations

`ritsu_http_proto::h3::qpack` is behind `unstable-h3`, off by default.
The [proof root](../crates/ritsu-http-proto/proofs/qpack.rs) loads the production
section loops, instruction state machine and shared HPACK proof. It does
**not** verify an HTTP/3 connection.

| Property | Production function | State today | If it fails |
| --- | --- | --- | --- |
| Termination, no out-of-bounds access or overflow; bound work, output and scratch on arbitrary bytes | `decode`, `line`, `number`, `encode` | Checked loops and logical sizes; Huffman boundary below | Peer stalls a worker or exhausts memory |
| Only zero Required Insert Count and nonnegative Base; resolve the exact static entry or refuse | `section`, `lookup`, `line`, `decode` | Checked prefix gate, lookup and occurrence trace; tested table | Peer changes a field or introduces a dependency on another stream |
| Sensitive values stay literal with N set | `write`, `line` | Proved on emitted bytes, tested for every table match | Next hop can index a secret |
| Decode after successful encode preserves order, bytes and N | `encode`, `decode` | Proved for the same table and budget | A request or response changes in transit |
| Every split gives identical state and error on each instruction stream | `feed` | Proved and split-tested | Fragments bypass an error or close an innocent connection |
| All 99 table entries equal RFC 9204 Appendix A | static table | `static_table_matches_rfc_9204_appendix_a` (test) | Peers disagree on field semantics |
| Huffman expansion and error mapping | HPACK `bits::decode` | Reader proved for any tree; concrete paths and mapping tested | Malformed bits are accepted or exhaust resources |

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

## What is checked

- `section` consumes two to eleven bytes. With zero insertions a negative
  Base is impossible; positive Delta Base is legal and uses the same 62-bit
  continuation state as Stream Cancellation. The encoder sends two zeros.
- HPACK supplies `Field`, `Block::limit`, `charge`, `accumulate` and the
  Huffman decoder. Field lengths and indexes fold at most nine continuation
  bytes using the shared checked multiply/add. `read` interprets them as
  unbounded integers. A field length or index outside the host range cannot
  fit a section or table. Stream IDs and Delta Base do not use `usize`.
- `lookup` returns exactly the indexed pair and suffix or rejects. `line`
  checks static references, rejects dynamic and post-Base tags, and bounds
  the decoded name and value together. `traced` records the ordered byte
  starts and resolution of accepted fields, including N on name references.
  Each iteration consumes bytes and charges a field. At most 100 successful
  iterations and one rejection, two string decodes per line, and at most 99
  comparisons per unmarked field on encode. These are structural bounds,
  not a timing measurement or a bound on allocator capacity.
- [The section lemmas](../crates/ritsu-http-proto/proofs/specs/qpack.rs)
  invert the actual emitted prefix with any suffix. `fits` relates a sequence
  of fields to a wire prefix and a remaining budget. The encoder appends
  one more line while retaining this property for every suffix. `progress`
  relates the fields already returned to the matching prefix and the input
  left to the remaining fields. `round_trip` calls both loops. Every bounded
  list encodes; every successful encoding decodes exactly. The encoder uses
  static pairs or raw literals, so this result needs no Huffman output law.
- `feed` refines a fold with absorbing failures. `split` calls it once and
  twice from any initial state, even inside a cancellation. Concatenation
  gives the same final state and result, hence any finite sequence of cuts.

## Open obligations and assumptions

The proof quantifies over any 99-entry table, limit up to 65536 and callable
expander. `string` passes a slice of at most 8192 stack bytes and checks
its returned length against the remaining allowance before copying, even
for an arbitrary result. A test substitutes a claim of `usize::MAX`.
The public wrappers select the RFC table, HPACK budget and `expand` by review
and tests. The expander calls [HPACK's verified bit reader](hpack-proof.md)
with the same `huffman::TREE`. Every compressed string fits in the 65536-byte
section, the reader's input limit. The reader proves a bounded scan, including
EOS, padding and output exhaustion, for any tree. The concrete paths, wrapper
selection and translation to QPACK errors are tested, not assumed by the section
proof. Tests include compressed names and values, EOS, padding and exhaustion.
No clock, I/O, application callback or scheduler runs in the codec.

The RFC transcription and numeric error codes are tested, not axioms of the
proof. The bounds do not imply that every legal noncanonical integer must be
accepted: the implementation limits continuations to nine octets. The proof
is not an equivalence with all of RFC 9204's prose or an interoperability run.

## References and replay

The pinned h3 0.0.9 stateless decoder also rejects dynamic references. Its
encoder can shorten a literal with a static name; here only exact pairs use
indexes on output, keeping one literal form and preserving the explicit N
flag. Its prefix tests motivate maximum-width and unterminated cases. The
h2 0.4.21 changelog and sensitive exact-match regression motivate trying
**every** static pair with N set. Dynamic eviction and async driver strategies
do not apply. No reference code or new library is linked.

```sh
cargo +stable test --locked -p ritsu-http-proto --features unstable-h3 --lib h3::qpack
python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/qpack.rs
bash scripts/qpack-control.sh
cargo +stable check --locked --manifest-path fuzz/Cargo.toml --bin qpack
```

`features` runs the stable tests including corpus replay, `library-proofs`
discovers the root, `io-controls` mutates the production bodies, and `fuzz`
runs the same properties with libFuzzer.
