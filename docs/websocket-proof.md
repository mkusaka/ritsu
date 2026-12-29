# WebSocket proof obligations

| Property | Production path | Initial evidence | If it fails |
| --- | --- | --- | --- |
| No panic on any bytes; enforce frame and cumulative message limits before buffering | `Decoder::advance`, `parse_header` | Tested: frame limits and generated noise | A peer can stop a worker or exhaust memory |
| Reject RSV, unknown opcodes, wrong mask side, fragmented or long control, non-minimal or overflowing length and wrong continuation order | `parse_header` | Tested: malformed corpus | Peers disagree on boundaries or message type |
| Same events for every split, exactly one delivery of the ordered plain bytes | `advance`, `finish`, `Inbound::step` | Tested: split examples and generated messages | A peer can splice, duplicate or suppress messages |
| Mask twice restores input; bulk and scalar bytes agree | `apply_mask`, `extend_masked` | Tested: splits and reference decoder | Corrupt payload at a chunk boundary |
| Complete text and close reasons are UTF-8 for every split; close code is legal | `Utf8::push`, `finish`, `parse_close` | Tested: malformed corpus | Invalid text or status reaches an application |
| Close is terminal for data in both directions | `advance`, `Encoder::encode`, `Outbound::apply`, `load` | Tested in part; session ordering assumed | Data crosses a shutdown boundary |
| Legal output and decode after encode returns the message | `Encoder::encode`, `Decoder::decode` | Tested: generated round trips | Peer rejects output or receives different data |

Verus can check ordinary Rust header and fragmentation decisions. The I/O driver, allocation and clock are outside that proof. Tests alone do not establish any row for arbitrary streams.
