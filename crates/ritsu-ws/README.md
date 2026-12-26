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
