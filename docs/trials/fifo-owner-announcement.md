# Use local queue announcements and constrain contending retry

- Board ID: `fifo-owner-announcement`; latest stage: Rejected.
- Rounds: 2; latest result: 1.119× present CPU with unrestricted retry.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2027-01-02

**Plan:** Let every contending queue peer retry independently; Reject held-help failure or >1.03× burst CPU.

**Do:** [Unrestricted trial](../tokio-burst-gap.md#unrestricted-retry-pilot); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The shutdown/spawn test hit 20,000 Loom branches, stable timed out after 2,700 s and burst CPU was 1.119× present. Serialize slow retries after withdrawing.

**Act:** [Decision 0639](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2027-01-02

**Plan:** Try a local announcement and peer reservation on the same FIFO; use the workload and limit in the linked record.

**Do:** [Queue counts](../tokio-burst-gap.md#round-three-counts); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Preserve visible half-steals with 0 common owner RMWs and 1 uncontended victim CAS, but count 3.976 SC fences per reply and allow stalls behind a visitor.

**Act:** [Decision 0635](../decisions.md#decisions) records this round as parked; later evidence: see the next round.
