# Where the work stands

Updated 2026-12-29, 17:10 JST. One page for what is open now. Finished work leaves this page: the reasons are in the
[decision log](decisions.md), the order of the work in the [roadmap](plan.md), the evidence on the linked pages.

## In one minute

- **Goal:** a new task core that is at least as good as the better one of the present core and Tokio in CPU, p99 and throughput, proved, and as simple as possible.
- **It does not meet its [conditions](task-core.md#conditions-for-replacing-the-present-core) yet.** The present core stays the default.
- The form changed on 29 December: one event queue for each worker instead of one shared queue. It is built and is being measured. It is not on main.
- Largest open question: CPU for each reply under a small load.

## The new task core

Ratios to the better one of the present core and Tokio. At most 1.03 is needed for p99 and CPU, at least 0.97 for replies/s.

| Condition | Shared queue, on main | One queue for each worker, trial | State |
| --- | --- | --- | --- |
| 1. p99, 8 and 12 busy workers | 3.4 and 4.0. With the best way of spreading 1.5 and 1.6 ([paid run](task-core-tail.md)) | Two workers only: 0.90 to 1.07 with 1,000 connections, 0.89 to 0.98 with 64 | 8 and 12 workers not measured |
| 2. CPU for each reply, small load | Single requests 1.06 to 1.33, bursts 1.01 to 1.16, uneven bursts up to 1.36 ([x64](task-core-balance.md)) | Single requests 1.02 to 1.27, bursts 1.10 to 1.39 | **Not met, the cause is known in part** |
| 3. Replies/s, busy | 0.93 and 0.94 with 8 and 12 workers | Two workers: 0.91 to 1.05, with 16 KiB 0.84 to 0.95 | Not met on x64 |
| 4. Sockets and timers while all workers are blocked | Never, before one returns | Within 20 ms in the first tests, on macOS | Checked on Linux now |
| 5. Shutdown proved, long soak passed | Neither | Neither | Waits for the form. A [soak](core-soak.md) of an older version found nothing in 5 hours |

The two columns come from different runs, and the trial is not the code that is measured now. Compare each with its own reference, not with each other.

**What is known about the causes**

- *p99:* tasks of one connection ran on changing workers behind one shared queue. Giving each worker its own queue removes almost all of the gap with two workers. Only sending a task back to its last worker does not.
- *CPU:* the thread that watches for blocked workers costs most of the rest. Without it single requests need 0.97 to 1.06, but bursts still up to 1.23, on arm64 only. Why is open. Moving tasks between workers is a guess that counts on a Mac did not confirm.
- *Prediction:* our model promised a p99 equal to the present core for the shared queue. It was wrong, because it left out what a move between workers costs.

**Next**

1. The free comparison with two workers on x64 and arm64, then the same with single rules taken out.
2. The simplest form that meets the limits. Rules that nothing needs go.
3. One paid run with 8 and 12 workers, only when the CPU has a way to its limit.
4. The proofs of sleeping, help and shutdown for the new form. Those of the old form do not cover it.
5. A soak and the overload run of the version that will replace. Then the owner decides about the [replacement](task-core-stage2.md).

Everything that is planned, with what it waits for, is in the [roadmap](plan.md#planned-and-not-started).

## In work

| Subject | Question | Where |
| --- | --- | --- |
| One event queue for each worker | Does it meet the limits, and which rules does it need | Branch `wip-shard`, not pushed. A page follows with the result |
| Fair admission | Does a limit for each client stop a flood from shutting out the others | [Overload](overload.md) has the finding |
| HTTP/2 streams, flow control and limits without I/O | Credit is conserved, a closed stream stays closed, known attacks hit a limit | [Design](http2-design.md), step 5. Nothing uses it yet |
| Review of the HTTP/2 frames and HPACK | What can a hostile client still make them do. Long fuzzing, and instructions beside h2 | Steps 3 and 4 are on main |
| Comparison for HTTP/2 | Where hyper on `ritsu` stands beside hyper on Tokio | Step 1 of the same design |
| Calls of user code in another order | Which orders does no test notice, in the parts not looked at yet | [Checking](checking.md), [list](mutation-gaps.txt) |
| Findings of the night of 29 December | Two orders of wakers in the present core, and the seeds that did not finish | [List](mutation-gaps.txt), entries marked `open` |

## Known problems

| Problem | Effect | State |
| --- | --- | --- |
| One client can shut out others under overload | At 10 times the capacity a healthy client got 1 to 6 of 1,000 requests, with both cores and with Tokio. Direct dispatch, one run | Examined |
| The nightly seeds ran into their time limit on 29 December | Not all orders of that night were tried. No failure was seen | Being split |
| CI is slow when runners are short | Median 15.9 minutes for a run, before 15.3. A push gets its answer after 18.8 instead of 24.3 | [Causes](ci.md). Other packing brought nothing |
| Proofs took 18.6 instead of 13.0 minutes with the new Verus | Longer runs, if it stays | Watched. Suites that did not change were slower in the same run |
| Broken links | [progress.md](progress.md) and two in the pages of the task core | Small, open |

## Finished on 28 and 29 December

- **Faults repaired:** a cancelled wait of `RwLock` could keep the next task asleep; a blocked waker could stop the watch over other workers in the new core; a silent first address held up connecting; a slow read held up cached reads with io_uring.
- **Proved:** taking many messages at once from a channel, on the production code.
- **HTTP/2 without I/O:** frames and HPACK. Byte counts, splits, table size and decoded size are proved on the production code. Dispatch, the Huffman table and the encoder are tested only.
- **Smaller:** unused storage parts are gone (46,452 to 11,365 lines, no unsafe code left in that crate). Ten pages of the docs shrank from 619 to 45 KB, their history is in [record/](record/).
- **New checks:** limits for instructions, wakers that block at any place, calls of user code swapped with their neighbours, [overload and recovery](overload.md), a long soak started by hand.
- **Tried and left:** three ways of spreading tasks over a shared queue, a kept sleeper, larger queue buffers, merging the small `*_steps.rs` files, another packing of CI. Reasons in the [decision log](decisions.md).

## For the owner to decide

- Replacing the present core, when the conditions are met or when only the second one is missed.
- HTTP/2, see the [questions](http2-design.md#questions-for-the-owner): a common request type beside `Exchange`, the budgets by default, and what has to be gained.
- Limits for each client as a default of `ritsu-http`, after the result on fair admission.
