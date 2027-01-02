# kqueue with edge triggers on macOS

- Board ID: `mac-poll-vs-kqueue`; latest stage: Adopted.
- Rounds: 2; latest result: 12.5 µs p50 with kqueue.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-27

**Plan:** kqueue with edge triggers on macOS; Replay the linked control; original cutoff not recorded.

**Do:** [measurement](../io.md#macos-readiness); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** With 2,000 idle connections p50 fell from 16,488 to 12.5 µs on a loaded Mac.

**Act:** [Decision 0023](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-27

**Plan:** A poll(2) driver on macOS; use the workload and limit in the linked record.

**Do:** [former driver](../io.md#former-poll-driver); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Each event scanned all waiting sockets.

**Act:** [Decision 0022](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
