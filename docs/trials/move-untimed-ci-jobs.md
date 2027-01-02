# Run untimed Linux CI off the shared hosted pool

- Board ID: `move-untimed-ci-jobs`; latest stage: Adopted.
- Rounds: 3; latest result: ≈519 gross hosted minutes moved.
- Next: Recheck on the next change to this workload.

## Round 3, 2027-01-02

**Plan:** Run untimed Linux CI off the shared hosted pool; Replay the linked control; original cutoff not recorded.

**Do:** [Runner policy and job samples](../ci.md#hosted-minutes-moved-in-january-2027); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Moving untimed jobs and packaging release builds with checked hashes transfers about 519 gross hosted minutes across the sampled runs while preserving the 20-slot pool for hosted timings, audit and untrusted forks.

**Act:** [Decision 0497](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 2, 2026-12-30

**Plan:** Checks on Linux, fuzzing and the deep checks use a machine with 8 CPUs outside the shared limit, named by LONG_RUNNER; use the workload and limit in the linked record.

**Do:** [CI](../ci.md#the-scarce-resource); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Their jobs started within 16 s, while the same suites waited 3.5 to 5 minutes for GitHub's runners. Measurements stay, or their numbers could not be compared with earlier ones. This lifts the limit to short jobs in 0210.

**Act:** [Decision 0211](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.

## Round 1, 2026-12-29

**Plan:** The first job and the decision can use another runner, named by the repository variable SHORT_RUNNER; use the workload and limit in the linked record.

**Do:** [CI](../ci.md#the-scarce-resource); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Each does about a minute of work or less but waited up to 14 and 21 minutes for a GitHub runner. The other machine passed the same 1,365 tests in 199 and 222 s against 237 s, but only one job ran there at a time, so the long suites stay.

**Act:** [Decision 0210](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
