# ritsu-macros

Enable the `macros` feature of `ritsu` to use these attributes.

```rust
#[ritsu::main]
async fn main() -> std::io::Result<()> {
    ritsu::time::sleep(std::time::Duration::from_millis(10)).await;
    Ok(())
}

#[ritsu::test(timeout_ms = 5000)]
async fn finishes() {
    ritsu::coop::yield_now().await;
}
```

Both run on a new `LocalExecutor` without starting workers.
`#[ritsu::main(workers = 4)]` starts a `Runtime` with four workers and passes the
body to `Runtime::block_on`. The crate uses no
parser dependency. It accepts async functions without generics or arguments.
Refer to `ritsu` by that name: a renamed dependency is not supported.
