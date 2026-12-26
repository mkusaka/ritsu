# ritsu-http

HTTP/1.1 over Ritsu byte streams. Experimental, like the rest of Ritsu.

The `proto` module is a pure incremental parser and encoder. It has no
dependency on a runtime and can be used alone.

## Strictness

The parser rejects anything that two implementations could frame differently:

- Bare CR or LF, whitespace before a colon, folded header lines
- Differing Content-Length values, or any value that is not a plain decimal
  number below 2^64. Identical repeated values collapse
- Content-Length together with Transfer-Encoding, in both directions
- Any Transfer-Encoding other than a single `chunked`, or one on HTTP/1.0
- Missing, repeated or malformed Host, or one that contradicts an absolute URI
- Whitespace around chunk sizes, malformed or oversized chunk extensions,
  and trailers that affect framing, routing or authentication

One empty line before a request is skipped. A status line may omit the space
before an empty reason. Every line, count and total has a limit in `Limits`.

The encoder accepts only validated names, values, methods and targets. The
library alone writes the connection and framing fields.

## Dependencies

Only `ritsu`. The types of the `http` crate were considered. They would need
conversions around the limits and the managed fields here, so an adapter can
be added when a client needs one.
