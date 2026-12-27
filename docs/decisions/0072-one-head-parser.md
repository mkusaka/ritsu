# 0072 One parser of HTTP/1.1 heads

**Question.** Should ritsu-http and ritsu-ws share the parser of message heads?

| Option | Result |
| --- | --- |
| A small crate without I/O, `ritsu-http-proto`, used by both | In use |
| Two parsers, compared on the same bytes | Replaced. It found the difference below |
| ritsu-ws depends on ritsu-http | Rejected. It would bring a server and a client (considered) |

**What was tried.** First a test and a fuzz target gave the same bytes to both. Only
ritsu-ws accepted a target without a leading slash and hosts such as `a:b:c`, and it
refused a reason phrase that is not UTF-8. Before the size was known, the rule was: share
the parser if a program with only ritsu-ws grows by less than 3%. It opens a WebSocket to
itself and is built for size with Rust 1.101.0. The Linux programs were linked on macOS and
not run, and the glibc one without the system libraries.

| Bytes in sections | Two parsers | Shared crate |
| --- | ---: | ---: |
| Linux x86-64, glibc | 481,631 | 493,919 (+2.6%) |
| Linux x86-64, static musl | 594,444 | 606,700 (+2.1%) |
| macOS arm64 | 392,218 | 400,264 (+2.1%) |
| macOS arm64, with ritsu-http too (prototype) | 478,387 | 478,011 (-0.1%) |

Compiling ritsu-ws for release takes 5.8 in place of 4.7 seconds of CPU time (prototype).
Its files for heads and handshake shrink from 936 to 816 lines. A fuzz target compared the
old and the new handshake on 735,545 inputs. They differed only in these ways:

- One empty line before a request is skipped, and HTTP/1.2 counts as HTTP/1.1 (RFC 9110)
- A line may have 8 KiB. Before, only the whole head was limited
- Host, target and length are checked while the head is read. The answer stays 400

ritsu-ws stays stricter on purpose, in checks after the parser. A handshake has at most
16 KiB, since it needs no large cookies. It is not HTTP/1.0, which has no upgrades. It has no
body, since frames follow the head. `Host` has a name, since the checks of origin and known
hosts compare it. `respond` checks Host and target again for requests from other parsers.

**Decision.** Adopted. The comparison went away with the old parser. Tests cover the
stricter rules, and the fuzz target of the handshake covers those on bodies and targets.

**Why.** The difference in targets was dangerous and cannot occur with one parser.

**What would change it.** A need of one crate that the other must not have.
