# Track H1 handler lifetime in the listener peer row

- Board ID: `handler-peer-row`; latest stage: Adopted · decision 0644.
- Rounds: 8; latest result: 10.325 allocations per open against the unchanged 10.5 ceiling, and 8 fewer idle bytes on both hosted Linux architectures.
- Next: Qualify the combined train without changing the open or idle limits.

## Round 8, 2027-01-04

**Plan:** Keep direct submission into the runtime's job box. Let the driver's seat own its `ConnectionHandlers` instead of retaining both that handle and a second `Arc<ConnectionEntry>`. Keep the listener's separate owner, the forced snapshot, and the handler publication and retirement code. Require one fewer allocation than `fd508458`, no higher idle bytes, and no additional request RMWs or locks.

**Do:** [Run 53346056699](https://github.com/mkusaka/ritsu/actions/runs/53346056699) compared `a4b9627d` against `fd508458`, with three fresh censuses on one free host per architecture using Rust 1.101.0. Book and listener projections checked locally, with the planted wrong rules rejected.

**Check:** Each Linux capture measured 10.325 allocations and 3,106.960 requested bytes per open, versus 11.325 and 3,114.960. Idle live bytes dropped 8, with or without a prior request. Served requests retained the same five allocations and the accepted 16 extra requested bytes versus pre-book morning. The driver's seat and the listener still keep separate references to the row. Both counts suites passed. The x86-64 and ARM64 Callgrind book-line tables were identical after excluding the changing controller PID; the job's raw text diff failed only on those PID lines. Release IR on macOS shows the listener's submission suspension layout grow from 1,888 to 3,728 B: one pending submission holds the connection future inline before the runtime boxes it. That growth is per listener, not per idle peer.

**Act:** Keep the compact seat and single job box. Retain the 10.5 open-allocation ceiling and record only the two accepted served reply-byte totals. Do not treat the allocation comparison as listener timing.

## Round 7, 2027-01-04

**Plan:** Keep the independently owned peer row. Unlike [the rejected socket-seat placement](accepted-socket-seat-placement.md), put nothing in `TcpStream` or its permit. Submit the connection directly into the runtime's existing job box without a separate pin box. Require at least one fewer allocation per open, ≤10.5 allocations per open, and no increase in idle bytes or request RMWs/locks.

**Do:** [Run 53344800370](https://github.com/mkusaka/ritsu/actions/runs/53344800370) compared `246a0805` against `fd508458` on hosted x86-64 and ARM64.

**Check:** 11.325 → 10.325 allocations per open, but open bytes and both idle readings rose by 8 on each architecture. The counts suite also flagged the two served reply-byte limits, which were still below the owner-accepted guard cost.

**Act:** Do not take the box removal alone. Remove the second peer-row handle from the driver's seat while keeping the listener's owner and the task's independent row.

## Round 6, 2027-01-04

**Plan:** Use a zero-sized registration for hand-served H1 only. Keep the real guard in both listeners and repeat the paired census and exact first/reuse windows against `44b3fd8e`.

**Do:** [Run 53342510556](https://github.com/mkusaka/ritsu/actions/runs/53342510556) measured `c116e695`, with three starts on each architecture. Stable 1.101.0 checked the ledger; the paired ARM64 fixed windows also used matching 1.100.0 and executed LSE receipts.

**Check:** Standalone H1 used 128 fewer bytes per 16 replies in all six windows on each architecture, with the same allocations, reallocations, RMWs and syscalls. Listener counts stayed at +16 requested bytes per reply and one extra allocation per open.

**Act:** [Decision 0671](../decisions.md#decisions) keeps registration out of hand-served H1, preserves the listener's cut and retirement, and leaves every recorded limit unchanged.

## Round 5, 2027-01-04

**Plan:** Split the macOS observation into the morning-train and handler-book deltas. Compare the night baseline, exact morning head and noon with clean builds on each Linux architecture.

**Do:** [Run 53341914118](https://github.com/mkusaka/ritsu/actions/runs/53341914118) compared `c8ae8745`, `44b3fd8e` and `ec8aba83`. The earlier run's census reused a build and was discarded.

**Check:** Morning matched night. The book added 16 requested bytes per reply and one allocation per open with unchanged open bytes, and reduced idle live bytes by 64. The [line attribution](../one-server.md#exact-allocation-follow-up-on-the-noon-train) separates the peer-row allocation from the existing guarded handler box.

**Act:** Keep the driver's independent row and the running handler's guard. Repair the standalone path, which should not carry either.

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
