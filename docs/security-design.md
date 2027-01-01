# Security review of the design

Does the design of Ritsu invite vulnerabilities, can a program make itself vulnerable
through the public API, and what should be settled before the planned features are
written? Six readers went through the source on 2026-12-30 at `c56d5aad`. The findings
were then tested and mostly fixed on the same day. This page adds to the audits of known
bugs in [protocols](security-protocols.md) and [runtimes](security-runtime.md).

**No memory error and no way to data of another client was found.** With the default
configuration a peer could keep up to 16 MiB of an unfinished WebSocket message for as
long as it liked, and hold a blocked send past its limit. Both are fixed.

| | State |
| --- | --- |
| [What a program has to do itself](#what-a-program-has-to-do-itself) | Open. Each row has a workaround |
| [Limits still to come](#limits-still-to-come) | Planned |
| [Fixed](#fixed) | A test or check for each defect |
| [Before the planned features](#before-the-planned-features) | Conditions for the new core, opt-in limits for each client, HTTP/2 and HTTP/3 |

## What a program has to do itself

Ritsu does not enforce these, so the program must.

Rows marked **New core** in this and the next two sections depended on the
present core. They were checked again on 2027-01-01 at `a7e91fa6`, shared queue
layout, with the runs named in the
[runtime audit](security-runtime.md#rows-checked-again-on-the-new-core). The
named tests pass there. For public `ritsu` selecting this core, the three
fixed rows for WebSocket unfinished messages, blocked writes, and HTTP/1.1
age/body time all passed in the [protocol replay](security-protocols.md#the-new-core).
`panic_retires_task_and_executor_remains_usable` passed in public CI: it
checks recovery after unwind, not containment of the initial panic.
A caller's accept loop still owns its error policy, local work still bypasses
the shared seat limit, and a direct socket connect still needs the caller's
deadline. These remain open design choices, not skipped protocol tests.

| Use | What Ritsu does not do | What to do |
| --- | --- | --- |
| Fetch a URL that a user chose | `Origin::host()` is the text of the URL. It does not say which address the system will connect to, and a redirect names a new host | Decide on resolved addresses, not on the text. Implement `Connect`: resolve, refuse every address that is not allowed, and connect only to the ones that were checked. The client asks the connector for each new connection, also after a redirect, and `HttpsConnector` can wrap it. Leave `max_redirects` at 0 if you do not need it. A filter on `TcpConnector` is proposed |
| Follow redirects of PUT or DELETE | After 301 and 302 both keep their method, also to another origin. Credentials are removed, and a request with a body is not sent to another origin | Leave `max_redirects` at 0 for such requests and decide on each `Location` |
| Choose a resource by the path of a request | The server neither decodes nor normalizes a path | Accept known paths and refuse the rest, see [paths](../crates/ritsu-http/README.md#paths) |
| Log a request | `Debug` hides the usual credentials. It shows other fields, such as an API key, `Sec-WebSocket-Protocol` and the query in `Referer` or `Location` | `Headers::mark_sensitive` for each field that carries a secret |
| Serve peers from `LocalExecutor` or `#[ritsu::main]` without `workers` | A panic of one task unwinds `run_until`, which ends all of them | Serve on a `Runtime`, which contains the panic. Whether `LocalExecutor` should do the same is open. **New core:** open, unchanged: `LocalExecutor` of `proto` keeps the task queue of `ritsu`, and `panic_retires_task_and_executor_remains_usable` passes on it |
| A WebSocket server that only sends | A blocked send can service control frames, but sending alone does not keep the receive path running | Keep receiving, on a split connection if necessary |
| Fetch https URLs with `platform_client_config` on macOS | The system may block the thread while it checks a certificate, and no timeout can interrupt that | `webpki_client_config` in a server |
| Accept connections in a loop of your own | `accept` returns errors that pass, such as a full descriptor table. Ending the loop ends the server, and trying again at once uses a whole CPU | Pause after an error, as `ritsu_http::serve` does. **New core:** open: its `accept` returns the errors as well |
| Open files below a directory | No call confines a path to a directory or refuses links | Build names from an allowed alphabet, and keep the directory out of the reach of others |
| Listen on a Unix socket | The permissions are those of the directory, and there is no call for the identity of the peer | A directory that only the intended users can enter |
| Treat a datagram as a whole message | One that is longer than the buffer is cut, and its length looks ordinary | A buffer one byte larger than the longest message. Refuse a datagram that fills it |
| Use Ritsu inside a program that is not written in Rust | On Linux, vectored writes of std 1.101 do not ask the system to leave out SIGPIPE. Read in its source, not run. The `main` of a Rust program ignores the signal | Ignore SIGPIPE in the process |

These are documented at the item since this review: `Headers::get` returns the first of
several values, `TlsStream::into_inner` needs a read to the end first, a task polled
inside a task-local scope sees its values, and `JoinSet`, `TaskGroup`,
`read_to_end` of a child, `FileSystem::read` and `read_dir` have no limit of memory.

## Limits still to come

The [security policy](plan.md#security-policy) asks for a limit and a deadline by
default. These do not have one yet.

| Where | Missing | Until then |
| --- | --- | --- |
| `Supervisor` | A limit on children; the default grace period is already one minute | Set `ChildSpec::grace` as needed. Do not start a child for each peer |
| `LocalExecutor::spawn_local`, `FutureSet` | A limit on tasks | Take a permit of a `Semaphore` before each one. **New core:** open: neither `LocalExecutor` nor local tasks on a worker have a limit, and the limit of a runtime does not count the latter (`local_tasks_need_no_place`) |
| Name resolution | A bound on how long a running system lookup occupies a thread; the caller's [30 s deadline](dial.md#3-cancellation-and-accounting) does not interrupt it | Limit concurrent peer lookups, counting jobs still running after timeout, not just callers |
| `SocketBuilder::connect` | A deadline of its own, or a word that there is none | Put it into `ritsu::time::timeout`. **New core:** open: its `SocketBuilder::connect` has none either |
| Runtime admission | A default connection-specific limit | Public `RuntimeBuilder::new` defaults to 1,024 shared seats per worker, and public `spawn` is fallible. The prototype builder's optional seat cap is not the public default. This does not add a per-connection scope or charge local tasks. |

## Fixed

Each test failed before the fix, unless the row says otherwise.

| Defect | Test or commit |
| --- | --- |
| An unfinished WebSocket message had no time limit, also during a blocked send ([0227](decisions.md)) | `a_peer_cannot_keep_a_message_unfinished`, `a_blocked_send_does_not_keep_a_message_unfinished`. **New core:** both passed in the [public replay](security-protocols.md#the-new-core) |
| Input of the peer kept a blocked WebSocket write past `send_timeout`. Found while fixing the row above | `input_does_not_extend_the_time_of_a_blocked_write`. **New core:** passed in the public replay |
| A client could hold an HTTP/1.1 connection for ever with a request now and then, and a body had no total time ([0229, 0230](decisions.md)) | `a_connection_that_is_never_idle_ends_with_an_announced_close`, `the_default_configuration_bounds_the_whole_time_of_a_body`. **New core:** both passed in the public replay |
| `Upgrade::protocol` could carry line breaks into a response head ([0228](decisions.md)) | A `compile_fail` example on `Upgrade` |
| `Debug` in ritsu-ws showed subprotocols, in more types than first reported | `client_requests_hide_credentials`, `server_heads_hide_credentials`, `a_negotiated_subprotocol_is_hidden` |
| `Url::parse` kept dot segments that `Url::join` removed ([0222](decisions.md)) | `urls_split_into_origin_and_target`, `references_resolve_against_the_current_url` |
| The default `read_append` panicked or wrapped with a huge limit. `BufReader` held the limit in memory while idle ([0221](decisions.md)) | `a_limit_beyond_the_memory_is_an_error`, `appending_takes_no_memory_for_the_limit` |
| `Debug` of an error printed the value that it returned ([0223](decisions.md)) | `debug_of_an_error_hides_the_returned_value` |
| New core: source numbers ended for good after 2^40. They now start again ([0219](decisions.md)) | `sources_can_be_added_after_the_last_number`. **New core:** passes |
| New core: waiter numbers repeated after 2^32. Besides, a waiter without a ticket reused the number before it, so a late ticket could remove it without any repeat ([0220](decisions.md)) | `an_old_number_never_names_a_later_waiter`, `an_old_ticket_does_not_take_out_one_that_waits_alone`. **New core:** both pass |
| New core on macOS: streams from `connect` and `pair` could raise SIGPIPE. Accepted ones could not, unlike the review said | `no_unix_stream_raises_a_signal`. **New core:** passes |
| New core: the panic of a waker reached another task when a registration failed | `a_waker_that_panics_at_a_refused_source_harms_nobody_else`. **New core:** passes |
| New core: a kernel without memory for a wait ended the process | `a_wait_can_end_early_for_a_signal_or_without_memory`. **New core:** passes |
| New core: no test aborted a local task from another thread. No defect, the test passed at once | `a_local_task_aborted_from_another_thread_ends_on_its_worker`. **New core:** passes |
| The plan for the new core did not repeat the audits | [Security at rehearsal](task-core-stage2.md#security-at-rehearsal), `scripts/audit-tests.py` |
| No fuzz target for the server connection and the TLS handshake, one input length for all, HTTP/2 corpora not replayed on stable | `a78dfdd5`, `c8037fdf`, `de7e1388` |
| No fuzz target for `ClientConnection` and redirects. No defect found | [Target](../fuzz/fuzz_targets/http_client.rs) `http_client`, replayed by [client_exchanges](../crates/ritsu-http/tests/client_exchanges.rs) |
| `ritsu-http-proto` exported the unfinished `h2` to everyone. It now needs the feature `unstable-h2` ([0243](decisions.md)) | No test: the crates that ship build without it |
| The new core ran under Miri only in a workflow started by hand, unlike the review said ("never"). Changes now select it, under both borrow models | `c96adb9f`. **New core:** `suites / miri-proto` passed at `a7e91fa6`, see [runtime rows](security-runtime.md#rows-checked-again-on-the-new-core) for what it leaves out |
| CI: two downloads without a digest, one action by tag, free choice of a runner by input | `646b56d5` |
| CI: a contributor with one merged change could run workflows without approval | Setting changed on 2026-12-30, every outside contributor needs approval for [each run](ci.md) |

Smaller gaps that remain: Miri checks `ritsu` itself under tree borrows only, and what the
runner providers allow for forks cannot be seen from the repository.

## Before the planned features

What to decide before the code. The sections of RFCs are pointers and were not read again
for this page.

### Replacement of the task core

The conditions are in [security at rehearsal](task-core-stage2.md#security-at-rehearsal).
Three points add to them:

- Preserve fallible submission and require applications to bound work from
  untrusted input. No default connection scope or cancellation of detached
  tasks ships with this switch, and `max_connection_age` stays one hour.
  [Opt-in limits and what remains unbounded](accept-scope.md#what-is-bounded-today)
  are separate.
- Started tasks move between workers. Every proof and test that relied on "only the owner
  polls or destroys" needs its new argument first, with Miri and Loom on the moved code.
  See the public replay in the [runtime audit](security-runtime.md#rows-checked-again-on-the-new-core).
- `ritsu-core-proto` enables `internals` of `ritsu` for whoever depends on it. Give the
  core a hidden path of its own. **New core:** open, ritsu-core-proto/Cargo.toml still does.

### Limits for each connection, and tenants

The [accept-scope prototype](accept-scope.md) is an opt-in design candidate,
not a planned default. The following rules still apply to limits a server adds.

- **A key must be an authenticated identity.** An address is not one: it is shared behind
  NAT, an IPv6 client owns a /64, and over UDP it can be forged before validation.
- **Bound the number of keys.** A map from a key that the peer chooses is itself unbounded
  state. It needs a limit, and a seeded hasher or an ordered map.
- **Reserve before authentication.** Otherwise clients that never log in take every
  place, as [fair admission](fair-admission.md) shows for connections.
- A limit that is reached must refuse. Waiting for room inside a handler is the
  deadlock of `spawn_wait`.

### HTTP/2 server

In addition to the [driver tests](http2-design.md#driver-acceptance-tests):

| Subject | What to settle |
| --- | --- |
| One handler for several protocols | It must get the same validated head whatever the protocol. One rule for `:authority`, Host and the name of the certificate, and 421 for a name that the server does not serve (RFC 9113 section 9.1) |
| Routing on raw paths | `:path` is not limited by the grammar of a request line. Ship an iterator over decoded segments first |
| Age of a connection | Before exposure, [drain after one hour by default](http2-api.md#limits-that-applications-meet): send GOAWAY, refuse new streams and let admitted streams finish under existing limits |
| Work after a reset | Cancel the driver-owned stream handler. Detached tasks and already-running blocking jobs can outlive it, so applications must bound and track them explicitly |
| TLS | A helper that offers `h2` and `http/1.1` together, and a decision on ALPN by default |
| Compression of responses | Off by default, and never for a response with a credential, since the length of a body with secrets and input of a peer leaks (BREACH) |
| Fuzzing | A target for the driver, with inputs up to a whole field block |
| The public module | `h2` of `ritsu-http-proto` needs the feature `unstable-h2` until the driver ships. Do not build a server on it: the state machine does not enforce the driver tests |
| A client, later | Refuse PUSH_PROMISE, bound what a server may set, check the certificate before a connection serves a second origin |

### HTTP/3 through Quinn

In addition to the [feasibility note](http3-feasibility.md#limits-a-server-still-needs):

| Subject | What to settle |
| --- | --- |
| Admission | Reserve the place of a driver before a connection is accepted, and count a refusal |
| Work before validation | Limit first packets for the whole endpoint and require Retry under load. Limits for each address apply only after validation (RFC 9000 section 8) |
| One socket for all clients | One task reads for every client, so its work for each packet needs a bound |
| Idle time | Set `max_idle_timeout`. Keep the 10 s for a handshake and the 60 s of HTTP/1.1 |
| 0-RTT | Off. If ever on, only for requests that are safe to repeat, with 425 for the rest (RFC 8470) |
| Migration | Off unless needed. A new path is an address that is not validated (RFC 9000 sections 9 and 21) |
| Keys of the endpoint | Random keys for Retry tokens and stateless resets, never in Debug output, and a rule for several processes behind one address |
| Logs | No `KeyLog` and no qlog unless the program asks |
| HTTP/3 itself | A finite `max_field_section_size`. Dynamic table and blocked streams of QPACK at zero. No push, CONNECT or `:protocol`. The refused names of [0200](decisions.md), and Content-Length against DATA |
| Buffers | Clear reused batches, and never show bytes of an earlier datagram |
| Alt-Svc | Never built from a Host that a peer sent. A client checks the certificate for the origin |
| Trusted code | quinn-udp in the [trusted boundaries](tcb.md), cargo-deny on its lock file, a fuzz target for the adapter |

### Smaller plans

- **Reads without the copy in ritsu-compat** ([0125](decisions.md), rejected for now). The
  copy lets the thread clear its memory after each read. A direct read gives that up.
- **A task without unsafe code, and a pinned future in a shared cell.** Update the
  [unsafe sites](unsafe-sites.txt) and the Miri suites in the same commit.
- **Compression for WebSocket.** Not planned. It would need a limit on the size while
  inflating, and no context shared between messages with secrets.
- **Windows.** No audit has read the fallback backend. Read it before Windows is called
  supported.

## Limits of this review

- Rows that are not under [Fixed](#fixed) were read, not run.
- Not read in full: `uring/`, the readiness backends, `channel.rs`, `sync/locks.rs`,
  `primitives/`, the scheduler of the new core, the proofs. That a buffer of io_uring
  returns only after its completion is therefore not confirmed here.
- rustls, the platform verifier, hyper, h2 and Quinn were not read.
- curl, reqwest, monoio, compio and glommio are still to compare.
