# ritsu-ws

WebSocket ([RFC 6455](https://www.rfc-editor.org/rfc/rfc6455)) for Ritsu byte
streams. The crate contains no unsafe code.

## Frames

`frame::Decoder` and `frame::Encoder` work without I/O. The decoder takes input
in arbitrary pieces, joins fragments, checks UTF-8 as it arrives and rejects a
violation at the first byte that proves it. Limits on frame and message size
apply when a header arrives. Memory grows with received payload, never with an
announced length.

No extension is supported, so compressed messages are rejected.

## Handshake

`handshake::ServerOptions::respond` takes the method, target and headers of a
request that another component has parsed. It returns the response headers or a
`Rejection` with its status and headers. It checks:

- the method, `Host`, `Upgrade`, `Connection`, version 13 and the key
- that the target is a path or a URI of the host in `Host`
- that the request has no body
- the origin. By default its host and port must equal the `Host` header, or it
  must be absent. `SameOrigin(Scheme::Https)` also requires the scheme.
  `OriginPolicy::Custom` allows other rules
- the `Host` header against `hosts`, if set. Set it to the names of the server to
  stop DNS rebinding, where a hostile name resolves to your address and the
  origin check alone passes. This matters most on loopback and private networks
- subprotocols, chosen in the order of the server

It accepts every path. To serve several endpoints or protect one, compare
`UpgradeRequest::path()` with the paths you know. `target()` can be a whole URI. See
[Paths](https://github.com/mkusaka/ritsu/blob/main/crates/ritsu-http/README.md#paths) for what stays as the client sent it.

**Changed:** `*`, `admin/x` and other targets without a leading slash used to be
upgraded, and so were URIs of another host. They now get 400.

**Changed:** `Upgrade::protocol` is a method. As a public field it could be filled with
line breaks, which `to_bytes` then sent.

`ClientRequest` builds the request with a fresh random key. The response goes
through the parser of `ritsu-http`, limited to 16 KiB and 100 headers. Redirects and
authentication are up to the caller, who sees the status code.

Debug output of requests, handshakes and connections hides the query, subprotocols, since
browser clients put tokens there, and the values of `Authorization`,
`Proxy-Authorization`, `Cookie`, `Set-Cookie` and headers passed to
`ClientRequest::mark_sensitive`. A request that `ritsu-http` has parsed still shows its
`Sec-WebSocket-Protocol`, so do not log that header.

Three small dependencies serve the handshake and masking: `sha1`, `base64` and
`getrandom`.

## Connection

```rust
use ritsu::io::TcpListener;
use ritsu_ws::{accept, handshake::ServerOptions, Config};

async fn serve_one(listener: &TcpListener) -> Result<(), Box<dyn std::error::Error>> {
    let (stream, _) = listener.accept().await?;
    let options = ServerOptions::default();
    let mut socket = accept(stream, &options, Config::default()).await?;
    while let Some(message) = socket.recv().await? {
        socket.send(&message).await?;
    }
    Ok(())
}
```

### Behind an HTTP server

With the `http` feature, a handler of `ritsu-http` becomes an endpoint in one call.
A refused request is answered, and its connection stays usable:

```rust
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_http::{Error, Exchange};
use ritsu_ws::{handshake::ServerOptions, http, Config};

async fn echo<S: AsyncRead + AsyncWrite>(exchange: Exchange<S>) -> Result<(), Error> {
    let options = ServerOptions::default();
    let Ok(mut socket) = http::accept(exchange, &options, Config::default()).await? else {
        return Ok(());
    };
    while let Some(message) = socket.recv().await? {
        socket.send(&message).await?;
    }
    Ok(())
}
```

A WebSocket keeps its connection's place in the server's
[`max_connections`](https://github.com/mkusaka/ritsu/blob/main/docs/fair-admission.md#a-limit-for-each-address)
(default 1,024) until it is closed, also after the handler handed it to another
task. A server with more open sockets than that has to raise the limit; it
reports `Event::ConnectionLimit` when it is full.

`http::connect` does the same for a `ClientConnection`. With any other HTTP
library, use `ServerOptions::respond`, and pass `WebSocket::new` the stream and the
bytes read beyond the request head.

The `http_server` example is complete. It also serves a page that connects, and
closes sockets when the server stops.

**Progress.** Keep receiving to answer pings, return close frames and send
keepalive pings. A blocked `send` can also process control frames while it
stores received messages for the next `recv`, up to `read_ahead` plus
one message. So two peers may each send one large message at the same time. If
both keep sending without ever calling `recv`, they can block each other. `send` and
`flush` return once what was queued at the call is flushed, so pings that keep
arriving do not hold them. To send and
receive at the same time, divide the connection. Any function that turns the
stream into a reader and a writer will do:

```rust
use ritsu::{future::try_join, io::TcpStream};
use ritsu_ws::{Error, WebSocket};

async fn exchange(socket: WebSocket<TcpStream>) -> Result<(), Error> {
    let (mut receiver, mut sender) = socket.into_tcp_split();
    let send = async { sender.send("one way").await };
    let receive = async {
        while let Some(message) = receiver.recv().await? {
            println!("{message:?}");
        }
        Ok(())
    };
    try_join(send, receive).await?;
    Ok(())
}
```

`receiver.reunite(sender, ..)` puts the connection together again. Dropping the
`Receiver` cuts it off, since only it notices the peer.

The same holds over TLS. A `ritsu_tls::TlsStream` also reads while its output is
blocked, and `TlsStream::into_split` divides it. While open, `recv` does not
wait for the peer to read. If it returns while output is blocked, the rest stays queued for the next
call, so end with `flush` or `close`.

**Cancellation.** Dropping `recv`, `send`, `flush` or `close` at any await point
loses, repeats and tears no frame. A dropped `send` has accepted its message
either as a whole or not at all. `accepted` tells which. `ready`, `queue` and
`flush` are the same steps with an explicit point of acceptance. The stream must
guarantee that a dropped pending read or write had no effect. Ritsu's sockets do.

**Bounds.** `Config` limits received frames and messages, 16 MiB each by
default, and unsent output. At most 16 replies to pings are stored. Newer ones
replace the oldest.

| Time limit | Default | Applies to |
| --- | --- | --- |
| `handshake_timeout` | 10 s | The whole opening handshake |
| `send_timeout` | 60 s | Output of which the peer takes no byte. Slow progress is fine |
| `idle_timeout` | 60 s | Silence of the peer. A pending receive schedules a ping after 20 s of silence |
| `message_timeout` | 5 min | A message that has begun and is still unfinished |
| `close_timeout` | 5 s | The closing handshake, including blocked output |
| `server_close_timeout` | 1 s | A client that waits for the server to close the stream |

`message_timeout` stops a peer that keeps up to 16 MiB of an unfinished message and
sends a byte now and then, or fragments without end. It is elapsed time on the
runtime clock from the arrival of the first byte or fragment of the message.
Neither progress nor pings between fragments extend it, and time in which the
application does not call `recv` counts too. It is checked when `recv`, or a
blocked `send` that reads ahead, needs more input, which also happens after each
read of a peer whose input is always ready. One more read is tried, so decoding
goes on for at most two reads of `read_buffer` after the limit. If a blocked
`send` detects expiry, it fails with `Error::Closed`. `recv` delivers any
complete messages already queued before reporting `Error::MessageTimeout`. At the
default, a message of 16 MiB needs about 56 KB/s. Raise the limit for larger
messages or slower peers, or lower `max_message`.

After `send_timeout` expires, the writer gets one last 10 ms retry window in case the
application resumed late. An interrupted write or flush does not restart either window.
A blocked `send` has no limit in total as long as the peer makes progress. Put
`ritsu::time::timeout` around `send` if that matters.

In a chat room, give each peer an independent writer. Bound both the number
of queued messages and the bytes per message. Disconnect a peer on a full
queue or a total send deadline rather than waiting in the broadcast loop.
The [two-peer test](tests/connection.rs) `chat_disconnects_only_the_stalled_reader`
sends one line per writer (128 bytes at most), drops the stalled socket after
100 ms and delivers the next line to the remaining reader. A timed-out send
may already have accepted the message; do not enqueue it again.

The end of the connection for any reason also ends a blocked `Sender`. An error
of `flush` means that a queued message was not handed over completely.

**Closing.** `close` sends a status, discards remaining messages and waits for
the peer. `recv` returns `None` once both sides have closed. It ends the
stream for writing before it reports any end, so TLS is not truncated. A stream that ends
earlier is reported as `Error::Eof`, since data may be missing.

## Examples

Start [echo_server](examples/echo_server.rs) and run [client](examples/client.rs)
in another terminal. It prints `hello` and closes. The third command starts a
separate [HTTP upgrade server](examples/http_server.rs). Run these commands in
the source workspace.

```sh
cargo run -p ritsu-ws --example echo_server -- 127.0.0.1:9001
cargo run -p ritsu-ws --example client -- 127.0.0.1:9001 hello
cargo run -p ritsu-ws --example http_server -- 8080
```

## Test coverage

- Frames: every split point of the corpus, malformed input and generated
  streams compared with a separate one-shot decoder. `PROPTEST_CASES` sets their
  number. `scripts/fuzz.sh` runs the same properties under libFuzzer.
- Heads: `ritsu-http-proto` reads and tests them. Here, generated requests check
  that none with a body, another version or a foreign target is upgraded.
- Connections: futures dropped after each small number of polls over one-byte
  streams, seeded random cancellation of divided connections, blocked peers,
  timeouts, 48 concurrent TCP connections and divided TCP and Unix sockets.
- Ends of the connection: every waiting call against blocked output, closes,
  violations, EOF, silence and dropped handles.
- TLS and `ritsu-http`: large messages in both directions, refusals, early frames
  and shutdown. The TLS tests are in `ritsu-tls`.

Not covered: sustained load and performance. Compression is not implemented.

### Autobahn

`bash scripts/autobahn.sh` runs the official
[test suite](https://github.com/crossbario/autobahn-testsuite) in Docker against
the echo server and the `autobahn_client` example. It fails unless every case
ends as OK or informational. [CI](https://github.com/mkusaka/ritsu/blob/main/docs/ci.md)
runs it on Linux when this crate changes and keeps the reports. The compression groups 12 and 13 are
excluded. Reports go to `target/autobahn`.

Result on Linux with commit `c34c4d11`, 2026-12-28: 301 cases as a server and the same
301 as a client. In both, 298 end as OK and 3 as informational. None fails.
