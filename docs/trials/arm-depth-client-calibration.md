# Use one server worker to calibrate hosted ARM64 queue depths

- Board ID: `arm-depth-client-calibration`; latest stage: Adopted.
- Rounds: 1; latest result: 99/100 Tokio rounds hit client limits at the worse two-worker depth.
- Next: Do not compare a saturated client with a server result.

## Round 1, 2027-01-02

**Plan:** Use one server worker to calibrate hosted ARM64 queue depths; Reject client saturation; keep depths and send rate defined per server worker.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110/docs/task-core-swap-checks.md#depth-reviews-and-small-loads); see the report for the matched control, hosts, revision and toolchain.

**Check:** 99/100 Tokio rounds hit client limits at the worse two-worker depth.

**Act:** Adopted; Do not compare a saturated client with a server result.

Archived branch evidence: `origin/exp/arm-burst-cpu` at [`0b61fab5`](https://github.com/mkusaka/ritsu/commit/0b61fab580cf8bc98ca4af9a89df528d326ac9c4e3336ae82ac934870cb20110).
