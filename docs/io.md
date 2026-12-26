# I/O and cancellation

Use `ritsu::io::Listener` and `Stream` for nonblocking TCP. The async-io reactor drives readiness and timers on Linux and supported host platforms. Ritsu owns scheduling. The OS and async-io are outside the proof boundary. A readiness event permits another syscall attempt. It does not transfer buffer ownership to a background driver. A cancelled write may have sent a prefix. Timeout checks the operation first and drops it on expiration.

For regular files, submit owned work to `blocking::Pool`. A full queue rejects immediately. Dropping a result discards the output, including a late file read. Running synchronous operations continue. Explicit shutdown drains and joins workers from outside the pool. Dropping the pool closes admission and lets the threads exit after draining. Avoid waiting synchronously on the same pool from its workers.

The simulator is independent of the OS. `sim::Clock` wakes timers in deadline and registration order when advanced. `sim::Driver` gives every prepared request a process-unique ID. Cancel before submission returns the buffer immediately. Cancel after submission records intent and retains the buffer until completion. Completion wins against a later cancel. Duplicate and stale IDs have no effect. Destroying a simulated driver represents quiescence. A real completion backend must obtain that guarantee from the kernel.

## Datagram and local IPC

Use `Datagram::bind` with a socket address and pass one buffer per packet to
`recv_from` or `send_to`. Zero bytes are a valid UDP message. A short receive
buffer can truncate a datagram. On Unix, `UnixStream::pair` provides an
unnamed connected pair. Use `UnixListener::bind` and `UnixStream::connect`
for filesystem endpoints. The caller is responsible for removing the socket
path. Stream reads and writes may transfer a prefix.

## Backpressure and cancellation

The [counter service](../crates/ritsu/examples/counter.rs) opens 128 loopback
connections in batches of 16. The accept task hands sockets to a single
counter through a four-slot bounded queue. Clients exchange fixed-size frames.
The coordinator checks all acknowledgements, the final total and termination
under one deadline. This is a controlled integration workload without retries,
persistence or authentication. It makes no delivery guarantee after failures.

`ritsu::sync` exposes async-channel bounded MPMC and async-lock mutex, RwLock,
barrier and semaphore types. These dependencies are outside the proofs.
`CancellationToken` is cooperative and sticky across clones. The waiter
registers with event-listener, then checks the atomic flag again. The
[registration model](../crates/ritsu/loom/tests/cancellation.rs) assumes
serialized registration and notification. Removing the second check exposes
a lost notification. Cancellation does not preempt blocking code.

Run `cargo +stable run --release --locked -p ritsu --example counter` to
exercise the complete loopback service locally.
