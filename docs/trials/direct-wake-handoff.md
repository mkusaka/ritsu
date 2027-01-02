# Bypass a queue hop and confirm a possible stall earlier

- Board ID: `direct-wake-handoff`; latest stage: Inconclusive; control retained.
- Rounds: 2; latest result: 1.1069× Tokio CPU at 1,000 connections on ARM64.
- Next: Keep the control unless a later handoff clears the same CPU and help bars.

## Round 2, 2026-12-30

**Plan:** Confirm a possible stall after 700 µs instead of waiting for the ordinary lookout; keep three code arms and repeat on both architectures.

**Do:** Both paired runs at `3c8925d2` in [Branch report](https://github.com/mkusaka/ritsu/blob/9e8e53df415e52f177f42939a203ebb79fac3bb8dcc8966adec2ba8e3a2a41b2/docs/direct-handoff.md#confirmation-at-3c8925d2).

**Check:** CPU remained 1.0931× and 1.1069× Tokio at the two ARM64 burst depths.

**Act:** Inconclusive for promotion; keep the control.

## Round 1, 2026-12-30

**Plan:** Compare bypassing the queue for foreign wakes and separating deadlines with the unchanged prototype; screen closed, paced and blocked-worker cases.

**Do:** Revisions and both Linux runs in [Branch report](https://github.com/mkusaka/ritsu/blob/9e8e53df415e52f177f42939a203ebb79fac3bb8dcc8966adec2ba8e3a2a41b2/docs/direct-handoff.md#results-at-875df8a6).

**Check:** The original timing did not qualify promotion; see the per-host rows.

**Act:** Check whether quiet confirmation restores held help without buying a CPU miss.

Archived branch evidence: `origin/exp/direct-handoff-2` at [`9e8e53df`](https://github.com/mkusaka/ritsu/commit/9e8e53df415e52f177f42939a203ebb79fac3bb8dcc8966adec2ba8e3a2a41b2).
