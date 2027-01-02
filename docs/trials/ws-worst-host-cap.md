# Integrate the screened WebSocket repair after the main merge

- Board ID: `ws-worst-host-cap`; latest stage: Adopted.
- Rounds: 2; latest result: 15/15 screened cases after repair.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-01

**Plan:** Integrate the screened WebSocket repair after the main merge; Replay the linked control; original cutoff not recorded.

**Do:** [Screen and merge check](../websocket-cost.md#passing-screen-and-integration); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The repaired code passed 15/15 under the unchanged rules and the main merge preserved ready I/O and polls, with a stable ARM64 fragment slope 0.27% higher and small-train counts within the observed noise.

**Act:** [Decision 0464](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2027-01-01

**Plan:** Repeat the failed WebSocket pair or waive its worst-host cap; use the workload and limit in the linked record.

**Do:** [Miss and power](../websocket-cost.md#fragment-tail-miss-and-next-pilot); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Three 7763 hosts missed the predefined 1.20 cap, while relabeling unchanged builds could cross it in 5 of 24 comparisons on that CPU; the miss stands and a confirmation rule needs its own future calibration.

**Act:** [Decision 0463](../decisions.md#decisions) closes this approach; later evidence: see the next round.
