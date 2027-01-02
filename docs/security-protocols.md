# Known protocol attacks

Do known attacks on HTTP/1.1, HTTP/2, HPACK, WebSocket and TLS work against Ritsu?
Checked on 2026-12-29 against public advisories and the security sections of RFC 9112,
9113, 7541 and 6455.

**The audit found no known attack that needs a fix in HTTP/1.1, WebSocket or TLS.** The HTTP/2
state machine had three gaps, now fixed. No shipped server uses it yet, because
`ritsu-http-proto::h2` has no driver. The later [design review](security-design.md) led to two gaps
in the time limits of WebSocket connections and one in those of HTTP/1.1 connections, now fixed.

The audit's no-driver status was superseded by the [experimental HTTP/2 server](one-server.md); its stable acceptance gate remains open.

| Verdict | Rows | Meaning |
| --- | ---: | --- |
| Covered | 57 | The code refuses or bounds it. The code was read, and a test is named unless the row says otherwise |
| Fixed | 6 | Fixed with this audit or a later one. The regression test failed before the fix |
| Not applicable | 7 | The feature does not exist here |
| Open | 8 | Left to the application or to the future HTTP/2 driver |

**Open items**

| Item | What to do |
| --- | --- |
| HTTP/2 driver | Pass the [driver acceptance tests](http2-design.md#driver-acceptance-tests) before HTTP/2 is enabled |
| One client address can use every connection | Limit connections per address in the application or in front of it. [Limits of ritsu-http](../crates/ritsu-http/README.md) |
| A slow server can hold a client request | Put the whole request into `ritsu::time::timeout`. The client bounds the final response head after upload and each response body piece, but has no whole-request deadline |
| A slow reader can hold a blocked WebSocket `send` | Put `send` into `ritsu::time::timeout`. `send_timeout` bounds each wait, not the sum |
| `server_config` of ritsu-tls offers no ALPN | Set `alpn_protocols`, so that a client of another protocol fails the handshake |
| hyper through ritsu-compat | Set the [limits for untrusted clients](../crates/ritsu-compat/README.md#limits-for-untrusted-clients). hyper has no limit for body size, slow bodies or connections |

For later evidence, including tests of the HTTP/2 driver, including tests predating the public opt-in,
see the [two-year changelog comparison](upstream-fixes.md#http1-and-client-pools).

## The new core

At `a7e91fa6`, public `ritsu` still selected the fixed core. The eleven
rows formerly marked "open until `ritsu` uses it" are superseded by this
replay. The three protocol limits open on either core are unchanged.

At `ef7400f7`, [Full Checks 53195578453](https://github.com/mkusaka/ritsu/actions/runs/53195578453)
ran public `ritsu` with the shared queue. `stable ohm` (job `164731058763`)
ran the default-feature tests; `features` (job `164731058808`) ran HTTP/1.1
`age` with `test-clock`. This distinguishes protocol limit evidence from the
parser-only checks included in two rows.

| Row | Public shared-core result and evidence |
| --- | --- |
| HTTP chunk extensions | Pass: `each_limit_holds_at_its_boundary` (parser), `framing_bytes_do_not_extend_the_body_timeout` (server and client). |
| HTTP slow heads | Pass: `each_wait_has_its_own_timeout`. |
| HTTP slow bodies and readers | Pass: `the_default_configuration_bounds_the_whole_time_of_a_body`, `the_default_configuration_rejects_a_trickled_body`, `a_reader_that_trickles_loses_its_response`, `one_byte_before_each_write_deadline_does_not_hold_a_response`. |
| HTTP connection age | Pass: `a_connection_that_is_never_idle_ends_with_an_announced_close`. The age applies to reuse, not an active exchange. |
| HTTP unread body | Pass: `unread_bodies_are_drained_or_close_the_connection`. |
| WebSocket pending pong limit | Pass: `blocked_output_does_not_stop_input`. |
| WebSocket unfinished message | Pass: `a_peer_cannot_keep_a_message_unfinished` and `a_blocked_send_does_not_keep_a_message_unfinished`. |
| WebSocket blocked write | Pass: `input_does_not_extend_the_time_of_a_blocked_write`. |
| WebSocket close | Pass: `close_is_bounded_and_eof_is_not_a_close`. |
| WebSocket handshake | Pass: `handshakes_are_bounded` and `rules_beyond_those_of_the_parser`. |
| TLS handshake | Pass: `an_oversized_client_hello_is_answered_with_an_alert` in the default-feature run. `a_silent_client_loses_its_connection_after_the_handshake_timeout` passed with `ritsu-tls/http` on `43a53c8e` in [Full Checks 53205551427, job 164762581635](https://github.com/mkusaka/ritsu/actions/runs/53205551427/job/164762581635). |

## HTTP/1.1

Tests without a path are in [proto.rs](../crates/ritsu-http-proto/tests/proto.rs) for
the parser and in [server.rs](../crates/ritsu-http/tests/server.rs) or
[client.rs](../crates/ritsu-http/tests/client.rs) for connections. The malformed inputs
of `every_split_point_gives_the_same_result` run at every split.

| Attack | Verdict | Evidence |
| --- | --- | --- |
| CL.TE and TE.CL: both lengths in one message | Covered | `AmbiguousLength` in requests and responses. `every_split_point_gives_the_same_result`, `unusable_connections_are_recognized` |
| TE.TE: repeated, unknown or disguised codings ([RUSTSEC-2026-0730](https://rustsec.org/advisories/RUSTSEC-2026-0730.html), [CVE-2021-21299](https://github.com/hyperium/hyper/security/advisories/GHSA-6hfq-h8hq-87mf)) | Covered | Only one plain `chunked` is accepted. Same corpus |
| Transfer-Encoding on HTTP/1.0 ([RUSTSEC-2026-0034](https://rustsec.org/advisories/RUSTSEC-2026-0034.html)) | Covered | Refused. Same corpus |
| Content-Length with a sign, a list or an overflow ([CVE-2021-32715](https://github.com/hyperium/hyper/security/advisories/GHSA-f3pg-qwvg-p99c)) | Covered | Equal decimals only, checked arithmetic. `wire_numbers_accept_u64_max_and_reject_the_next_integer` |
| Chunk size overflow or odd digits ([CVE-2021-32714](https://github.com/hyperium/hyper/security/advisories/GHSA-5h46-h7hh-c6x9), [RUSTSEC-2026-0181](https://rustsec.org/advisories/RUSTSEC-2026-0181.html)) | Covered | Checked arithmetic, no sign or space. `hexadecimal_prefix_and_extension_errors_are_stable_across_splits` and the same corpus |
| Bare LF or CR, folded lines, space before the colon ([CVE-2025-22871](https://pkg.go.dev/vuln/GO-2025-3563)) | Covered | Refused in head, chunk lines, quoted extensions and trailers. Same corpus |
| Chunk extensions: bad quotes, or many bytes for little body ([RUSTSEC-2026-0553](https://rustsec.org/advisories/RUSTSEC-2026-0553.html), [CVE-2023-39326](https://pkg.go.dev/vuln/GO-2023-2382)) | Covered | 256 bytes per line and 4 KiB per body. `each_limit_holds_at_its_boundary`, `framing_bytes_do_not_extend_the_body_timeout`. **New core:** passed in the public replay |
| Trailers that change framing or credentials ([RUSTSEC-2026-0446](https://rustsec.org/advisories/RUSTSEC-2026-0446.html), [RUSTSEC-2026-0552](https://rustsec.org/advisories/RUSTSEC-2026-0552.html)) | Covered | Refused names, 8 KiB, never merged with the headers. Same corpus, `bodies_and_trailers_have_exact_contents` |
| Large heads, many fields, repeated scans ([RUSTSEC-2023-0065](https://rustsec.org/advisories/RUSTSEC-2023-0065.html), [CVE-2023-24534](https://pkg.go.dev/vuln/GO-2023-1704)) | Covered | 64 KiB, 100 fields, 8 KiB per line, each byte scanned once. `each_limit_holds_at_its_boundary` |
| Slow heads, also of a later request ([RUSTSEC-2026-0554](https://rustsec.org/advisories/RUSTSEC-2026-0554.html)) | Covered | 10 s for the whole head. `each_wait_has_its_own_timeout`. **New core:** passed in the public replay |
| Slow bodies and slow readers | Covered | 30 s without progress, 240 B/s, and 10 minutes for a whole request body. `the_default_configuration_bounds_the_whole_time_of_a_body`, `the_default_configuration_rejects_a_trickled_body`, `a_reader_that_trickles_loses_its_response`, `one_byte_before_each_write_deadline_does_not_hold_a_response`. **New core:** passed in the public replay |
| A connection held for ever with a request now and then | Fixed | The response after one hour announces the end. The client can connect again. `a_connection_that_is_never_idle_ends_with_an_announced_close` in [age.rs](../crates/ritsu-http/tests/age.rs). **New core:** passed in the public replay |
| Unread body taken for the next request ([RUSTSEC-2025-0037](https://rustsec.org/advisories/RUSTSEC-2025-0037.html)) | Covered | Drained within 64 KiB and 1 s, or closed. `unread_bodies_are_drained_or_close_the_connection`. **New core:** passed in the public replay |
| Pipelining: work in parallel, service after an error | Covered | One request at a time, one error, then close. `pipelined_requests_answer_in_order_for_every_split`, `malformed_requests_get_one_error_and_no_further_service` |
| Expect: a body that the server refused or never invited | Covered | `continue_is_sent_only_when_the_body_is_wanted` |
| Early bytes after Upgrade or CONNECT read as a request ([RUSTSEC-2026-0033](https://rustsec.org/advisories/RUSTSEC-2026-0033.html), [CVE-2026-94439](https://pkg.go.dev/vuln/GO-2026-6613), [CVE-2026-56866](https://pkg.go.dev/vuln/GO-2026-6605)) | Covered | The server answers CONNECT with 501 and closes. The client sends CONNECT without a body. `a_handler_takes_the_stream_with_early_bytes`, `connect_opens_a_tunnel_or_returns_the_refusal` |
| A cut message taken as complete ([RFC 9112 section 11.3](https://www.rfc-editor.org/rfc/rfc9112#section-11.3)) | Covered | `UnexpectedEof` with a length or chunks. A body that ends with the connection shows a cut only over TLS. `unusable_connections_are_recognized`, `truncated_or_reset_input_ends_without_a_response` |
| Response splitting and request injection ([RUSTSEC-2026-0729](https://rustsec.org/advisories/RUSTSEC-2026-0729.html)) | Covered | `injection_is_rejected_without_output` |
| Two hosts, or a URI that names another ([RUSTSEC-2026-0388](https://rustsec.org/advisories/RUSTSEC-2026-0388.html)) | Covered | Exactly one valid Host, equal to the URI. Same corpus |
| Client: stray or endless responses, desynchronized reuse | Covered | At most 16 interim responses. `bytes_sent_between_requests_never_answer_the_next_one`, `unusable_connections_are_recognized` |
| Client: credentials after a redirect ([CVE-2023-45289](https://pkg.go.dev/vuln/GO-2024-2600)) | Covered | `redirects_are_opt_in_and_shed_credentials_across_origins` |
| Client: connection of another origin or scheme ([CVE-2026-97053](https://pkg.go.dev/vuln/GO-2026-7049)) | Covered | `http_and_https_origins_have_separate_pools` |
| h2c upgrade smuggling ([CVE-2022-41721](https://pkg.go.dev/vuln/GO-2023-1495)) | Not applicable | There is no h2c. The HTTP/2 preface gets 505 |
| Decompression bombs ([RUSTSEC-2026-0455](https://rustsec.org/advisories/RUSTSEC-2026-0455.html)) | Not applicable | Bodies are never decompressed |
| Proxy faults: forwarded Connection options, path rewriting ([RUSTSEC-2026-0390](https://rustsec.org/advisories/RUSTSEC-2026-0390.html)) | Not applicable | There is no proxy. A program that forwards requests has to remove these fields |
| One address takes all connections | Optional limit, off by default | `ServeConfig::max_connections_per_peer`: `a_greedy_address_leaves_places_for_its_neighbour`. Without it `max_connections` is shared by all clients ([limits](fair-admission.md#a-limit-for-each-address)) |
| Client: a server that sends one byte per wait | Open | Each wait has a limit, the sum has none |

## WebSocket

Tests are in [frame.rs](../crates/ritsu-ws/tests/frame.rs),
[handshake.rs](../crates/ritsu-ws/tests/handshake.rs) and
[connection.rs](../crates/ritsu-ws/tests/connection.rs).

| Attack | Verdict | Evidence |
| --- | --- | --- |
| Missing or unexpected mask, reserved bits, long forms of a length | Covered | `malformed_corpus`, `lengths_use_the_shortest_form` |
| Predictable masks ([RFC 6455 section 10.3](https://www.rfc-editor.org/rfc/rfc6455#section-10.3)) | Covered | Keys come from the operating system, read in [session.rs](../crates/ritsu-ws/src/session.rs). No test |
| Memory for a declared length, length overflow ([RUSTSEC-2022-0035](https://rustsec.org/advisories/RUSTSEC-2022-0035.html), [CVE-2020-27813](https://pkg.go.dev/vuln/GO-2020-0019)) | Covered | 16 MiB per frame and message, checked at the header. `limits_apply_to_headers_and_across_fragments` |
| Fragmented or large control frames | Covered | `malformed_corpus`, `control_frames_interleave_with_fragments_at_every_split` |
| Empty messages that nest calls ([RUSTSEC-2026-0694](https://rustsec.org/advisories/RUSTSEC-2026-0694.html)) | Covered | The receiver is a loop. `many_empty_frames_do_not_nest` |
| Many frames that contribute little message data | Fixed | Receives and blocked sends account for framing work separately from data bytes. `a_turn_takes_less_input_with_many_frames_than_with_much_payload` |
| Invalid UTF-8 | Covered | Checked as it arrives. `malformed_corpus` |
| Ping floods without reading | Covered | Only the latest 16 answers wait. `blocked_output_does_not_stop_input`. **New core:** passed in the public replay |
| An unfinished message kept open with single bytes, pings or empty fragments | Fixed | 5 minutes after its first byte, whatever arrives. `a_peer_cannot_keep_a_message_unfinished`, `a_blocked_send_does_not_keep_a_message_unfinished`, `input_that_is_always_ready_does_not_extend_the_time_of_a_message` **New core:** earlier timeout replay passed; the new always-ready fixture is separate |
| Input that keeps a blocked write past `send_timeout` | Fixed | The limit holds whatever the peer sends. `input_does_not_extend_the_time_of_a_blocked_write`. **New core:** passed in the public replay |
| Output held by slow reading | Open | It stays as long as the peer takes some bytes within each `send_timeout`. **New core:** unchanged, open on either core |
| Close that never ends, EOF taken for a close | Covered | `close_is_bounded_and_eof_is_not_a_close`. **New core:** passed in the public replay |
| Slow or large handshakes | Covered | 10 s and 16 KiB. `handshakes_are_bounded`, `rules_beyond_those_of_the_parser`. **New core:** passed in the public replay |
| Pages of other sites, DNS rebinding | Covered | The same host is required by default. DNS rebinding needs `hosts`. `origin_policies`, `known_hosts_stop_dns_rebinding` |
| Compression bombs and leaks | Not applicable | No extension is offered or accepted |

## HTTP/2 and HPACK

"Covered" here is about the state machine. D numbers name the
[driver acceptance tests](http2-design.md#driver-acceptance-tests) that must also pass.
Tests are in [streams](../crates/ritsu-http-proto/src/h2/streams/tests.rs),
[fields](../crates/ritsu-http-proto/src/h2/streams/field_tests.rs),
[hpack](../crates/ritsu-http-proto/src/h2/hpack/tests.rs) and
[frames](../crates/ritsu-http-proto/src/h2/frame_tests.rs).

| Attack | Verdict | Evidence |
| --- | --- | --- |
| Field blocks for closed streams or after shutdown. A 25-octet frame could cost 64 KiB of decoding | Fixed | 256 per second, [decision 0199](decisions.md#decisions). `discarded_frames_have_a_budget` |
| Empty DATA on closed streams and GOAWAY without a budget | Fixed | 4096 per second with other small frames, decision 0199. Same test |
| Trailers with names that HTTP/1.1 refuses | Fixed | One list for both, decision 0200. `content_length_checked_at_each_possible_end` |
| Rapid Reset ([CVE-2023-44487](https://nvd.nist.gov/vuln/detail/CVE-2023-44487)) | Covered | 64 per second, whatever is live. `resets_ack_and_control_budgets`. D1, D2 |
| MadeYouReset ([VU#767506](https://kb.cert.org/vuls/id/767506), CVE-2025-8671) | Covered | Resets by the server for errors of the peer have their own 64 per second. Same test. D1, D2 |
| CONTINUATION flood ([VU#421644](https://kb.cert.org/vuls/id/421644)) | Covered | 16 frames, 64 KiB, 10 s. `continuation_limits_and_deadlines` |
| Data dribble and zero windows ([CVE-2019-9511](https://kb.cert.org/vuls/id/605641), CVE-2019-9517, [CVE-2023-43622](https://httpd.apache.org/security/vulnerabilities_24.html)) | Covered | 64 KiB queued per stream, 1 MiB in all, 30 s without progress. `stalled_stream_sibling_connection_and_socket`. D5, D6 |
| Ping flood (CVE-2019-9512) | Covered | 16/s plus one request per nonempty DATA batch charged to the shared 4096/s bucket, 128 waiting controls. `bdp_payload_and_grants_cannot_mint_probes`, D4 |
| Priority loop (CVE-2019-9513) | Covered | No tree, 256 per second. `priority_ids_and_active_bound` |
| Reset flood by invalid requests (CVE-2019-9514) | Covered | As MadeYouReset |
| Settings flood and window churn (CVE-2019-9515, [CVE-2026-78669](https://pkg.go.dev/vuln/GO-2026-6611)) | Covered | 8 per second over at most 100 streams. `charged_events_share_their_wire_buckets` |
| Empty field names (CVE-2019-9516) | Covered | Each field counts 32 octets more, at most 100. `budget_boundaries` |
| Empty frames (CVE-2019-9518, [RUSTSEC-2026-0258](https://rustsec.org/advisories/RUSTSEC-2026-0258.html)) | Covered | 4096 per second. `charged_events_share_their_wire_buckets` |
| HPACK bomb, also with cookies or Host ([CVE-2026-47774](https://github.com/envoyproxy/envoy/security/advisories/GHSA-22m2-hvr2-xqc8), [CVE-2026-73550](https://github.com/envoyproxy/envoy/security/advisories/GHSA-qgf6-qvhw-4hvh)) | Covered | Decoded size is charged before each copy: 64 KiB, 8 KiB per field. `budget_boundaries` |
| HPACK table sizes, integers and Huffman padding ([CVE-2022-41723](https://pkg.go.dev/vuln/GO-2023-1571), [RUSTSEC-2023-0085](https://rustsec.org/advisories/RUSTSEC-2023-0085.html)) | Covered | Fixed table of 4096 octets. `table_updates_and_eviction`, `integers` |
| Encoder table changed by the peer ([CVE-2026-97032](https://pkg.go.dev/vuln/GO-2026-6617)) | Covered | The encoder has no table. `all_static_and_binary_literals_round_trip` |
| Window overflow, credit returned twice or lost with padding ([CVE-2026-78663](https://pkg.go.dev/vuln/GO-2026-6612)) | Covered | `window_scopes_and_settings_in_order`, `wire_padding_discard_and_replayed_consumption`, and the [proof](../crates/ritsu-http-proto/proofs/h2_streams.rs) of the arithmetic |
| Reused IDs, DATA after a reset or GOAWAY, open trailers ([CVE-2026-141404](https://httpd.apache.org/security/vulnerabilities_24.html), [CVE-2026-73513](https://github.com/envoyproxy/envoy/security/advisories/GHSA-jjmm-fw8p-crpw)) | Covered | `server_states_and_late_frames`, `goaway_refusal_and_decode_order` |
| Bad settings values, unknown frames, PUSH_PROMISE ([CVE-2026-33814](https://pkg.go.dev/vuln/GO-2026-4918), [CVE-2026-27141](https://pkg.go.dev/vuln/GO-2026-4559)) | Covered | `ordered_settings_and_receipts`, `error_scope_and_checked_sizes`, `charged_events_share_their_wire_buckets` |
| Missing or repeated pseudo-fields, :authority against Host ([CVE-2026-138782](https://httpd.apache.org/security/vulnerabilities_24.html)) | Covered | `malformed_fields_are_stream_errors` |
| Connection-specific fields, and line breaks that smuggle after a downgrade to HTTP/1.1 ([CVE-2021-33193](https://httpd.apache.org/security/vulnerabilities_24.html), [CVE-2026-78660](https://pkg.go.dev/vuln/GO-2026-6610)) | Covered | Same test |
| Cookie crumbs that a reader sees only in part | Covered | Joined with `; ` before a handler sees them. `decoded_head_and_trailers` |
| Secrets guessed from the compressed length ([RFC 7541 section 7.1](https://www.rfc-editor.org/rfc/rfc7541#section-7.1)) | Covered | No dynamic table in the encoder, and bodies are never compressed. `sensitive_even_on_exact_matches` |
| Content-Length against DATA | Covered | `content_length_checked_at_each_possible_end` |
| Extended CONNECT for tunnels ([CVE-2026-73548](https://github.com/envoyproxy/envoy/security/advisories/GHSA-3vhp-c83q-jqc2)) | Not applicable | `:protocol` is refused and CONNECT gets 501 |
| Decoded heads held by stalled streams ([CVE-2026-54340](https://github.com/h2o/h2o/security/advisories/GHSA-qcrr-wrhc-pgq9), [CVE-2026-49975](https://httpd.apache.org/security/vulnerabilities_24.html)) | Bounded | Charged until the stream's endpoint is gone, at most 300 s after it opened unless the handler keeps it. The open heads of one connection stop at 1 MiB beyond 32 KiB a stream. D3, D15 |
| Input after a fatal error ([CVE-2026-27135](https://github.com/nghttp2/nghttp2/security/advisories/GHSA-6933-cjhr-5qg6)) | Open | D7 |
| Connect, let a handler answer, leave while it still works | Open | If every reply was flushed, the handlers may finish for `ServeConfig::cleanup` (5 s) after the socket is closed. The seat, the charges and the handler count stay taken until then. So with N seats (`max_connections`), a peer that connects and leaves can keep each busy for `cleanup` without an open socket. Handlers that return soon after their reply leave no such gap. A shorter `cleanup` narrows it. `peer_close_after_terminal_write_preserves_only_flushed_reply` |
| Slow preface, partial frame, idle connection | Open | The machine sees complete frames only. D8 |

## TLS

ritsu-tls uses rustls. Tests are in [its test directory](../crates/ritsu-tls/tests).

| Attack | Verdict | Evidence |
| --- | --- | --- |
| Truncation without close_notify | Covered | `eof_without_close_notify_is_an_error_after_the_plaintext`, `a_truncated_connection_is_not_a_clean_end` |
| Renegotiation, KeyUpdate and alert floods ([CVE-2026-32283](https://pkg.go.dev/vuln/GO-2026-4870)) | Covered | rustls 0.23.49 accepts 1, 32 without data between them, and 4, read in its source. Its count of key updates does not hold against empty records, see below. `key_updates_between_empty_records_are_limited` |
| Replay of early data | Not applicable | `early_data_configurations_are_refused` |
| Wrong name, unknown authority | Covered | `a_wrong_host_name_is_refused`, `an_unknown_authority_is_refused`, `the_host_of_the_origin_is_verified` |
| Silent or oversized handshakes | Covered | 10 s with `serve_with`. A program that calls `accept` itself needs a timeout. `a_silent_client_loses_its_connection_after_the_handshake_timeout`, `an_oversized_client_hello_is_answered_with_an_alert`. **New core:** both passed in the public replay |
| Resumption that skips client authentication ([CVE-2025-68121](https://pkg.go.dev/vuln/GO-2026-4337)) | Covered | Each configuration from a helper has its own store, read in rustls. Two that share one are the caller's duty, see the [README](../crates/ritsu-tls/README.md#configuration). No test |
| Compressed certificates, encrypted ClientHello ([RUSTSEC-2026-0348](https://rustsec.org/advisories/RUSTSEC-2026-0348.html), [RUSTSEC-2026-0347](https://rustsec.org/advisories/RUSTSEC-2026-0347.html)) | Not applicable | Ritsu does not enable these features |
| Another protocol on the same certificate ([RFC 9325 section 3.8](https://www.rfc-editor.org/rfc/rfc9325#section-3.8)) | Open | With ALPN on both sides a mismatch fails, `a_missing_protocol_in_common_fails_with_an_alert`. `server_config` sets none |

Revocation is not checked by the helper functions of ritsu-tls.

rustls bounds consecutive TLS 1.3 key updates and consecutive empty records, 32 each,
but either kind restarts the count of the other, so it does not stop a peer that
alternates them. Its maintainer does not consider this a vulnerability. The
[record allowance of ritsu-tls](../crates/ritsu-tls/README.md#guarantees) holds
independently of both counts: it charges each key update, only application data pays
it back, and such a stream fails with `InvalidData` after about 2,900 key updates. The
empty records themselves cost nothing there, so their number is bounded only through
the key updates between them. A direction that sends neither data nor empty records
still ends after 33 rekeys by the peer.

## Loops that peer input keeps busy

Checked on 2027-01-02, after pings had kept a WebSocket flush from returning. The sweep
looked for loops in ritsu-ws, ritsu-http, ritsu-http-proto, ritsu-tls and ritsu-compat in
which input of the peer makes output or work that keeps the loop running, and for timers
that input restarts. **It found no further loop that needs a new bound.** "Read" means
that only the code was read.

| Place | What bounds it | Tested or proved | Verdict |
| --- | --- | --- | --- |
| WebSocket flush, undivided and split | Two flushed chunks per call | `pings_do_not_keep_a_send_that_was_blocked_from_returning` and its split counterpart in [liveness.rs](../crates/ritsu-ws/tests/liveness.rs); [split loop proved to end](websocket-proof.md#flush-loops-end) | Bounded |
| WebSocket pump inside a receive, and the finish before a close ends | Only its own task reads, so nothing is queued meanwhile. The close limit also applies | [Loop proved to end](websocket-proof.md#flush-loops-end) | Bounded |
| Split receiver: flush whatever is left, while it waits for input | Each flush is bounded, input is polled first, a checkpoint per round | Same tests | Bounded |
| WebSocket receive, and reading ahead in a blocked send | A turn of 16 KiB, then yield. One read per reading ahead. Limits of close, idle and message | Turn proved per step, [session links](websocket-proof.md#session-links) | Bounded per turn |
| WebSocket message limit under a flood of empty fragments | The limit is elapsed time since the first fragment, checked after each read has been decoded, with one more read. With 100 ms of limit and 10 ms per read the message ends by the thirteenth read | `input_that_is_always_ready_does_not_extend_the_time_of_a_message` | Bounded: the limit plus two reads of `read_buffer` |
| WebSocket handshakes | 16 KiB and 10 s | `handshakes_are_bounded` | Bounded |
| HTTP/1.1 server: head, body, drain of a refused body, discard before close | One deadline around each whole wait; 64 KiB for a drain; each read spends budget. One empty line per head does not count as a head | `ready_fragments_do_not_extend_head_or_drain_deadlines`, `an_empty_line_after_a_request_leaves_the_connection_idle` | Bounded |
| HTTP/1.1 client after the request is sent | One deadline per head or body piece; at most 16 interim responses | `ready_framing_cannot_outlive_the_response_deadline` | Bounded |
| HTTP/1.1 client while the request is still being sent | Until the response head is complete, only output that the stream takes restarts `write_stall_timeout`, so a server that reads nothing is cut after it, however it sends the head. After the limit, input gets one more look. Each call that reads the body starts the limit anew | `a_trickled_head_does_not_extend_a_stalled_upload`, `an_early_response_in_parts_beats_the_write_limit`, `response_body_keeps_a_slow_full_duplex_exchange_alive` | Bounded |
| HTTP/2 driver turn | 32 frames, 2 field blocks, 32 outputs and 96 KiB; then yield | Read | Bounded per turn |
| HTTP/2 PING, SETTINGS and reset answers | Rate budgets and at most 128 waiting answers | `resets_ack_and_control_budgets`, `charged_events_share_their_wire_buckets` | Bounded |
| HTTP/2 WINDOW_UPDATE, GOAWAY, refused bodies | Small-frame budget, progress limits, one GOAWAY per state, discard budgets | `discarded_frames_have_a_budget`, `stalled_stream_sibling_connection_and_socket` | Bounded |
| HTTP/2 end of a connection: discard input | A yield per read, under the drain timeout | `a_peer_that_never_closes_is_left_after_the_drain_timeout` | Bounded |
| TLS: sending records until none is queued | rustls 0.23.49 holds a KeyUpdate reply until the application writes, refuses one renegotiation with a warning and then fails. So input alone cannot refill the queue for ever | Read in rustls; the drain is proved, the outer loop only for partial correctness | Bounded by trusted rustls |
| TLS reading, key updates, tickets, empty records | A turn of 16 KiB units, then yield; records without data end in an error; empty records only yield | `key_updates_between_empty_records_are_limited` and the meter tests | Bounded per turn |
| TLS handshake and `ClientHello` | rustls limits; the helpers allow 10 s | `a_silent_client_loses_its_connection_after_the_handshake_timeout` | Bounded |
| Accept loop and client pool | Seats, idle connections, redirect and acquire limits | Read | Bounded |
| ritsu-compat | No loop over input. An interrupted poll wakes its task and returns | Read | Bounded per poll |

HTTP/2 has no proof of a whole turn, and neither does a WebSocket receive. Proofs of
loops that end assume that every write and flush returns.

## Dependencies

| Locked | Newest fix that it needs | Advisories |
| --- | --- | --- |
| hyper 1.13.1 | 0.14.12 | RUSTSEC-2021-0078, 0079, 2022-0022 and older |
| h2 0.4.21 | 0.4.16 | RUSTSEC-2023-0034, 2024-0003, 2024-0332, 2026-0258 |
| http 1.6.0 | 0.1.20 | RUSTSEC-2019-0033, 0034 |
| rustls 0.23.49 | 0.23.46 | RUSTSEC-2024-0336, 0399, 2026-0285, 0346 to 0349 |
| rustls-webpki 0.103.17 | 0.103.16 | RUSTSEC-2023-0053, 2026-0049, 0098, 0099, 0104, 0382 |
| ring 0.17.14 | 0.17.12 | RUSTSEC-2025-0009 |
| aws-lc-sys 0.48.0 | 0.39.0 | RUSTSEC-2026-0044 to 0048 |
| bytes 1.12.2 | 1.11.1 | RUSTSEC-2026-0007 |

httparse 1.10.1 and http-body 1.1.0 have no advisory. actix-http, tiny_http, tungstenite,
tokio-tungstenite, tokio-rustls and webpki are not in the lock file. Their advisories were
used as attacks to try. h2 has no RustSec entry for MadeYouReset. Version 0.4.21 stops after
1024 resets for errors of the peer, and hyper keeps that default.

## Consequences for HTTP/3

Advisories of QUIC libraries ([RUSTSEC-2026-0185](https://rustsec.org/advisories/RUSTSEC-2026-0185.html)
and 0338 to 0343, 0523, 0524) ask for these in a design:

- Charge the fixed cost of every fragment and datagram, also an empty one, and check the
  limit after every insertion
- Bound queues that drain only when the peer acknowledges, such as retired connection IDs
- Check the stream limit for every frame that can open a stream
- Bound the length of tokens and values that the peer chooses
- Bound streams that wait for QPACK, and compare Content-Length with DATA
- Verify the certificate for the origin, not for the alternative host

## Scope and limits

- This is a review of known attacks, not a search for new ones. Tests, proofs and reading are
  named separately. Nothing here is a measurement
- Read in full: the sources of the HTTP/1.1, HTTP/2, WebSocket and TLS crates. Of rustls, hyper
  and h2 only the limits named here
- The lists of Envoy (newest 100), h2o, Go and Apache were searched for protocol faults.
  Faults of filters, proxies, templates and memory management in C are left out
- Fingerprinting and the timing of handlers ([RFC 9113 sections 10.8 and 10.9](https://www.rfc-editor.org/rfc/rfc9113#section-10.8))
  were not examined
- hyper and rustls were not attacked. For them the versions and defaults were checked
- Chunk sizes may have leading zeros, up to 256 bytes per line. They cost bandwidth, and the
  body timeouts count decoded bytes only

The [design review](security-design.md) lists what a program has to do itself, and what to
settle before HTTP/2 and HTTP/3 are served.

Sources, all read on 2026-12-29:

```sh
git clone --depth 1 https://github.com/rustsec/advisory-db   # a55cc7fe
curl https://kb.cert.org/vuls/api/421644/    # also 767506 and 605641
curl https://vuln.go.dev/index/modules.json  # then /ID/<id>.json for net/http, x/net, crypto/tls
curl 'https://api.github.com/repos/<owner>/<repo>/security-advisories?per_page=100'
#   nghttp2/nghttp2 envoyproxy/envoy h2o/h2o hyperium/hyper hyperium/h2
#   rustls/rustls rustls/webpki seanmonstar/httparse
curl 'https://api.github.com/advisories?ecosystem=rust&affects=h2'
curl https://httpd.apache.org/security/vulnerabilities_24.html
curl https://www.rfc-editor.org/rfc/rfc9112.txt   # also 9113, 7541, 6455 and section 3 of 9325
```
