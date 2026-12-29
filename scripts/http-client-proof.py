"""Check that the production exchange gate rejects premature reuse."""
from wrong_rules import refuse

WRONG = [
    ("stay fresh after starting a request", "=> Phase::Waiting,", "=> Phase::Fresh,"),
    ("accept a nonpersistent head", "Event::Head(true)) =>", "Event::Head(_)) =>"),
    ("reopen on failure", "_ => Phase::Closed,", "_ => Phase::Answered,"),
    ("reuse before the final head", "matches!(phase, Phase::Fresh | Phase::Answered)",
     "!matches!(phase, Phase::Closed)"),
    ("ignore an unfinished upload", "&& sent &&", "&&"),
    ("ignore pending flush", "&& !unflushed &&", "&&"),
    ("ignore unfinished framing", "&& done &&", "&&"),
    ("ignore stray bytes", "&& empty\n}", "\n}"),
]

POOL = [
    ("allow a downgrade", "if downgrade {", "if false {"),
    ("forward a body across origins", "if !moved || empty =>", "if true =>"),
    ("keep a POST on 302", "301 | 302 => post,", "301 | 302 => false,"),
    ("follow an unknown status", "_ => return Redirect::Stop,", "_ => false,"),
    ("retry a nonidempotent method", "if idempotent {\n", "if true {\n"),
    ("retry after a response", "if unanswered {\n", "if true {\n"),
]

IDLE = [
    ("keep an expired entry", "if !expired(&queue[0])", "if expired(&queue[0])"),
    ("evict from the wrong end", "queue.pop_front().unwrap()", "queue.pop_back().unwrap()"),
    ("return the oldest entry", "queue.pop_back()", "queue.pop_front()"),
]

URL = [
    ("allow a space in the target", "if !bytes[i].is_ascii_graphic() {",
     "if !bytes[i].is_ascii_graphic() && bytes[i] != 32 {"),
    ("leave a parent segment on the stack", "if count == 2 {", "if count == 1 {"),
    ("lose a trailing slash", "if last {\n", "if false {\n"),
    ("discard an ordinary segment", "0 => kept.push(segment),", "0 => (),"),
]

if __name__ == "__main__":
    refuse("crates/ritsu-http", "src/client_steps.rs", "proofs/client.rs", WRONG)
    refuse("crates/ritsu-http", "src/pool_steps.rs", "proofs/pool.rs", POOL)
    refuse("crates/ritsu-http", "src/idle_steps.rs", "proofs/idle.rs", IDLE)
    refuse("crates/ritsu-http", "src/url_steps.rs", "proofs/url.rs", URL)
