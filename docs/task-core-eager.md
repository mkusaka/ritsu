# A task whose first turn runs at once

**Refused for now by the owner on 2026-12-29, and nothing of it is built.** [One case](#when-to-look-again) would reopen it. The numbers and the behavior come from a trial of about 100 lines on the new core, with
six tests, on 2026-12-29. It is [principle 3](principles.md#3-try-it-in-place-and-hand-over-only-what-waits) for tasks.

```rust
/// Start a task and run its first turn now, inside of the caller's turn.
pub fn spawn_eager<F>(&self, future: F) -> Handle<F::Output>
```

Bounds, handle and errors are those of `spawn`, which keeps its meaning. Kotlin has it as `UNDISPATCHED`, Python as eager tasks.

**What a reader has to know**

- **The caller waits for the first turn.** A child that computes or blocks holds up its parent, and there is no parallelism before its first wait.
- **It overtakes every task in the queue.** The order is: child until its first wait, caller, queue.
- For work that shall run beside the caller, `spawn` is right. For futures that need no task, `join` is right and far cheaper.

**How it works.** The ordinary task is made, and `Runnable::run` is called on the spot. If it ends, it was in no queue and no list. If it has to wait, it
enters the list of the worker *before* it gives its right to run back. Until then a wake only sets a bit, so nobody else can run or miss it.

| In the first turn | Behavior |
| --- | --- |
| Scopes and limits | The places in the scope and in the runtime are taken before it, as by `spawn`. Full means `JoinError::Full`, and nothing runs. The child is in the scope of the caller |
| Abort | Nobody has the handle yet. The end of a scope takes effect at the next turn. Afterwards all is as usual |
| Panic | Stays in the task. The caller goes on and finds it in the handle |
| Cooperative budget | It spends the units of the caller. If it had its own, a loop of such calls would never yield. Each call should cost one unit, and without one left it should be a `spawn`. The trial does not charge that unit yet |
| Names and diagnostics | The innermost name is that of the child. A stuck first turn is reported for the worker as one long turn. Not tried in the trial |
| `block_on`, threads outside of a worker, another runtime | An ordinary `spawn`, because no turn is there to run in |
| Such a call inside of a first turn | An ordinary `spawn`. So the depth of the stack is one |
| Shutdown | If it has begun, the child is cancelled and never polled. If it begins during the turn, the child is cancelled as soon as it waits |

**What it saves.** Instructions with those of the kernel, one worker, macOS arm64, start and join:

| | No task | `spawn` | `spawn_eager` | Saved |
| --- | ---: | ---: | ---: | ---: |
| Never waits | 94 | 2,117 | 851 | **60%** |
| The same in a scope with a limit, in a runtime with a limit | 92 | 2,640 | 1,290 | 51% |
| Never waits, 100 started before the first join | | 1,481 | 918 | 38% |
| **Waits once** | 520 | 2,509 | 2,437 | **3%** |
| The same with both limits | 559 | 3,063 | 2,956 | 4% |

The first trial had 413 in place of 2,231. With all of the above, 1,266 of those 1,818 saved instructions are left, about 70%. No time was measured.

**Proof and unsafe code.** No new unsafe code, and `rights.rs` stays as it is: begin and pause are the proved ones, and running a task
right after its start is allowed there already. What is new is the entry into the list during a turn. Only tests cover the shutdown today, so
it needs a Loom model of a shutdown, an abort and a wake at that moment.

**Who needs it.** Two places in our crates come closest, and neither gains clearly:

| Place | For | Against |
| --- | --- | --- |
| [HyperExecutor](../crates/ritsu-compat/src/hyper.rs), one task for each stream of HTTP/2 | A handler that answers from memory never waits | hyper calls it while it polls the connection. A slow handler would then hold up all other streams of that client |
| [serve](../crates/ritsu-http/src/serve.rs), one task for each connection | Saves a turn if the request is there already | A connection almost always waits for bytes first, so 3%. If not, the handler runs inside the accept loop |

Both would let code of users run where others wait for it, which is what [principle 1](principles.md#1-let-go-of-work-before-code-of-the-user-runs) warns of.

**Why it is not built.** It pays only for children that never wait, the caller has to know that, and who knows it can take `join` for 94
instructions in place of 851.

## When to look again

A user starts many children that usually have their answer at once and sometimes wait long, such as a cache in front of a slow store. There `join` would
hold up the others, and `spawn` costs a turn for each hit. This page and the trial are the start then. The first thing to measure is the
p99 of the callers, not the saving.
