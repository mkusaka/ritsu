# Trim TLS receive capacity after a quiet interval or a run of small records

- Board ID: `tls-idle-receive-trim`; latest stage: Rejected.
- Rounds: 2; latest result: Up to 18,529 adapter bytes returned by the opt-in; no qualified hot-path trigger.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2026-12-31

**Plan:** Trim TLS receive capacity after a quiet interval or a run of small records; Replay the linked control; original cutoff not recorded.

**Do:** [Post-bulk screen](../https-memory.md#post-bulk-idle-reclamation); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The promoted opt-in can return at most 18,529 adapter bytes in the upload census; rustls's 28,672-byte shrink lacks a trim contract and a live-idle trigger that leaves busy work unchanged.

**Act:** [Decision 0407](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2026-12-31

**Plan:** Release the empty TLS receive buffers at every HTTPS idle boundary; use the workload and limit in the linked record.

**Do:** [Held HTTPS memory](../https-memory.md#what-can-be-returned-when-a-connection-parks); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** The 18,432-byte adapter window would have to regrow on recurring large requests, a rustls probe adds work at each wait, and a shared loan can retain an unread suffix across a suspended read.

**Act:** [Decision 0399](../decisions.md#decisions) closes this approach; later evidence: see the next round.
