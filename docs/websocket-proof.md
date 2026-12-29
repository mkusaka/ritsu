# WebSocket proof obligations

| Property | Production path | Evidence | If it fails |
| --- | --- | --- | --- |
| No panic on any bytes; enforce frame and cumulative message limits before buffering | `Decoder::advance`, `read_header`, `consume` | Proved: header budgets and payload counters. Open: decoder invariant; tested on noise | A peer can stop a worker or exhaust memory |
| Reject RSV, unknown opcodes, wrong mask side, fragmented or long control, non-minimal or overflowing length and wrong continuation order | `read_header`, `header` | Proved: header rejection given the current fragment state. Open: correspondence to prior events. Tested: malformed corpus | Peers disagree on boundaries or message type |
| Same events for every split, exactly one delivery of the ordered plain bytes | `advance`, `finish`, `Inbound::step` | Proved: payload window split. Open: event trace; tested on generated messages | A peer can splice, duplicate or suppress messages |
| Mask twice restores input; bulk and scalar bytes agree | `apply_mask`, `extend_masked` | Open; tested: splits, alignment, inversion and reference decoder | Corrupt payload at a chunk boundary |
| Complete text and close reasons are UTF-8 for every split; close code is legal | `Utf8::push`, `finish`, `parse_close` | Proved: close code and reason boundary. Open: UTF-8; tested on malformed corpus and paired splits | Invalid text or status reaches an application |
| Close is terminal for data in both directions | `advance`, `Encoder::encode`, `Outbound::apply`, `load` | Proved: encoder rejects every later frame. Open: decoder and session ordering | Data crosses a shutdown boundary |
| Legal output and decode after encode returns the message | `Encoder::encode`, `Decoder::decode` | Proved: structural admission and first-byte round trip. Open: full wire round trip; tested on generated messages | Peer rejects output or receives different data |

## Whole-machine obligations

| Property | Production path | Starting evidence | If it fails |
| --- | --- | --- | --- |
| Held message bytes plus outstanding data payload equal the live charge; control bytes stay separate | `Decoder::advance`, `finish` | Counters proved, storage tested | A peer bypasses a limit |
| Splitting preserves events, first error and consumption, including empty frames and terminal calls | `decode`, `advance` | Window proved, traces tested; `Err` has no count | One input has two interpretations |
| Bytewise XOR at arbitrary phase, append and inverse | `turned`, `apply_mask`, `extend_masked` | Tested | A peer changes bytes across a split |
| Accept exactly complete UTF-8 at FIN, reject impossible prefixes immediately | `Utf8::push`, `is_complete`, `parse_close` | Tested; checked conversion needs a std contract | Invalid text is delivered |
| Opposite roles recover legal messages in all three length forms; close is terminal | `Encoder::encode`, `Decoder::decode` | First byte and sender admission proved, wire tested | Messages change or follow shutdown |

## What Verus checks

The [root](../crates/ritsu-ws/proofs/websocket.rs) loads the [production rules](../crates/ritsu-ws/src/frame/rules.rs) directly. `header` takes a 1–14 byte prefix in a fixed array and a prior size within the message limit. Pending means another byte fits. Success requires a legal first byte for the supplied open state, correct mask side and key bytes, enough input, and a minimal big-endian length with bit 63 clear. Control frames are final and at most 125 bytes, independent of data limits. Data admission checks the frame limit and charges exactly the new length or the continuation sum without overflow. Errors and pending prefixes leave the charge unchanged. This is a safety result, not proof of earliest error or acceptance of every valid header.

`read_header` loops over real input until admission, rejection or exhaustion. It starts with fewer than 14 buffered bytes. On success the new prefix is exactly the old prefix followed by the input it consumed. Pending consumes all input and leaves room for the next byte. The `receive` witness composes this loop with the first payload slice, proving progress and the bounds on that slice even when the header ends at the last available byte.

`consume` advances both bounded offsets by the same amount until either boundary. The root calls it once and twice at an arbitrary cut and proves equal final payload count and equal concatenated wire prefix. The caller must start with valid offsets. `scripts/sync-control.sh` changes production decisions without touching contracts and requires postcondition failures.

`Encoder::new` starts open for new messages, with no unfinished fragment. `begin` checks every transition before output: mask side, control FIN and length, continuation order and terminal close. Rejection preserves the entire state. Success sets the exact fragmentation and terminal flags and returns the actual first byte written by `encode`. The root hands that byte to the production `start` parser and recovers the original FIN and opcode for a peer at the same fragmentation boundary.

`close_prefix` returns no status only on empty input, rejects one byte and otherwise checks the big-endian code against 1000–1003, 1007–1014 and 3000–4999. It returns the exact suffix after the two bytes, not a validated reason. Verus also checks `no_unwind` for the header loop and admission rules, counter update, encoder transition and close prefix. These guarantees do not extend to their callers.

## Open composition obligations

- **Decoder safety and storage:** `advance` resets the header and selects the partial message; `decode` latches failure. The attempted loop invariant tracked input position, header room, payload progress and size. Verus lacks `Vec::extend` on `FlatMap` and the UTF-8 operations below. Next relate the partial type to prior FIN/opcodes and retained bytes plus pending UTF-8 tail to the charge across each append and reset. This bounds logical contents, not allocator capacity. Allow the separate control buffer and fixed header.
- **Split invariance and exactly-once delivery:** the window proof stops before mutation and `finish` takes ownership of `partial`. Verus rejected `mem::take` and `mem::replace`; a `mem::swap` trial passed translation but the composition still needs the mask and UTF-8 contracts below. Next use that swap to relate fragment bytes to the emitted event and empty successor, then induct over `advance` including zero-length frames, latched errors and the unconsumed suffix.
- **Mask inversion and fast/scalar agreement:** `as_chunks`, `zip`, `from_fn` and `flat_map` hide the bulk/tail partition from the current proof. Next establish slice and iterator contracts for both 16-byte paths and prove index `(offset + i) mod 4` before composing two XORs. Do not replace the bulk path with a scalar loop for proof convenience.
- **UTF-8 and close validity:** `Utf8::push` branches on `from_utf8` error metadata. Verus rejected `Utf8Error` and both accessors. Next specify `valid_up_to` and `error_len`, prove the retained suffix is an incomplete character of at most three bytes, and connect the final check to the reason from `close_prefix`.
- **Terminal close:** `finish` latches the peer close, but `Outbound` contains an unsupported `Instant`, can have a pending chunk and owes a close reply. Next distinguish data from handshake traffic, track queued and in-flight writes and prove no new data admission or later delivery after peer close. Literal silence would forbid the required reply.
- **Encoder and round trip:** raw `encode` accepts byte slices, not validated text or close payloads. Verus lacks `u16` and `u64` `to_be_bytes` specifications. Next relate serialized lengths and payloads to `header` and `finish` for legal messages within peer limits, opposite roles and fresh client keys. Arbitrary raw text cannot satisfy that theorem.

## Reproduction

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-ws/proofs/websocket.rs` and `bash scripts/check.sh affected`. The library proof glob includes the root. The WebSocket section of `scripts/sync-control.sh` runs in `io-controls`. The [frame tests](../crates/ritsu-ws/tests/frame.rs) vary storage alignment independently of key phase, including offset `usize::MAX`, and check an untouched prefix and suffix as well as two applications.

The [trusted boundaries](tcb.md) include Rust, Verus and vstd. Allocation success, standard collections and string operations, key generation, clocks, I/O and user code are not proved. No timing or end-to-end protocol proof is claimed.
