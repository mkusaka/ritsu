# I/O and cancellation

Use `ritsu::io::Listener` and `Stream` for nonblocking TCP. The async-io reactor drives readiness and timers on Linux and supported host platforms. Ritsu owns scheduling. The OS and async-io are outside the proof boundary. A readiness event permits another syscall attempt. It does not transfer buffer ownership to a background driver. A cancelled write may have sent a prefix. Timeout checks the operation first and drops it on expiration.

For regular files, submit owned work to `blocking::Pool`. A full queue rejects immediately. Dropping a result discards the output, including a late file read. Running synchronous operations continue. Explicit shutdown drains and joins workers from outside the pool. Dropping the pool closes admission and lets the threads exit after draining. Avoid waiting synchronously on the same pool from its workers.

The simulator is independent of the OS. `sim::Clock` wakes timers in deadline and registration order when advanced. `sim::Driver` gives every prepared request a process-unique ID. Cancel before submission returns the buffer immediately. Cancel after submission records intent and retains the buffer until completion. Completion wins against a later cancel. Duplicate and stale IDs have no effect. Destroying a simulated driver represents quiescence. A real completion backend must obtain that guarantee from the kernel.
