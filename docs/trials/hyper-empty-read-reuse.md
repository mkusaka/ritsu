# Reuse the would-block observation for Hyper HTTP/2 reads

- Board ID: `hyper-empty-read-reuse`; latest stage: Parked.
- Rounds: 1; latest result: ARM64 HTTP/1.1 guard 1.157× CPU despite H2 serial savings.
- Next: Keep the control until the paired repeat clears both unrelated guards.

## Round 1, 2026-12-30

**Plan:** Reuse the would-block observation for Hyper HTTP/2 reads; Four new hosts; reject any secondary CPU ratio above 1.03×.

**Do:** [Branch report](https://github.com/mkusaka/ritsu/blob/cc2fc853c524a7e32062c8946210564577b7e12f285236c3cbdefc85309d0443/docs/http2-cpu.md#first-screen-and-the-repeat); see the report for the matched control, hosts, revision and toolchain.

**Check:** ARM64 HTTP/1.1 guard 1.157× CPU despite H2 serial savings.

**Act:** Parked; Keep the control until the paired repeat clears both unrelated guards.

Archived branch evidence: `origin/exp/empty-reads` at [`cc2fc853`](https://github.com/mkusaka/ritsu/commit/cc2fc853c524a7e32062c8946210564577b7e12f285236c3cbdefc85309d0443).
