# Proof coverage

To write or connect a proof, start with the [guide](proof-guide.md).

Production code and its checkers share source through `include!` and modules
loaded by `#[path]`. `scripts/proof-coverage.py` follows these edges and records
shared macro expansions and plain source files by client. Run it without arguments
for the full table.
The table is not committed. CI prints it in the summary of the coverage job.

```sh
python3 scripts/proof-coverage.py --check   # fail if a gap appears or closes
python3 scripts/proof-coverage.py --update  # accept, then review the diff of proof-gaps.txt
python3 scripts/test-proof-coverage.py
```

Reviewed gaps are listed in [proof-gaps.txt](proof-gaps.txt); the
[risk review](proof-gap-review.md) records why each remaining row stays and
which [running checks](proof-gap-review.md#running-checks-for-the-first-class)
exercise the unresolved native boundaries. Field separation has its own
[packed-word inventory](packed-words.md).
A closed gap also fails the check, so that its line cannot hide a later
regression.

| Gap | Meaning |
| --- | --- |
| no-production | A shared body that only proofs or tests expand |
| no-proof | A shared body that no Verus client expands. Loom may still run it |
| no-source | A proof root that reaches no production source |
| model-only | The same, but a connected root includes the same model file |
| not-run | A proof root that no script names |
| direct | Heuristic. A production function that changes an atomic or a locked collection and calls no shared step |

CI checks changes to the gap list on every push. Git merges the baseline by
keeping the lines of both sides, so a merge can leave a stale line. The check
then reports a closed gap, and --update removes it.

The direct entry for coop::defer follows the extracted self-wake counter.
The stress socket constructor is test infrastructure. The shutdown proof
uses [a source projection](shutdown-proof.md), which the include scanner
cannot follow. Retain that gap in the mechanical inventory.

## Reading the result

The generated table counts roots that reach production source.
The earlier manual review covered 364 roots, of which 348 reached
production. Its checks for proof shortcuts and omitted bodies are separate
from this script. The current direct gaps include the HTTP pool and server,
future sets and shared relay, rate limiter and diagnostic counter updates.
A counter can introduce an atomic increment without changing the scheduler
protocol. Inspect the affected operation before classifying a gap.

The [ledger](p0.md) distinguishes three boundaries identified in review.

- [Registry operations](../crates/ritsu/proofs/registry.rs) now include the
  actual insert, remove and lookup bodies and macOS descriptor reservation.
  The driver lock and OS deletion are still trusted.
- The [new-core attempt](core-readiness-proof.md#fresh-read-evidence) and
  [HTTP reuse](http-client-proof.md#one-poll-input-check) now have a composed
  Verus cut on two production bodies, with a private tracked receipt. The
  production async adapters, wake observation and descriptor binding remain
  outside that cut. These roots do not remove a row from `proof-gaps.txt`.
- The [post-nap deadline and turn decisions](core-park-proof.md#extracting-the-nap-decision)
  now have a production proof cut. Source checks connect it to the worker
  loop; the physical schedule and clock remain outside it.
- [`premise-links.py`](../scripts/premise-links.py) projects exact candidate
  bodies into proof adapters for watch, stock and timers. The mechanical
  path scanner cannot follow the projection. The [ranked inventory](observation-assumptions.md#priority-for-linking)
  records the linked cuts and the native boundaries they do not close.
- Edge refresh and reentrant detach refer to inline-readiness. The default
  driver uses BorrowedEvent.
- Credit subtraction and the wake handshake have separate proofs. See
  [below](#wake-handshake) for what each of them covers.

These claims are accurate but easy to overread.

- "delayed transfer" and "dispatch and payload order" rest on
  [steal_dispatch.rs](../crates/ritsu/proofs/steal_dispatch.rs), a hand-written
  counterpart of `Spawner::steal` in `runtime.rs`. The
  [vacancy projection](vacancy-proof.md#induction-over-locked-workers) reads the
  production body and checks its lock order, guards and retag as well.
- "group" for TaskGroup ([p0.md:112](p0.md)) is an abstract model, as its M
  column says. [group.rs:1-3](../crates/verus-async/proofs/group.rs) states that
  its result holds after the workers discharge every reservation.

Other rows hold up well. Deadlines are the best example. Selection, removal
and late registration are the production bodies, and
[temporal/deadline.rs:15-43](../crates/verus-async/temporal/deadline.rs) ties each
progress step to them. Connection attempts use the same pattern through
[candidate](../crates/ritsu/proofs/shared/connect.rs). The [ordering client](../crates/ritsu/proofs/connect.rs) exhausts the production cursors, not the async race. The ledger also states
openly that pointer correspondence and arbitrary interleavings are unproved.

The `arena_claim!` projection checks the retry assignment against the
physical counter and bounds losses by the remaining ID space.
`socket_ops.rs` and `cursor_lease!` are adapters around system
calls and checked steps. The mailbox proof reaches proof-only mask, index
and ticket steps through `word_cas.rs`. The storage and control proofs
also use count and retain steps without a production caller. These files
live under `proofs/support`, not in the inventory of production operations.

### Children of a JoinSet

[check-arena.py](../crates/verus-memory/check-arena.py) gives the statements of
[children.rs](../crates/ritsu/src/runtime/children.rs) to the verifier. That set works with any
handle, and `JoinSet` passes its calls on.

- **For the handle of the present core** the script fixes the text of each wrapper in `JoinSet`, puts
  the body of `insert` into that of `spawn`, and stops at any other statement, call or user of the set.
- **For any handle** [children.rs](../crates/ritsu/proofs/children.rs) proves the same file from a contract:
  whoever polls a child gives its handle the right to one signal. If the output is not there, the
  handle keeps the right and signals once later. If it is there, the handle has not signalled and never will.
  Then no child is lost, no key is in the queue twice, and `join_next` finds a child for each key.
  [children-proof.py](../scripts/children-proof.py) puts ten wrong rules into the file. All are refused.
- **For the handle of the new task core** the steps are proved on the compiled text of
  [rights.rs](../crates/ritsu-core-proto/src/task/rights.rs): it waits only with a waker in its cell, the end of the task
  returns what lies there exactly once, and after the end the next poll returns the output, and the waker if the end
  does not have it. Only
  reviewed and [tested](../crates/ritsu-core-proto/tests/group_check.rs): that task.rs calls the waker it gets, and the few
  lines of `poll_member` that make the waker.
- **Open:** a proof that joins these steps, or those of the present handle, to the contract above.

### Prototype shutdown

[The roll proof](../crates/ritsu-core-proto/proofs/closing.rs) includes the
production admission, recount, retirement accounting, completion and Toll
steps, the registration of closers, the scan of all rolls and the zero test
on the observed counts, not the exact nonzero total. The proof of
[rights.rs](../crates/ritsu-core-proto/src/task/rights.rs) requires the output
to replace the future before creating `Retired`. Matching that token to the
slot removed is reviewed, not proved. [Obligations and limits](task-core-shutdown.md)
distinguish the [checked slab, exit decision and final bell handoff](core-delivery.md)
from native drop glue, worker histories and callback service. [Negative controls](../scripts/closing-proof.py) run with `library-proofs`.

### Receiving several values

[The fair payload root](../crates/ritsu/proofs/fair_payload.rs) checks the
[production loop](../crates/ritsu/src/channel/many/batch.rs) and the
[locked transaction](../crates/ritsu/proofs/shared/fair_receive.rs).
`fair_receive` is shared with the single-value `queued_receive` permission
proof. It calls `tracked_poll`, the FIFO receive and `supply`. A pending or
budget-deferred poll preserves the deque and output. The transaction either
calls `withdraw_live` on a registered cancellation or gives its pending
invariant back for a later cut. A call without a ticket needs no withdrawal.

On completion the count is the length of the exact FIFO prefix added to
the old vector and the increase in free places. It is at most the limit
and zero only for zero limit or closed and empty. While open, the loop
leaves at least the smaller of the remaining overdue count and the supply
**after the first grant**. That grant can itself use a reservation. A
nonempty batch selects the oldest waiting writer exactly when the queue
started full and a writer was waiting. The remaining pops preserve writer
coverage without selecting again.

`scripts/check.sh` includes this root in `runtime-proofs`, the
[wrapper checks](../scripts/fair-queue.py) in `library-proofs` and the
[loop and writer mutations](../scripts/channel-control.sh) in `io-controls`.
The async wrapper, fast path and callback order are text checks, not a
proof of generated future code. As for `recv`, the lock, correspondence
of set sizes to live tickets, and actual callback execution are outside
Verus. Intervening operations must preserve the pending invariant. Tests
exercise real cancellation, close and wake delivery. The proof concerns
normal returns, not unwinding or allocation failure.

### Wake handshake

A full worker registers in `Returns` before it parks. Two kinds of proof expand
the production macros.

| Client | Publishers and schedules | Memory model |
| --- | --- | --- |
| [return_handshake.rs](../crates/ritsu/proofs/return_handshake.rs) | Any number, every interleaving of atomic steps | Sequential consistency |
| [worker_returns.rs](../crates/verus-memory/irc11/worker_returns.rs) | One publisher in three schedules | iRC11 |

The first keeps an invariant over both atomics. Credits are conserved, and a
parked worker with a returned credit is owed a wake by some publisher. Assumed
are the inbox mutex, one drop
per reservation, delivery of a requested wake and publishers that finish. The
worker loops and steals are not covered. No proof combines many publishers with
the weak memory model. Loom checks two.

### HTTP framing

[proofs/framing.rs](../crates/ritsu-http-proto/proofs/framing.rs) is connected. It
includes `proto/framing.rs`, gives every function in it a contract, and the
parser, body decoder and encoder call those same functions.
[http-framing.md](http-framing.md) describes the limits fairly. The proof leaves
out the following.

- `Head::read_head`, `ChunkedDecoder::decode` and `step`. They keep the running
  byte count, clear the line buffer and latch the first error. Equal results for
  every split are proved for one line and one chunk, not for a whole message.
- The scan loop for chunk size and trailer lines. Only heads use the checked
  `scan_line`. The chunked decoder feeds single bytes through `line_byte` in its
  own loop, and its trailer limit is ordinary code.
- The preconditions. That a line buffer is within its limit, and a head total
  within its budget, holds in the callers by review only.
- Header names, list splitting, trimming, transfer codings, extension grammar,
  request and status lines, Host checks and the encoder outside length fields
  and chunks. `boundary` is right about the two flags it receives, but nothing
  proves that the flags match the bytes.

Request smuggling depends mostly on the last item, so the split, round-trip and
malformed input tests remain the main evidence there. The next useful proof is
an invariant over `decode` and `step`, which would extend one chunk to a body.

Roots without production source cannot fail when the code changes. Two such
models, of the simulated driver and of the local task recycler, were removed.
The remaining ones are a rank lemma and a memory model example.

### File ring refill

[Active count](../crates/ritsu/src/active_count.rs) is shared directly with
[active prefix](../crates/ritsu/proofs/active_prefix.rs) and
[typed receipts](../crates/ritsu/proofs/active_descriptor.rs) through
`support/drain_batch.rs`. Between receipt windows the proofs check one
vacant-slot installation, the new generation against a stale receipt, and
withdrawal of precisely the unconsumed journal suffix. They assume the SQ
head observation and the tag of each kernel completion are truthful.
[Source controls](../scripts/ring-prefix-cuts.py) check how the owner calls
these bodies, not the behavior of `io_uring_enter` or `poll`.

[The sleep handshake](../crates/ritsu/src/uring/wake.rs) is shared with
[Loom](../crates/ritsu/loom/tests/uring.rs), not Verus. Its direct and
no-proof entries are intentional. Loom substitutes a mutex for the inbox
and an unread signal for an eventfd write. It checks send, close and both
racing with sleep, and finds a lost wake when the second check precedes
arming. It does not establish kernel readiness or eventual scheduling.

## Limits of the script

- An expansion shows that a client parses a body. It says nothing about the
  strength of the contract. Verus must still accept the proof.
- One call to any shared step clears a function from the direct list, even if
  the rest of the function is unchecked. The table lists the functions cleared
  this way that also change shared state themselves. Plain field assignments
  are not detected at all.
- `cfg` conditions are ignored except for `test` and `feature` on modules. A
  feature in parentheses means that no default build uses the body.
- Includes inside macro definitions and computed paths are not followed.
- Macros without functions, such as emitters and ordering tables, can show no
  proof without counting as a gap.
