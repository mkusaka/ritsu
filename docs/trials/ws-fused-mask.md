# Fuse WebSocket append and block masking

- Board ID: `ws-fused-mask`; latest stage: Adopted.
- Rounds: 4; latest result: Latest tail change saved <10 ns/message; 125 B still missed the 3% gate.
- Next: Recheck on the next change to this workload.

## Round 4, 2026-12-30

**Plan:** Stage the masked remainder before appending; Replay the linked control; original cutoff not recorded.

**Do:** [Trial](../http-framing.md#mask-and-chunk-follow-up-obligations); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Replacing 13 checked pushes with one bounded copy still misses the 3% gate at 125 B (1.0988 versus 1.1029 in separate runs). Accepted, because the difference is below 10 ns per message. No additional trust.

**Act:** [Decision 0282](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 3, 2026-12-30

**Plan:** Fuse WebSocket append with a trusted whole-block iterator; use the workload and limit in the linked record.

**Do:** [Trial](../http-framing.md#mask-and-chunk-follow-up-obligations), [trust](../tcb.md#websocket-mask-append); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Two passes cost 44.8% extra CPU at 1 MiB. The trusted iterator gives ratios of 0.9996 at 1 MiB and 1.0287 at 4 KiB, where only 2 of 4 hosts pass the 3% gate. The split, XOR and tail stay verified.

**Act:** [Decision 0281](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

## Round 2, 2026-12-30

**Plan:** Guard the last legal 16-byte mask start rather than widen the slice or append in pieces; use the workload and limit in the linked record.

**Do:** [Assembly and counts](../http-framing.md#mask-and-chunk-follow-up-obligations); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Not sufficient for append: even with 64 bytes per branch, CPU ratios were 1.1776 and 1.4480 at 4 KiB and 1 MiB. Retain the guard in place.

**Act:** [Decision 0271](../decisions.md#decisions) closes this approach; later evidence: see the next round.

## Round 1, 2026-12-30

**Plan:** Append once before verified in-place masking; use the workload and limit in the linked record.

**Do:** [HTTP/1 proof costs](../http-framing.md#http1-proof-costs); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Against the pre-proof control, 4 KiB and 1 MiB ratios fell from 2.34 and 2.49 to 1.32 and 1.39 in separate runs. Only 125 B now passes the 3% gate.

**Act:** [Decision 0269](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
