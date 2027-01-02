# Raise the opening H2 grant to 100 stream windows

- Board ID: `h2-100-stream-grant`; latest stage: Rejected.
- Rounds: 2; latest result: 52 peers exhaust the 512 MiB budget.
- Next: Repeat only with a change that addresses the recorded miss.

## Round 2, 2027-01-02

**Plan:** Open the HTTP/2 connection window with one grant of 100 stream windows; Replay the linked control; original cutoff not recorded.

**Do:** [Why dropped](../http2-window-sharing.md#the-larger-grant-is-dropped); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** It lets 52 instead of about 111 connections of unread bodies fill the 512 MiB server budget, and resistance to a hostile peer counts more here; its gate had also missed once (x86-64 p99 at 100 streams, 1.064 against 1.05) without showing a slowdown, and is not run again.

**Act:** [Decision 0472](../decisions.md#decisions) closes this approach; Repeat only with a change that addresses the recorded miss.

## Round 1, 2026-12-30

**Plan:** Size the HTTP/2 opening receive grant for 100 stream windows; use the workload and limit in the linked record.

**Do:** [Window sharing](../http2-window-sharing.md); base revision, command, hosts and toolchain are not separately recorded in the decision.

**Check:** A reader beside 17 unread bodies consumed 65,536 instead of 0 bytes, but the connection could hold 5,504,924 more bytes and upload throughput was unmeasured until 0472 timed it.

**Act:** [Decision 0346](../decisions.md#decisions) records this round as superseded; later evidence: see the next round.
