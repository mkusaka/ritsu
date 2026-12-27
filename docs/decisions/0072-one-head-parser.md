# 0072 One parser of HTTP/1.1 heads

**Question.** Should ritsu-http and ritsu-ws share the parser of message heads?

| Option | Result |
| --- | --- |
| Two parsers, compared on the same bytes | In use |
| A small crate for `proto` of ritsu-http, used by both | Open. A prototype was measured |
| ritsu-ws depends on ritsu-http | Rejected. It would bring a server and a client (considered) |

**What was tried.** First a property test and a fuzz target that give the same bytes to
both, see [heads.rs](../../crates/ritsu-ws/tests/common/heads.rs). They found three
differences, all fixed in ritsu-ws:

- The handshake accepted a target without a leading slash, such as `*`, and hosts such
  as `a:b:c`. This was the dangerous direction, because ritsu-http refuses them.
- A client refused a reason phrase that is not UTF-8, which RFC 9112 permits.
- Status codes such as 000 were read, and refused later.

After that, 300,000 generated heads and 247,000 fuzz inputs gave no difference beyond
the listed ones.

Then a prototype with a shared crate. Programs are built for size with Rust 1.101.0 on
macOS arm64. Each opens a WebSocket to itself and exchanges one message.

| | Two parsers | Shared crate |
| --- | ---: | ---: |
| Only ritsu-ws, bytes in sections | 385,827 | 394,085 (+2.1%) |
| Only ritsu-ws, file, in steps of 16 KiB | 421,088 | 437,696 (+3.9%) |
| Both crates, bytes in sections | 478,387 | 478,011 (-0.1%) |
| CPU time to compile ritsu-ws, dev | 1.3 s | 1.7 s |
| CPU time to compile ritsu-ws, release | 4.7 s | 5.8 s |
| Lines of ritsu-ws without tests, head and handshake | 936 | 837 |

The prototype has not run the tests of ritsu-ws. Linux was not measured.

**Decision.** Open. The comparison stays in any case until there is one parser.

**Why.** A shared crate would have prevented the dangerous difference, because its
parser checks the target and the host. It costs a program with only WebSockets about
8 KB.

**What would change it.** A release, after which moving public types breaks users.
