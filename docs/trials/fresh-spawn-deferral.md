# Defer local spawn calls until the next poll

- Board ID: `fresh-spawn-deferral`; latest stage: Rejected.
- Rounds: 1; latest result: About 11 ms held in the model.
- Next: Require an immediate or independently bounded offer.

## Round 1, 2027-01-02

**Plan:** Defer local spawn calls until the next poll; Block the spawning parent with one free sleeping peer; reject held help >3 ms.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md#deferred-local-spawn-rejected-before-timing); see the report for the matched control, hosts, revision and toolchain.

**Check:** About 11 ms held in the model.

**Act:** Rejected; Require an immediate or independently bounded offer.

Archived branch evidence: `origin/exp/stage2-attribution` at [`1a91f43c`](https://github.com/mkusaka/ritsu/commit/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e).
