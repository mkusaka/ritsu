# Validate the recorded event before launching a Linux workload

- Board ID: `preflight-profile-event`; latest stage: Adopted.
- Rounds: 2; latest result: 2 successful perf probes substituted task-clock.
- Next: Recheck on the next change to this workload.

## Round 2, 2027-01-02

**Plan:** Validate the recorded event before launching a Linux workload; Replay the linked control; original cutoff not recorded.

**Do:** [Follow-up results](../prof-assert.md#follow-up-results); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Two perf probes exited 0 but silently substituted task-clock for cycles, so a successful open is not enough to label the profile.

**Act:** [Decision 0585](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2027-01-02

**Plan:** Fall back to CPU-clock without mixing it with cycles; use the workload and limit in the linked record.

**Do:** [Profile follow-up](../prof-assert.md#evidence-and-tuning); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The first x86-64 host could collect software CPU time but not cycles and the ARM64 failure had no visible diagnostic, so preflight each event separately and label the actual unit.

**Act:** [Decision 0582](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
