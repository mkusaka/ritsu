"""Check that changing a server boundary breaks the production proof."""
from wrong_rules import refuse

SERVER = [
    ("parse again on missing input", "Some(rest) => Next::Drain(rest)", "Some(rest) => Next::Reuse"),
    ("forgive excess drain", "None => Next::Close,", "None => Next::Reuse,"),
    ("ignore shutdown", "&& !shutdown && young && (streamed || remaining <= budget)\n}",
     "&& young && (streamed || remaining <= budget)\n}"),
    ("ignore age", "!shutdown && young && (streamed || remaining <= budget)\n}",
     "!shutdown && (streamed || remaining <= budget)\n}"),
    ("handle CONNECT", "if connect {\n", "if false {\n"),
    ("repeat continue", "*expect = false;", "*expect = true;"),
    ("switch with unread input", "else if !done {", "else if false {"),
    ("start twice", 'return Err("the response has already started");', 'return Ok(Self::Chunked);'),
    ("send 304 data", "matches!(code, 204 | 304)", "matches!(code, 204)"),
    ("write a HEAD body", "if head {\n", "if false {\n"),
    ("forget a fixed debit", "*left = rest;", "*left = n;"),
    ("finish a short body", "Self::Fixed(1..) =>", "Self::Fixed(2..) =>"),
    ("omit terminal chunk", "Self::Chunked => Ok(true)", "Self::Chunked => Ok(false)"),
    ("reuse after interrupted write", "if gone || broken || unflushed", "if gone || unflushed"),
    ("reuse before flush", "if gone || broken || unflushed", "if gone || broken"),
    ("reuse after panic", "else if clean && keep {", "else if keep {"),
]

if __name__ == "__main__":
    refuse("crates/ritsu-http", "src/server_steps.rs", "proofs/server.rs", SERVER)
