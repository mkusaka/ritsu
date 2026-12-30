# Ritsu

Run cooperative Rust futures on a `LocalExecutor` for thread-local work or
use a `Runtime` to run sendable tasks across workers. Keep the join handle:
dropping it requests cancellation unless you detach the task.

```rust
use ritsu::LocalExecutor;

let answer = LocalExecutor::new().run_until(async { 42 });
assert_eq!(answer, 42);
```

See the [guide](https://github.com/mkusaka/ritsu/blob/main/docs/guide.md)
for timers, bounded channels, I/O and shutdown. The API is pre-release.
