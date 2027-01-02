# Can CI check that an abstraction is free?

**Decided on 2026-12-29:** the `counts` suite has [limits](../perf/baseline/limits.csv) for the instructions of four
operations, 1% above the value of a pinned compiler. ir-assert and pairs of machine code were tried and
refused as a gate. Pairs stay useful by hand while writing a wrapper.

| Operation, one worker | Instructions | Limit | Spread | New core, no limit |
| --- | ---: | ---: | ---: | ---: |
| Spawn and join | 3,280 | 3,312.9 | 0.02% | 1,906 |
| A turn after a wake | 648 | 654.6 | 0.08% | 380 |
| Lock and release a `Mutex` that nobody else wants | 154.8 | 156.3 | 0.06% | 151 |
| A message through a channel | 299.7 | 302.7 | 0.03% | 294 |
| A reply of the echo server | 3,203 to 3,298 | None | 3.0% | 4,743 to 5,192 |

callgrind counts what the program executes outside of the kernel. Each value is the difference between 10,000 and
20,000 operations. The spread is over [twelve counts](https://github.com/mkusaka/ritsu/actions/runs/52349752294) on four runners, two with
a Xeon 6975P-C and two with an EPYC 7763, three on each. The values of the new core are from its variant `lazy-role`.
The echo server is no use as a limit, because how often its workers sleep and look depends on time.

- **It notices a real cost:** one more clone of the waker in each uncontended lock gave [180.6 and failed](https://github.com/mkusaka/ritsu/actions/runs/52351853735).
- The suite takes about 36 s longer: 14 to install valgrind, 4 for the counts, 18 for the new core.
- **A larger limit needs its reason in the same commit**, like all limits. `tighten` lowers them.
- With a new pinned compiler all four can move. In the trial below they moved by less than 2%.
- It does not see what an atomic, a cache miss or a system call costs.
- An image of the runner with another libc can change it, because its functions count too.

The [external artifact follow-up](static-cost-checks.md) can report concrete
machine-code witnesses without source annotations. It did not qualify as a
replacement for these gates: indirect edges and absent stack metadata remain
unknown, and counting code sites is not counting executed work.

## The trial

Of 2026-12-29 in a throwaway copy, on an arm64 Mac.

Each way looked at real places, and at changes that were made worse on purpose:

| Place | ir-assert 0.1.2 | Instructions of an operation | Machine code of a pair |
| --- | --- | --- | --- |
| Read through an `OwnedMutexGuard` | Found: a branch and a panic, so not free | Not visible, too small | Found: 9 instructions and not 3 |
| `AutoResetEvent::wait` over `Notify`, free | Passes | - | Equal |
| `AutoResetEvent::set` over `Notify`, free | - | - | **False alarm**: a call and not the inlined body |
| Worse: a clone in `wait` | "No call" finds it. A limit on lines **passes**: 10 became 2, because the body moved behind a call | - | Found |
| Worse: a second `Arc` handle for each read of an `RwLock` | - | 354 to 359, found only by a limit closer than 1.5% | Not covered by a pair |
| Diagnostics on | - | A turn takes 412 to 420, 2% | Not visible in the pairs |
| A locked atomic addition, a call through a pointer | **Passes** as a plain addition, as no call | Counted, but an atomic counts as one | Visible |

**ir-assert** counts lines of LLVM IR of one function. "No call" and "no panic" are useful questions, and here
they were right. Its source was read before it was built, in a sandbox
without network and credentials, and does nothing hostile. Trusting it would mean: a
macro of a young crate with one author and 351 downloads runs in each test build, starts a second cargo
build with `RUSTC_BOOTSTRAP=1`, and brings `proc-macro-error`, which is no longer maintained. It
checks a build that is not the one we ship.

**Instructions.** `limits.csv` had limits for allocations, bytes and system calls already, and `dissect.yml`
counts instructions with callgrind, without limits. Measured with the counter of
the Mac, one thread, lowest of seven, in instructions:

| Operation | Rust 1.96 | 1.98 | 1.100.1 | 1.101 |
| --- | ---: | ---: | ---: | ---: |
| `Mutex`, lock and release | 261 | 262 | 260 | 259 |
| `RwLock`, read and release | 358 | 358 | 354 | 355 |
| Oneshot reply | 1,110 | 1,114 | 1,111 | 1,113 |
| A turn of the local executor | 412 | 411 | 412 | 409 |
| Spawn and join, local | 1,714 | 1,714 | 1,705 | 1,688 |

A new compiler moved them by less than 2%, and this counter itself varies by up to 2% on the reply, once by 6%. At seven commits
spread over the last 42 that touch these sources, one real change shows: the new `RwLock` took a read from 391 to 353.
So a limit 1% above the value of a pinned compiler should seldom raise a false alarm, mostly with a new compiler.

**Pairs.** `same-code.sh` compares two versions of one program. Comparing an abstraction with the same thing by
hand works only if both are inlined alike, and one of five pairs raised a false alarm. Code behind a `#[cfg]` that
is off needs no check, because the compiler never sees it.
