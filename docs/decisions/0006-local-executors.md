# 0006 ticket_executor and compact

**Question.** Can a local executor be cheaper than the default one?

| Candidate | Idea | Result |
| --- | --- | --- |
| `ticket_executor` | Lock-free wakes, seven tasks in each atomic word | Used only by worker backends. A tick can scan all words |
| `compact`, first with async-task | One allocation for each task | 1 spawn allocation, but a slower first tick than the default |
| `compact`, own storage | Future and result in one pinned box | Better than the default in the burst test |

**Numbers.** From the [last page on compact](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md),
128 tasks in one burst, reserved storage.

| Case | All joins | Allocations | Peak bytes |
| --- | ---: | ---: | ---: |
| Default executor | 17.8 µs | 390 | 21,624 |
| compact | 11.4 µs | 133 | 14,528 |

These bursts start cold. The default reaches one allocation for each task once it is
[warm](../performance.md#owner-local-reuse-and-direct-worker-admission).

**Decision.** Both were deleted with the [worker backends](0005-worker-backends.md).

**Why.** The [commit](https://github.com/mkusaka/ritsu/commit/89abbc40) says that
the backends were the only users of `ticket_executor` and that `compact` was unused.
No source says that `compact` was too slow. A smaller code base was probably worth more
than its gain for cold bursts (inferred).

**What would change it.** The prototype aims at one allocation for each task by another
way, see 0032.
