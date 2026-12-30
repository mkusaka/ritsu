# ritsu-http-proto

Parse and encode HTTP/1.1 without an I/O runtime. This crate supplies the
wire types used by `ritsu-http` and `ritsu-ws`. For a client or server with
socket handling, timeouts and connection management, start with
[ritsu-http](https://github.com/mkusaka/ritsu/tree/main/crates/ritsu-http).

Pass each byte once. Keep the unused suffix for the body or next request.

```rust
use ritsu_http_proto::RequestParser;

let mut parser = RequestParser::new(Default::default());
let input = b"GET /items?q=1 HTTP/1.1\r\nHost: localhost\r\n\r\nnext";
let (used, head) = parser.parse(input).unwrap();
assert_eq!(head.unwrap().path(), "/items");
assert_eq!(&input[used..], b"next");
```

The `unstable-h2` and `unstable-h3` features are experimental, not complete
server implementations or part of the stable API.
