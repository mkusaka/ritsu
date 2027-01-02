# Compare alternative task-cell representations with typed rights

- Board ID: `task-rights-value-cell`; latest stage: Alternatives rejected; typed rights retained.
- Rounds: 3; latest result: Atomic pinned box: +22% spawn instructions and +26% RSS.
- Next: Retain typed rights until a representation clears both cost and correctness.

## Round 3, 2027-01-02

**Plan:** Compare typed rights to five alternative task cells on the native Send fixture; require one allocation, correct final destruction and no priced turn or resident-byte regression.

**Do:** [Six-cell comparison](../task-core-prototype.md#six-native-send-task-cells) at `d13c00e3`; `perf/task-cell/count.py`.

**Check:** Pinned box adds an allocation; erased cell misses drop; mutex take/restore adds four turn RMWs; AtomicCell fails to supply exclusivity; atomic box adds 22% spawn instructions.

**Act:** Keep typed rights; none of the alternatives clears both the cost and correctness checks.

## Round 2, 2026-12-28

**Plan:** Use a mutex guard to hold a task-cell right rather than pass a value.

**Do:** [Prototype comparison](../task-core-prototype.md#results).

**Check:** Spawn and join cost 3% and 15% more.

**Act:** [Decision 0103](../decisions.md#decisions) rejects the mutex guard.

## Round 1, 2026-12-28

**Plan:** Use typed rights instead of plain task cells; require ≤3% overhead under server load and ≤10% for spawn and join.

**Do:** [Prototype comparison](../task-core-prototype.md#results).

**Check:** Server load within 1.6%; spawn and join 0.98× and 0.96× of plain cells.

**Act:** [Decision 0102](../decisions.md#decisions) retains typed rights.
