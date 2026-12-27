# In-place mutex experiment

**Adopted.** The mutex now boxes its value. See
[mutex value storage](primitives.md#mutex-value-storage) for the decision and
newer measurements. This page records the earlier prototype. An address
check failed on the implementation of that time and passed
after substituting `Option<Box<T>>` for the mutex and guard slots in a
private build. The existing FIFO and cancellation code transferred a
unique box. No unsafe code was added. A forgotten guard leaked the box,
left the mutex unavailable and kept the existing panic on direct access.

The prototype passed 48 nextest cases and three strict Miri tests covering
address stability across handoff, a Send-only value and a forgotten guard.
The local Box proof passed 42 obligations and rejected omitted restoration.
It checks ownership. Address stability relies on Box semantics. Mutable
access still allows replacing the value.

## Local timing

The [later comparison](primitives.md#mutex-value-storage) found no difference for 8 bytes.
The results disagree, and nobody has resolved it. See the [decision](decisions/0035-mutex-storage.md).

Median ns/operation over ten measured rounds per implementation, release
builds on one shared Linux host pinned to CPU 5. Run order was baseline,
prototype, prototype, baseline. Each run discarded one warmup round.
Each measured round used 200,000 iterations for 8 and 256 bytes and
50,000 for 4096 bytes. Warm measures try_lock, one byte update and unlock.
Handoff polls a waiter to Pending, releases the previous owner, then polls
the waiter again and updates one byte. Cold constructs and drops a lock.

| Payload | Warm old / boxed | Handoff old / boxed | Cold old / boxed |
| --- | --- | --- | --- |
| 8 bytes | 12 / 9 | 70 / 45 | 9 / 12 |
| 256 bytes | 25.5 / 9 | 98.5 / 44.5 | 17 / 15 |
| 4096 bytes | 140 / 9 | 278 / 43.5 | 92 / 72 |

The prototype improved large-value handoff in this sample. Each nonzero
value required an additional allocation at construction. Recheck this cost
on allocation-sensitive workloads and cross-thread handoff before adoption.
