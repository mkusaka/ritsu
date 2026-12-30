# ritsu-http-proto

Parse and encode HTTP/1.1 without an I/O runtime. This crate supplies the
wire types used by `ritsu-http` and `ritsu-ws`. For a client or server with
socket handling, timeouts and connection management, start with
[ritsu-http](https://github.com/mkusaka/ritsu/tree/main/crates/ritsu-http).

The `unstable-h2` and `unstable-h3` features are experimental, not complete
server implementations or part of the stable API.
