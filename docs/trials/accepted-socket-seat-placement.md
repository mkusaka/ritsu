# Store the accepted socket’s admission seat

- Board ID: `accepted-socket-seat-placement`; latest stage: Rejected.
- Rounds: 2; latest result: 1 extra allocation with rejected TcpStream field.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2027-01-02

**Plan:** Hold the place in a field of `TcpStream`, as a shared allocation for each connection; Replay the linked control; original cutoff not recorded.

**Do:** [admission](../fair-admission.md#a-limit-for-each-address); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** It added 16 bytes to every stream, 32 to the echo future and one allocation for each accepted connection, over seven count limits.

**Act:** [Decision 0594](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2027-01-02

**Plan:** A connection keeps its place in `max_connections` until its socket closes, also after an upgrade or handoff, with the place held by the socket's registration; use the workload and limit in the linked record.

**Do:** [admission](../fair-admission.md#a-limit-for-each-address); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** Five WebSockets stayed open at a limit of two and a permit that the application carries is easy to lose, while this costs no allocation, 16 bytes for each registration and 16 more for each idle WebSocket.

**Act:** [Decision 0592](../decisions.md#decisions) records this round as adopted; later evidence: see the next round.
