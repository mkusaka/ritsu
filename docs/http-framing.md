# HTTP/1.1 framing verification

## Feasibility and trust boundary

The current Verus toolchain can check the byte decision used by the line
reader, equivalence across arbitrary input splits for that decision sequence,
bounded body consumption, checked numeric accumulation and the decision
between a declared length and transfer coding. These are pure transitions.
The proof will use the code executed by the protocol implementation. The
encoder can share a byte classifier with validated header values.

The parser also uses UTF-8 conversion, header iteration, tokenization,
mutable collection management and formatting from the standard library.
End-to-end equivalence of the entire client and server, including these
operations, is outside the initial proof. Exercise actual parser and encoder
paths with split-point, invalid input, sentinel suffix and round-trip tests.
A proof of a single line must not be reported as a proof of complete HTTP.
