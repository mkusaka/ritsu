# Pin workers to repair fresh-connection CPU

- Board ID: `fresh-pinned-workers`; latest stage: Rejected.
- Rounds: 1; latest result: 0.027 migrations/connection at the high end after pinning.
- Next: Keep pinning as an attribution control only.

## Round 1, 2027-01-02

**Plan:** Pin workers to repair fresh-connection CPU; Require a repeatable CPU reduction beyond duplicate spread.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md#retimed-arm64-readout); see the report for the matched control, hosts, revision and toolchain.

**Check:** 0.027 migrations/connection at the high end after pinning.

**Act:** Rejected; Keep pinning as an attribution control only.

Archived branch evidence: `origin/exp/stage2-attribution` at [`1a91f43c`](https://github.com/mkusaka/ritsu/commit/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e).
