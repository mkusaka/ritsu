# 0018 BTreeMap against timing wheel

**Question.** Which structure holds the pending timers?

**What was tried.** The wheel of verus-memory with 65,536 buckets of 1 ms. The first
version could not report its next deadline and rejected deadlines beyond 65 seconds. Both
were added, then the comparison was repeated on Linux at
[d9f3c1ec](../../perf/timer-storage-d9f3c1ec.csv).

Median ns for each timer, map / wheel:

| Deadlines up to | Timers | Register | Cancel | Sweep | Bytes held |
| --- | ---: | ---: | ---: | ---: | ---: |
| 60 s | 1,000 | 82 / 30 | 75 / 18 | 37 / 46 | 59,160 / 4,317,184 |
| 60 s | 100,000 | 138 / 51 | 136 / 24 | 46 / 38 | 6.2 / 18.9 million |
| 960 s | 1,000 | 78 / 95 | 70 / 112 | 39 / 162 | 62,736 / 4,417,008 |
| 960 s | 100,000 | 140 / 156 | 135 / 199 | 42 / 194 | 6.2 / 28.5 million |

**Decision.** Keep the map. The unused wheel was later removed with the other storage experiments.

**Why.** The wheel is faster for short deadlines. It loses all phases with long ones,
and it holds much more memory for few timers. It also rounds a deadline up to 1 ms.

**Limits of the evidence.** One host. Contention for the lock and the delay of a wake
were not measured. Many network timeouts are short and cancelled early, which is the
wheel's best case. No test uses such a load.

**What would change it.** Sparse buckets and cheaper migration, then a server load with
many timeouts.
