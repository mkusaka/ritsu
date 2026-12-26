# Linux io_uring file driver

Enable `ritsu`'s optional `uring` feature on Linux. The default TCP and
datagram reactor remains independent. Ritsu schedules the application and
routes owned requests to one dedicated io-uring driver thread.
The calling thread needs no Tokio runtime. There is no implicit blocking
fallback. An application can use `blocking::Pool` if setup is unavailable.

```rust
use ritsu::{uring::Driver, LocalExecutor};
use std::{fs::File, io};

fn read_prefix(file: File) -> io::Result<Vec<u8>> {
    let driver = Driver::new(32)?;
    let request = driver.read_at(file, vec![0; 4096], 0)
        .map_err(|rejected| rejected.error)?;
    let mut done = LocalExecutor::new().run_until(request)?;
    driver.shutdown()?;
    done.buffer.truncate(done.result?);
    Ok(done.buffer)
}
```

## Admission and ownership

- Configure 1 through 256 slots. Setup returns kernel errors directly. The running thread owns one
  ring. A cloned `Handle` can submit from any application thread.
- A permit covers both queued and executing requests. Admission never waits
  for a free slot. Rejection returns the original file and buffer with
  WouldBlock, BrokenPipe or InvalidInput. Use `File::try_clone` before
  submission if the caller needs its own descriptor.
- Each operation consumes a file descriptor, one vector and an absolute
  byte offset. Read length and write length are the vector length, excluding
  spare capacity. Requests reject offsets above i64::MAX and lengths above
  i32::MAX. Empty requests complete with zero bytes. Use regular files,
  avoid append mode and handle short operations. A successful write does
  not guarantee persistence.
- The worker races cancellation using the shared Gate. A successful cancel
  prevents dispatch. Once dequeued, cancelled requests release the file
  and return Interrupted with the unchanged vector. A failed cancel means
  the request was previously cancelled, started, finished or lost. Dropping an
  Operation makes the same attempt and abandons the reply. No operation
  requests kernel cancellation. The worker drains the completion even
  if the receiver disappears. In particular a write can still take effect.
- The inner result reports the byte count or operation error. File drop does not report close errors.
  A read may leave bytes beyond its returned count unchanged. The outer
  error reports driver loss, in which case ownership of the buffer cannot
  be recovered. Driver shutdown closes admission for all handles, drains
  accepted jobs and joins the thread. Call it outside the ring thread and
  avoid blocking an executor on slow storage. Dropping the driver closes
  admission and leaves the thread to drain independently.

## Validation

Run on a host permitting io_uring setup and file operations.

```sh
RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --lib --test uring
```

The native test writes disjoint offsets to an unlinked scratch file, checks
a read with excess vector capacity, EOF, a failed write and an abandoned
request, and drains outstanding work through shutdown. Without the strict
environment variable the test may skip kernel I/O for EPERM, EACCES or
ENOSYS. Run with `cargo +stable test --locked -p ritsu --features uring --test uring -- --nocapture`
to see the setup diagnostic. Deterministic tests exercise cancellation before
dispatch, admission limits, returned resources, invalid arguments and loss
of the completion sender without needing kernel support.

The gate tracks dispatch, cancellation, completion and loss of the reply owner.
File descriptors, channel internals, the semaphore, the io-uring crate, the kernel and eventual completion remain trust boundaries.

## Gate and concurrent file test

The [executable proof](../crates/ritsu/proofs/uring.rs) checks the Rust
transition body and a history invariant. At most one of dispatch or
cancellation can win. A successful finish requires a winner. Owner loss can
seal any unfinished request. Both terminal states reject further transitions.
See [last-consumer teardown](files.md#last-consumer-teardown) for the
resource release protocol. The [Loom tests](../crates/ritsu/loom/tests/uring.rs)
instantiate the actual CAS loop with Loom atomics. Verus assumes each
successful compare-exchange linearizes one transition. Neither check
establishes when the kernel stops accessing a buffer.

The strict native suite also uses eight producers on four Ritsu workers.
Each producer writes and reads its own 4 KiB block 16 times, reusing its
returned vector. After 256 total requests, the test shuts down the driver
and checks every final block through the standard file API. This checks
offset isolation and completion routing, not crash durability.


A separate strict test submits eight positional writes and races cancellation
on alternating requests. It joins the driver before observing any response.
It checks vector identity, cancellation outcomes, resulting bytes, and
admission rejection through a surviving producer. The test accepts either
race winner for each attempted cancellation.

## Kernel ownership boundary

The sole unsafe SQ push in owner.rs publishes one initialized Vec range per
file operation. No SQPOLL, linked operations, multishot or skipped completions
are enabled. The thread retains each descriptor and allocation in ManuallyDrop
until a matching final CQE. It reuses indices only after draining the batch.
An interrupted enter preserves the outstanding set. On fatal loss or unwind
the driver deliberately leaks unresolved descriptors and bytes (up to the
batch capacity per failed driver, with no aggregate byte limit). This avoids
reusing memory that may still be visible to the kernel. Do not retry an
ambiguous write automatically. One slow operation can delay the next batch.

Verus checks the shared slot take and composes dispatch, rejected cancellation,
wrong token, successful take and duplicate rejection. The mutation test
inverts token matching. Loom covers cancellation races. Miri exercises
synthetic reordered completions, not kernel submission. The raw pointer
contract, kernel completion guarantee, batch loop and eventual delivery
remain outside the proof.
