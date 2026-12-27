# 0025 io_uring

**Question.** Where should Ritsu use io_uring?

| Option | Result |
| --- | --- |
| Positional file I/O with one ring thread, feature `uring` | Built, opt-in |
| Automatic choice with fallback to blocking threads | In the plan, not built |
| Sockets | Not built. No reason recorded, not in the available logs |

**What was tried.** Cached reads of 4 KiB at depth 32, median ms for 4,096 reads.

| Run | Ring, fresh / pooled | Blocking, fresh / pooled |
| --- | ---: | ---: |
| [aa9fae14](../files.md#fresh-and-pooled-reads-at-depth) | 7.29 / 7.86 | 11.29 / 7.64 |
| [d80c1787](../files.md#repeat-on-d80c1787) | 7.44 / 7.47 | 6.94 / 5.81 |

At depth one there was [no clear advantage](../files.md#native-run-at-22fbe1d2). The runs
disagree about which is faster at depth 32. No test covers a real disk or durable writes.

**Decision.** The program chooses the backend. There is no silent fallback.

**Why.** A write whose result is unknown must not be repeated on another backend, see
[the plan](../plan.md#native-io-and-runtime-completeness). The ring also needs its own
rules for buffers, lost completions and shutdown, which are
[documented](../uring.md#loss-and-recovery). Some systems deny the setup of a ring.

**Tried within it.** The first driver used tokio-uring. A direct driver replaced it.
Storage on demand was the default for a short time, see 0026.

**What would change it.** A gain with a cold device or many files. In the
[prototype](../task-core.md#driver-two-candidates), completions enter through the driver.
