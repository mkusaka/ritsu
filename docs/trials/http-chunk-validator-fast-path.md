# Inline the HTTP/1 head wrapper with reservation and finish

- Board ID: `http-chunk-validator-fast-path`; latest stage: Adopted.
- Rounds: 2; latest result: 0.9608× combined median CPU.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-30

**Plan:** Inline the HTTP/1 head wrapper with reservation and finish; Replay the linked control; original cutoff not recorded.

**Do:** [Assembly and counts](../http-framing.md#mask-and-chunk-follow-up-obligations); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Avoiding the intermediate result reduces the request parser stack adjustment by 96 bytes on x86_64 and 112 on arm64. With 0270 the worst upload ratio was 1.0130.

**Act:** [Decision 0272](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-30

**Plan:** Skip chunk extension validation only for the empty suffix; use the workload and limit in the linked record.

**Do:** [Follow-up](../http-framing.md#mask-and-chunk-follow-up-obligations); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Avoid 25 validator instructions per upload. With 0272 the median CPU ratio was 0.9608; all four hosts passed, without isolating the guard.

**Act:** [Decision 0270](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
