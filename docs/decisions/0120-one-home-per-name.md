# 0120 One home for each public name

**Question.** Which names should the first release have? Many items had two or three
paths, some names meant two things, and parts for tests were public.

| Old | New | Uses that change | Gates that name it |
| --- | --- | ---: | --- |
| `io::{sleep, timeout, timeout_at, now, Elapsed, Timer, Interval, MissedTick, TestClock}` | `time::` | 483 paths in 128 files | none |
| `oneshot::` | `channel::oneshot::` | 119 paths in 37 files | `temporal.sh`, one proof and one Loom test by file |
| `sync::{bounded, mpsc, watch, ...}` | `channel::` | 16 paths in 4 files | none |
| `channel::mpmc::` | `channel::` | 18 paths in 8 files | none |
| `primitives::{Event, Notify, Semaphore, ...}` | `sync::` | 67 paths outside the crate | none, the files stay |
| `io::Stream` | `io::TcpStream` | 335 in 64 files | none |
| `io::Listener` | `io::TcpListener` | 174 in 57 files | none |
| `io::Datagram` | `io::UdpSocket` | 119 in 15 files | none |
| `sync::Worker` | `sync::WaitGuard` | 22 in 9 files | `concurrent-types.txt` |
| `sync::OnceLock` | `sync::OnceCell` | 5 in 4 files | none |

These stay in the code and leave the public API. The feature `internals` opens them as
`ritsu::internal`. It is off by default and promises nothing between versions.

| Hidden | Uses outside `ritsu` |
| --- | --- |
| `mailbox` | ritsu-check, ritsu-stress, perf |
| `sim::{Driver, Completion, Id}` | none |
| `shutdown_idle_timer`, `shutdown_idle_reactor` | ritsu-stress |
| `Parker`, `Unparker` | perf |
| `WaitQueue`, `AtomicWaker` | ritsu-check, ritsu-stress, perf |
| `stream::from_sim_interval` | none |

**What was tried.** The compiler counted the uses of types and functions, which were marked
as deprecated for that. The paths were counted from the parsed `use` statements.

**Decision.** Adopted by the owner. No old path stays, because nothing is released.

**Why.** Two paths make a reader ask for the difference. `io::Stream` and `stream::Stream`
had nothing in common, and a `Worker` that is no worker misleads. No crate for users needs
a hidden item, only tests and measurements do.

**Not changed.** `AutoResetEvent`, the number of event types, `race`, `either` and `select`,
`Phaser`, the twins of the vectored calls of `File`, its lifetime and the `Rejected` types.

**What would change it.** A user who needs a hidden item.
