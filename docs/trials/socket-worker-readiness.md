# Move readiness service from a reactor to socket owners

- Board ID: `socket-worker-readiness`; latest stage: Adopted.
- Rounds: 2; latest result: +10–44% replies/s on the accepted default.
- Next: Recheck on the next change to this workload.

## Round 2, 2026-12-27

**Plan:** Workers wait for their own sockets by default; Repeat 1,000 busy connections; reject a required limit miss.

**Do:** [details](../decisions/0012-worker-driver.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Two complete evaluations broke no limit, with 10 to 44% more replies per second at 1,000 busy connections.

**Act:** [Decision 0012](../decisions.md#decisions) records this round as adopted; Recheck on the next change to this workload.

## Round 1, 2026-12-26

**Plan:** A reactor thread waits for all sockets by default; use the workload and limit in the linked record.

**Do:** [placement experiment](../io.md#linux-placement-decision); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Each event had to cross from that thread to the worker.

**Act:** [Decision 0011](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
