# Track H1 handler lifetime in the listener peer row

- Board ID: `handler-peer-row`; latest stage: Adopted · decision 0644.
- Rounds: 4; latest result: 1.006× worst cell-median CPU.
- Next: Check exact counts on the combined train without resetting limits.

## Round 4, 2027-01-04

**Plan:** Use the driver peer row and explicit ownership; preserve the forced snapshot, moved tasks and handover. Replay against `bbcf284b`, Rust 1.101.0.

**Do:** [run 53310193348](https://github.com/mkusaka/ritsu/actions/runs/53310193348); `b7ae7b98`, 25 free Linux hosts per architecture.

**Check:** Worst median CPU 1.006×, p99 1.005×; all 16 cells passed. Mutex acquisitions fell from two to zero; x86 still executes one locked fence instruction.

**Act:** [Decision 0644](../decisions.md#decisions) qualifies the design. Keep exact Linux limits unchanged; the paired screen did not requalify them.

## Round 3, 2027-01-03

**Plan:** Keep standalone handlers out of the book without storing a config flag; macOS allocation fixture, not a CPU experiment.

**Do:** [Compile-time selector](https://github.com/mkusaka/ritsu/commit/60c7d039).

**Check:** The stored flag had grown the standalone allocation from 256 B to 264 B; no hosted CPU result.

**Act:** [Decision 0614](../decisions.md#decisions) removed the flag; the peer-row design superseded this selector.

## Round 2, 2027-01-02

**Plan:** Keep the same baseline, cells, runner policy and toolchain; signal only when the supervisor waits.

**Do:** [run 53280401962](https://github.com/mkusaka/ritsu/actions/runs/53280401962); `d1060ab8`; x86-64 finished and ARM64 stopped after two hosts.

**Check:** x86-64 train CPU 1.017×; incomplete ARM64 is not a pass.

**Act:** [Decision 0608](../decisions.md#decisions) keeps the signal change, not CPU qualification.

## Round 1, 2027-01-02

**Plan:** Price `a2181120` against `bbcf284b` in four small H1 `serve` cells; both architectures, Rust 1.101.0; CPU ≤1.01×, p99 ≤1.05×.

**Do:** [run 53247282782](https://github.com/mkusaka/ritsu/actions/runs/53247282782); both qualifying Linux architectures.

**Check:** ARM64 window CPU was 1.024×; p99 and the CPU duplicates passed.

**Act:** Reject the initial listener-wide book on CPU; remove the unnecessary notification lock.
