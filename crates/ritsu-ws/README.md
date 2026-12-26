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
- that the request has no body
- the origin. By default it must equal the `Host` header or be absent. Use
  `OriginPolicy::Custom` for other rules
- subprotocols, chosen in the order of the server

`ClientRequest` builds the request with a fresh random key. The response goes
through a strict parser limited to 16 KiB and 100 headers. Redirects and
authentication are up to the caller, who sees the status code.

Three small dependencies serve the handshake and masking: `sha1`, `base64` and
`getrandom`.
