# Join refinement and owner cleanup

The local executor calls the [same generic functions](../crates/verus-async/src/join.rs)
checked by the [rights harness](../crates/verus-async/proofs/rights.rs).
The parameters are the result type and the observer type. The executor
instantiates them as `Result<T, Cancelled>` and `Waker`.

| Operation | Exclusive slot transition | Observer or result transferred to the caller |
| --- | --- | --- |
| finish | Waiting to Finished | The current observer, if any |
| repeated finish | Finished or Taken unchanged | The rejected result |
| observe while waiting | Replace the registered observer | The previous observer |
| observe when finished | Finished to Taken | The committed result and any unused new observer |
| unregister | Clear only a waiting observer | The removed observer |

The functions transfer displaced values out of the slot. The executor ends the
RefCell borrow before calling or dropping a waker. It checks for a completed
result before cloning a replacement, then uses the current slot state after
the clone, which may have invoked user code. Detach and handle destruction
unregister the observer. Explicit abort keeps it registered.

The proof relates Waiting to zero writes, Finished to one available result,
and Taken to one consumption in a single generation. A successful finish
during poll refines resolution. Observing a result consumes its right.
Replacing or unregistering an observer preserves all rights. If the sender
unwinds after publishing but before returning, its cancellation attempt
leaves the earlier result intact.

## Retirement

Job destruction uses the shared [retire function](../crates/verus-async/src/machine.rs)
before dropping the future. The [executable check](../crates/verus-async/proofs/executable.rs)
shows that every state retires to Terminal. The owner retirement lemma
invalidates logical tickets, excludes future Begin and Wake effects, and
retains one cleanup obligation. Sender destruction during cleanup resolves
an unwritten join or preserves the existing resolution. If the sender has
already resolved and been dropped, the repeated resolution is a logical
stutter on the slot. A detached or abandoned result may be discarded when
the last reference is released. The counters record logical availability
and consumption, not whether that allocation is still reachable.

This assumes an exclusive slot borrow, an owner that withdrew the job from
circulation, and correct identification of the job and generation. It does not
prove Rc, RefCell, physical queue removal, unwinding semantics, callback
behavior, the timing of drops, or progress. The wrappers supply those
obligations. Runtime tests cover observer replacement during shutdown,
unwinding before and after publication, and a stale wake after slot reuse.

```sh
bash scripts/check.sh proofs
cargo +stable nextest run --locked -p ritsu --test join --test executor
```
