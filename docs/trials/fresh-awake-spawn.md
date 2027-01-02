# Prefer awake workers for external fresh spawns

- Board ID: `fresh-awake-spawn`; latest stage: Rejected.
- Rounds: 2; latest result: not recorded.
- Next: Revisit only if first-poll handoffs actually fall.

## Round 2, 2027-01-02

**Plan:** Retest the awake-first worker selection against a duplicate on a stable host.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md#retimed-arm64-readout).

**Check:** No repeatable reduction beyond duplicate spread.

**Act:** Reject this as a fresh-connection CPU repair.

## Round 1, 2027-01-02

**Plan:** Prefer an awake seat on external spawn; hold workload and worker count fixed.

**Do:** [Initial pilot](https://github.com/mkusaka/ritsu/blob/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e/docs/fresh-spawn-trial.md).

**Check:** Initial signal required a same-host retest; qualifying effect not recorded.

**Act:** Repeat before treating seat placement as the cause.

Archived branch evidence: `origin/exp/stage2-attribution` at [`1a91f43c`](https://github.com/mkusaka/ritsu/commit/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e).
