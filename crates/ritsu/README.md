# Ritsu

Run cooperative Rust futures on a `LocalExecutor` for thread-local work or
use a `Runtime` to run sendable tasks across workers. Keep the join handle:
dropping it requests cancellation unless you detach the task.

```rust
use ritsu::LocalExecutor;

let answer = LocalExecutor::new().run_until(async { 42 });
assert_eq!(answer, 42);
```

For worker threads, keep the handle through a deadline. Borrowing it lets you
cancel and wait for cleanup if time runs out.

```rust
use ritsu::{time::timeout, Runtime};
use std::{future::pending, time::Duration};

let runtime = Runtime::new(2, 64).unwrap();
let mut task = runtime.spawn(pending::<()>()).unwrap();
if runtime.block_on(timeout(Duration::from_millis(10), &mut task)).is_err() {
    task.abort();
    assert!(runtime.block_on(task).unwrap_err().is_cancelled());
}
runtime.shutdown();
```

A running poll can still finish. The example uses `pending()` so only cancellation
can end the task. Try [one TCP echo](examples/roundtrip.rs) next.

See the [guide](https://github.com/mkusaka/ritsu/blob/main/docs/guide.md)
for timers, bounded channels, I/O and shutdown. The API is pre-release.
