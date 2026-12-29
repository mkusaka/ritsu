# HPACK verification ledger

The [production codec](../crates/ritsu-http-proto/src/h2/hpack/mod.rs) receives one complete block. The [Verus root](../crates/ritsu-http-proto/proofs/hpack.rs) imports production code by path. A proved operation does not imply its callers meet its preconditions.

| Property | Production function | Evidence at entry | If wrong, a peer could… |
| --- | --- | --- | --- |
| Total decode, progress and sticky failure on arbitrary bytes | `Decoder::decode`, `fields`, `number`, `string` | Tested; caller invariants assumed | stall a worker, panic or reuse poisoned state |
| Bound wire and head to 65536 each, trailers to 8192, 100 occurrences, 8192 name + value per occurrence, plus 32 charged each | `fields`, `charge`, `append` | Charge and append accounting proved; composition tested | amplify small references into excessive copies |
| Table ≤4096, legal leading resizes and RFC 7541 newest-first state after each instruction | `fields`, `evict`, `insert` | Maximal retained prefix proved for eviction; insertion size and prefix proved; updates tested | desynchronize future requests or retain stale data |
| Resolve exactly static 1–61 and live dynamic offsets from 62 | `slot`, `Decoder::get` | Offset proved, contents tested | substitute another header |
| Exact prefix and base-128 value, reject truncation, overflow and >10 octets | `integer`, `accumulate` | Consumed bounds and checked arithmetic proved, parser tested | misdirect an index or length |
| Prefix-free Appendix B, inverse on padded code streams, reject EOS and illegal padding, bounded writes | `huffman::tree`, `huffman::decode` | Const assertions and tests | corrupt headers or exhaust output space |
| Round trip within budgets; never index sensitive fields | `encode`, `prefix`, `raw`, `fields` | Tested | expose secrets to compression state or alter forwarded headers |
