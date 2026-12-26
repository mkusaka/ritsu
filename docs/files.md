# Owned file operations

`ritsu::files::Driver::new(policy, capacity)` selects one backend before it accepts any work. Use `backend()` to inspect the result and `handle()` to share admission across tasks. Set capacity to 1 through 256. Each accepted request retains a permit while queued and running, including cancelled work awaiting cleanup.

| Policy | Behavior |
| --- | --- |
| Auto | Try the native backend. Use blocking workers on unsupported or permission-denied setup, including unavailable builds and Linux ENOSYS. Propagate other setup failures. |
| Native | Require the [Linux ring driver](uring.md) and the `uring` feature. Propagate setup errors. |
| Blocking | Use up to four dedicated blocking threads, capped by capacity. |
| Manual | Call `step()` to execute one request on the calling thread. This gives deterministic dispatch order for tests using real files. |

There is no per-operation fallback. In particular a failed write may already have modified the file. Replaying that operation could duplicate its effects.

## Resource ownership

- `read_at(file, buffer, offset)` and `write_at(file, buffer, offset)` immediately attempt admission. Pass an owned regular file without append mode and an initialized vector. Use `File::try_clone()` if you need to keep a handle. The Windows fallback uses seek-based operations that can move the shared file cursor.
- Rejection returns both inputs. `WouldBlock` indicates saturation, `BrokenPipe` a closed driver, and `InvalidInput` an offset above `i64::MAX` or length above `i32::MAX`. Wait for outstanding work before retrying saturation.
- `operation.await?` returns a completion with the original vector even on syscall errors and pre-dispatch cancellation. Check `completion.result` separately. Only the first reported bytes are valid read results. Short writes and EOF are possible. Driver loss may produce an outer error without the buffer.
- `operation.cancel()` returns true only if this call prevents dispatch. A winning cancellation produces `Interrupted` when processed. Dropping the operation requests cancellation and abandons the result. Once dispatch wins the operation can still take effect.
- Call `driver.shutdown()` outside the workers to close admission, drain requests and wait for cleanup. Drop closes admission without joining workers. Dropping a manual driver discards queued work and wakes surviving receivers with an error.

## Checks

```sh
cargo +stable nextest run --locked -p ritsu --test files
RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --test files
verus crates/ritsu/proofs/files.rs
RITSU_FILE_ROUNDS=65536 cargo +stable run --release --locked -p ritsu --features uring --example file_pipeline
```

Run the strict second command on Linux with ring access. It rejects unavailable native setup and automatic fallback. Without the environment flag the native test tolerates EPERM, EACCES and ENOSYS.

The [pipeline](../crates/ritsu/examples/file_pipeline.rs) runs eight tasks over distinct 4 KiB file regions and checks every read against its task and round number. A local blocking run completed 1,048,576 operations in 7,549 ms. This includes validation and uses cached data without a durability barrier. See the [soak](soak.md) for group cancellation and cleanup checks.

The [Verus proof](../crates/ritsu/proofs/files.rs) checks executable fallback and dispatch decisions against their contracts and composes dispatch with the shared gate transition. A cancelled request cannot dispatch, a start consumes the only start opportunity, and finish reaches a terminal state. Changing automatic fallback to accept every setup error in a scratch copy failed the fallback postcondition. The proof assumes a single consumer, linearized gate updates and a truthful setup error classification. It does not verify the channel, semaphore, OS, ring implementation, completion delivery or cleanup order.
