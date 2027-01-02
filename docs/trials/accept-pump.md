# Run acceptance as its own movable task

- Board ID: `accept-pump`; latest stage: Parked · tested design rejected.
- Rounds: 2; latest result: 1.089× present ARM64 CPU.
- Next: Reopen only as a fallback if matched fresh-connection CPU exceeds 1.10× present. This does not relax the pump's own acceptance limits.

## Round 2, 2027-01-02

**Plan:** Lend only the accept pump; use `b49c2505`, Rust 1.101.0 and five hosts per architecture. Preserve stop, drain, seats and blocked-poll help.

**Do:** [run 53311742170](https://github.com/mkusaka/ritsu/actions/runs/53311742170); [Listener report](../supervisor-handoff.md#paired-screen-results).

**Check:** ARM64 fresh CPU was 1.089× present after saving 14.6% versus moving. First rescue turn took about 11 ms; x86-64 reuse did not qualify.

**Act:** [Decision 0658](../decisions.md#decisions) rejects the tested pump. Keep the caller-owned listener.

## Round 1, 2027-01-02

**Plan:** Move the entire public supervisor onto a worker; compare fresh H1 with two workers. The caller no longer does accept-loop work.

**Do:** [Listener controls](../fresh-lifecycle.md#the-price-of-a-second-worker).

**Check:** Moving/present narrowed to 1.054×; moving/Tokio was still 1.737×.

**Act:** Reject the full-supervisor move as a CPU fix; retain caller-owned shutdown in the next arm.

Archived branch evidence: `origin/exp/stage2-attribution` at [`1a91f43c`](https://github.com/mkusaka/ritsu/commit/1a91f43cee7b5db20c01e3cbd33edd5886fee4d14b69ea8d79d6b02bf1bb663e).
