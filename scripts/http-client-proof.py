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

if __name__ == "__main__":
    refuse("crates/ritsu-http", "src/client_steps.rs", "proofs/client.rs", WRONG)
    refuse("crates/ritsu-http", "src/pool_steps.rs", "proofs/pool.rs", POOL)
