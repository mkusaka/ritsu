# Ritsu

A Rust async runtime built alongside machine-checked specifications. Experimental, unpublished, and not yet verified end to end.

**Using Ritsu**

- [Guide for Tokio users](docs/guide.md): tasks, blocking work, cancellation, channels, timeouts, files and current limits
- [Runtime](docs/runtime.md), [I/O](docs/io.md), [file system](docs/fs.md), [owned file operations](docs/files.md) and [io_uring](docs/uring.md). [Platform support](docs/platforms.md)

**Changing Ritsu**

- [Design](docs/design.md), [roadmap](docs/plan.md) and [engineering log](docs/progress.md)
- [Synchronization primitives](docs/primitives.md) and [performance measurements](docs/performance.md)

**Checking the proofs**

- [Acceptance ledger](docs/p0.md) and [trusted boundaries](docs/tcb.md)
- [End-to-end witnesses](docs/e2e.md), [task rights and progress](docs/temporal.md) and [memory model experiments](docs/memory.md)

The [docs directory](docs) has notes on individual components.
- [P0 acceptance ledger and trusted boundaries](docs/p0.md)
- [Storage and reclamation](docs/storage.md), [file system](docs/fs.md) and [bounded streams](docs/buffered.md)
- [Architecture and verification boundaries](docs/design.md)
- [Implementation plan and parallel work packages](docs/plan.md)
- [Engineering log and evidence](docs/progress.md)
- [End-to-end witnesses](docs/e2e.md), [worker cleanup](docs/worker-cleanup.md) and [native waiters](docs/primitives.md)
- [Ticket executor](docs/ticket-executor.md), [ticket workers](docs/ticket-pool.md), [bounded mailbox](docs/mailbox.md) and [compact task trade-offs](docs/compact.md)
- [Owned file operations](docs/files.md) and [service soak](docs/soak.md)
- [Workers, work stealing and cancellation groups](docs/runtime.md), [targeted wakeups](docs/fanout.md) and [join refinement](docs/join.md)
- [TCP, UDP, Unix IPC, synchronization and simulation](docs/io.md) and [Linux io_uring](docs/uring.md)
- [Signals, child processes and standard streams](docs/os.md)
- [Task rights and verus-tla](docs/temporal.md), [memory experiments](docs/memory.md) and [completion ownership](docs/completion.md)
- [Recycler identity](docs/recycler.md) and [worker reservations](docs/stealing.md)
- [Performance comparisons](docs/performance.md), [stress probes](docs/stress.md) and [follow-up notes](docs/follow-ups.md)

Ritsu runs standard Rust futures on a local executor or a bounded worker pool. Fixed placement is the default. Opt-in stealing moves only unclaimed jobs. The workspace separates executable scheduling policy from reusable proofs of task lifecycle and memory handoff. A proof about an abstract transition system does not certify the executor or the Rust memory model.

## Try it

With stable Rust from rustup, run the examples. The first prints `42`.

```sh
cargo +stable run --locked -p ritsu --example hello
cargo +stable run --locked -p ritsu --example roundtrip
cargo +stable run --locked -p ritsu --example counter
cargo +stable bench --locked -p ritsu --bench spawn_join
```

Use `LocalExecutor::spawn_local` for a local future, including a non-Send future. Drive it with `run_until` or `tick`. Dropping an attached task requests cancellation. Call `detach` to let it continue while the executor runs. A blocking poll stalls the owner. Use `Runtime::new(workers, capacity_per_worker)` to submit Send futures across worker threads. The roundtrip example combines a task group, a deadline and TCP over loopback. The counter example uses `Runtime::with_work_stealing` and a bounded queue to process 128 requests.

## Development and cloud setup

For a disposable x86_64 Linux environment with rustup, curl, unzip, tar and sha256sum on PATH, run the following from the checkout. Allow downloads during setup. The script updates stable, installs Rust 1.100.1 for Verus, replaces cargo-nextest in Cargo's bin directory and registers a development toolchain named ohm. Keep the checkout path stable for the toolchain link.

```sh
bash scripts/bootstrap.sh
bash scripts/check.sh fast
bash scripts/check.sh extended
```

Use [Ohm](https://github.com/astral-experiments/ohm-rust) for local iteration only. Set `WITH_OHM=0` to skip its installation and omit the fast command. The default check runs official stable formatting, Clippy, nextest, doctests, the example and standalone Verus checks. Use `stable` or `proofs` to run one suite. Override `VERUS` with an absolute executable path for a separate installation. Cargo alone does not run proofs.

The extended command adds the two standalone Loom suites, verus-tla, wake and slot and buffer mutation controls, comparison harness linting and compact allocation checks. It needs network access for uncached dependencies. To include the separate iRC11 experiment, set `IRC11_VERUS` as described in [memory experiments](docs/memory.md). CI uses seven independent suites on Linux. The separate strict ring suite requires kernel support and runs with the optional feature enabled. Ohm, iRC11 and timing measurements run separately.


## Linux file operations

Enable the `uring` Cargo feature and create `ritsu::uring::Driver::new(32)`.
The driver owns a dedicated ring thread. A request takes ownership of a file
and vector and returns a future. Cancellation is effective before dispatch.
After dispatch the driver drains the operation even when the caller leaves.
See the [example and limits](docs/uring.md). Run `bash scripts/check.sh uring`
to require native I/O on a compatible host.

### Additional acceptance checks

On Linux, run `bash scripts/dependencies.sh` for the four Cargo graphs.
Use `bash scripts/check.sh extended` for stable, executable proofs, Loom,
temporal checks, controls and comparison builds. Install nightly with Miri
before `bash scripts/check.sh miri`. A host permitting ring setup is
required for `bash scripts/check.sh uring`. The strict job forbids fallback.
See the ledger for the distinction between these tests and verification.
