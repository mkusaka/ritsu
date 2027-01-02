# Gate self shares and caller claims separately

- Board ID: `split-profile-leaf-caller-quality`; latest stage: Adopted.
- Rounds: 3; latest result: 23.68% bad caller stacks at 16 KiB.
- Next: Recheck on the next change to this workload.

## Round 3, 2027-01-02

**Plan:** Gate self shares and caller claims separately; Replay the linked control; original cutoff not recorded.

**Do:** [Profile criteria](../prof-assert.md#criteria-before-collecting-data); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The 23.68% bad-stack rate cannot decide whether the sampled addresses are usable, so keep the 5% leaf limit for self shares and require caller quality only when the question uses callers.

**Act:** [Decision 0586](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 2, 2027-01-02

**Plan:** Keep 16 KiB DWARF as the Linux default after the unwind screen; use the workload and limit in the linked record.

**Do:** [Follow-up results](../prof-assert.md#follow-up-results); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The same named workload refused 23.68% bad samples at 16 KiB, 22.54% at 32 KiB and 100% with frame pointers and shipped std, while LBR could not sample.

**Act:** [Decision 0584](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.

## Round 1, 2027-01-02

**Plan:** Compare Linux physical-symbol self shares and keep unwind alternatives experimental; use the workload and limit in the linked record.

**Do:** [Profile follow-up](../prof-assert.md#evidence-and-tuning); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The first fixture hid the planted function behind inline helpers and the named workload had 20.78% bad samples against 5%, so keep the gate intact and test four unwind settings without changing the default.

**Act:** [Decision 0583](../decisions.md#decisions) records this round as parked; later evidence: see the next round.
