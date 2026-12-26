# Bounded filesystem service

`ritsu::fs::FileSystem::new(workers, capacity)` allocates a fixed blocking
pool. Keep the service alive while borrowed File handles exist. Shutdown
drains admitted work and joins the pool outside the executor. The queue
limit excludes currently executing workers. A full queue returns
WouldBlock before submission. A worker panic or lost reply yields
BrokenPipe. Once submitted, dropping the observer does not retract
the operation or undo side effects.

- Use open for reading, create for read/write with truncation and
  open_with for custom standard OpenOptions. Whole-file read/write,
  metadata, read_dir, create_dir_all, copy, rename, remove_file and
  empty-directory removal run on this pool. read_dir materializes the
  directory contents. Whole-file reads can also allocate arbitrarily.
- File implements the common AsyncRead, AsyncWrite and fs::AsyncSeek.
  Borrowed reads and writes stage at most 64 KiB per operation. Vectored
  operations transfer owned vectors and can produce a short result.
  Inspect the returned count. write_all consumes a complete Vec.
- The single cursor permit moves into the admitted closure. Cancellation
  cannot let a later cursor operation overtake it. The closure drops its
  handle and releases the permit before publishing a result. Explicit
  close waits for earlier cursor operations and consumes this handle.
  Closing does not imply durable storage. Use sync_data or sync_all when
  durability is required. A cancelled close still drops the handle.
- read_at and write_at duplicate the descriptor synchronously and submit
  to a caller-selected [file driver](files.md). Use Policy::Auto for
  native setup with blocking fallback. Admission failure returns the
  input buffer. Submitted position-independent operations can outlive
  this handle and run concurrently with cursor operations. Do not use
  append mode for positioned writes or race conflicting operations.
- resolve runs the platform resolver through the same bounded pool.
  A slow resolver can occupy a worker. Use a separate FileSystem for
  competing classes of blocking work.

The [integration tests](../crates/ritsu/tests/fs.rs) cover path lifecycle,
failed lookups, vector transfer, positional saturation and cursor isolation.
A module test holds an admitted operation across observer cancellation,
then checks the cursor credit and queue-full behavior. The semaphore
credit proof and file driver transition proofs cover constituent steps.
There is no proof of filesystem semantics, resource lifetime through
arbitrary worker panics, ordering under conflicting callers, or progress
of blocking system calls. The platform filesystem, resolver, pool,
descriptor duplication and cancellation delivery remain trusted.
Direct I/O with aligned storage, comparative throughput and broader
filesystem Loom exploration remain open.

## Cursor and timer evidence

The [cursor and timer witness](../crates/ritsu/proofs/file_cursor.rs)
checks the production 64 KiB stage bound, acceptance of short transfers,
timer generation and withdrawal. It assumes valid initialized OS read
counts and correct invocation. The [Loom test](../crates/ritsu/loom/tests/file_cursor.rs)
uses the production cursor lease with atomic mock resources. A later holder
can observe availability only after descriptor release. A negative control
publishes availability from cancellation before the worker finishes. The
model abstracts permit acquisition and worker delivery. The timer tests
also check cancellation and reset of 256 outstanding registrations.

The [byte-stream test](../crates/ritsu/tests/byte_stream.rs) writes a
131,079-byte file through an owned positional submission and transfers it
through a generic pooled copier from file to TCP and TCP to file. It
checks the returned allocation address, EOF, half-close, restored pool
capacity and the entire destination. Require a ring on supported Linux
with `RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --test byte_stream`.
Without that flag the setup policy is automatic.
