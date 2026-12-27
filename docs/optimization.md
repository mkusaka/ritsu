# Room for optimization

From a review of the code on 2026-12-27. Rows leave the tables once they are on main.
The [decision log](decisions.md) has their results. Count first, then measure time.

Allocations and bytes for each operation, from a release build with Rust 1.101.0.
CI repeats them on Linux and refuses a [larger number](../perf/baseline/limits.csv).

| Work | Linux x86_64 | macOS arm64 |
| --- | ---: | ---: |
| Spawn and join on a worker, Ritsu | 3, 152 bytes | 5, 296 bytes |
| The same, Tokio 1 multi-thread | 1, 128 bytes | 1, 128 bytes |
| Spawn and join on a local executor, warm, one at a time | 1, 32 bytes | 1, 32 bytes |
| The same with 1,000 in flight | 2.5, 97 bytes | 3.2, 151 bytes |
| HTTP request with 1 field | 5, 1,371 bytes | The same |
| HTTP request with 10 fields | 5, 1,825 bytes | The same |
| Idle HTTP connection, before its first request | See the limits | 3,236 bytes |

macOS has more because its standard library allocates each mutex on first use. The
ten fields are those of a browser. The numbers come from
[baseline.py](../perf/baseline.py).

## Independent of the task core

Row 3 changes the present driver. The part in accept stays useful, the private
registration has to fit the driver that is chosen. The others are in the HTTP and
WebSocket crates.

| Order | Now | Change | Expected | Watch |
| --- | --- | --- | --- | --- |
| 3 | An accepted Linux socket needs two fcntl calls to become nonblocking (read) | accept4 with NONBLOCK, and a private registration for such sockets | 4 system calls become 2 | A socket from the user still needs the check |
| 5 | A response with a large body needs two writes | One vectored write for head and body | 1 write less | Partial writes and cancellation |
| 6 | WebSocket copies, then masks | Mask while copying | One pass over the data less | Fresh key for each frame |

## With the task core

| Now | Change |
| --- | --- |
| A read that has to wait calls read twice before it sleeps | A readiness counter per direction. A short read alone does not prove that the socket is empty |
| Each event takes the lock of a map and upgrades a weak reference | Slab with generations, looked up in batches |
| About ten clock reads per small request (read) | One time per turn where the deadline permits it |

## Decisions

- compact_str suits short text that the program builds, such as targets and
  extension methods. Received fields are better served by offsets. Values are bytes.
- An arena suits data of one request. Tasks end in any order, so an arena would hold
  their memory. An arena for a whole connection keeps the peak that a client chose.
- Rejected for now, see the [reasons](decisions/0063-rejected-optimizations.md): MSG_ZEROCOPY, splice and sendfile by default, busy polling,
  EPOLLEXCLUSIVE, intrusive channel lists, a timer wheel, and weaker atomics without
  a measurement and a proof.
- CI should guard allocations per task and request, sizes of typical tasks, system
  calls per request and the size of the smallest program. These do not depend on the
  load of the machine.
