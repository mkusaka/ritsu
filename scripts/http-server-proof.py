"""Check that changing a server boundary breaks the production proof."""
from proof_inputs import reached
from wrong_rules import ROOT, refuse

SERVER = [
    ("lose the returned connection", "*self = value;", "*self = Self::Taken;"),
    ("report a transfer twice", "Self::Lent\n        };\n        std::mem::swap", "Self::Taken\n        };\n        std::mem::swap"),
    ("leave a collector without a signal", "Self::Waiting\n        } else", "Self::Lent\n        } else"),
    ("notify a collector that never waited", "*self = value;\n        wake", "*self = value;\n        true"),
    ("reset rate credit on overflow", "before.saturating_add(added)", "before.wrapping_add(added)"),
    ("ignore announced length", "&& remaining <= max - *received,", ","),
    ("forgive a body counter overflow", "&& added <= max - before &&", "&& *received <= max &&"),
    ("parse again on missing input", "Some(rest) => Next::Drain(rest)", "Some(rest) => Next::Reuse"),
    ("forgive excess drain", "None => Next::Close,", "None => Next::Reuse,"),
    ("ignore shutdown during the response", "    done && !shutdown\n}", "    done\n}"),
    ("ignore shutdown", "&& !shutdown && young && (streamed || remaining <= budget)\n}",
     "&& young && (streamed || remaining <= budget)\n}"),
    ("ignore age", "!shutdown && young && (streamed || remaining <= budget)\n}",
     "!shutdown && (streamed || remaining <= budget)\n}"),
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

TRANSPORT = [
    ("ignore interim flush failure", "if !success {", "if false {"),
    ("leave a pending send reusable", "*broken = true;\n    allowed", "*broken = false;\n    allowed"),
    ("rearm a broken transport", "let allowed = !*broken;", "let allowed = true;"),
    ("double count the head", "count - first\n}", "count\n}"),
    ("keep the sent head", "out.clear();", "*sent = 0;"),
    ("skip pipelined bytes", "*start += count;", "*start = len;"),
    ("retain the old input", "input.clear();", "*start = 0;"),
    ("raise the fill bound", "8 * 1024", "9 * 1024"),
]

INPUT = [
    ("repeat a delivered piece", "*start += used;\n    Ok(result)", "*start += 0;\n    Ok(result)"),
    ("count trailer input as End", "BodyEvent::NeedInput => Some(0)", "BodyEvent::NeedInput => None"),
    ("discard a pipelined suffix", "*start += used;\n        #[cfg", "*start = input.len();\n        #[cfg"),
    ("omit the drain debit", "Next::Drain(rest) => *left = rest", "Next::Drain(rest) => *left = 0"),
]

if __name__ == "__main__":
    server = "ritsu-http/proofs/http_server.rs"
    sources = {"steps": "ritsu-http/src/server_steps.rs", "transport_steps": "ritsu-http/src/transport_steps.rs",
               "wait": "ritsu-http/src/server_wait.rs"}
    hold = "ritsu-http/proofs/support/hold.rs"
    shared = [hold, "ritsu-http/proofs/support/look.rs", "verus-async/proofs/shared/poll.rs"]
    for module, routine, changes in [
        ("wait", "limit", [
            ("scan before input", "Wait::Idle => config.idle_timeout,", "Wait::Idle => config.header_timeout,"),
            ("idle during a scan", "Wait::Head => config.header_timeout,", "Wait::Head => config.idle_timeout,"),
            ("use body limit for output", "Wait::Write => config.write_timeout,", "Wait::Write => config.body_timeout,"),
            ("use body limit for the end", "Wait::Close => config.write_timeout,", "Wait::Close => config.body_timeout,"),
            ("restart idle during drain", "Wait::Drain => config.drain_timeout,", "Wait::Drain => config.idle_timeout,"),
            ("restart idle close", "config.drain_timeout.saturating_sub(elapsed)", "config.drain_timeout"),
            ("restart accumulated wait", ".saturating_sub(waited)", ".saturating_sub(0)"),
            ("ignore total limit", ".body_total_timeout\n            .min(rate)", ".body_timeout\n            .min(rate)"),
            ("ignore rate allowance", ".min(rate)", ""),
            ("ignore piece limit", ".min(config.body_timeout)", ""),
        ]),
        ("wait", "scan", [("wait for a request during a scan", "limit(Wait::Head, config)", "limit(Wait::Idle, config)")]),
        ("wait", "arrival", [("scan at EOF", "Some(Ok(1..))", "Some(Ok(0..))"),
                             ("skip the shutdown probe", "None => Arrival::Probe", "None => Arrival::Close")]),
        ("wait", "charge", [("lose prior waits", "*total = total.saturating_add(elapsed);", "*total = elapsed;")]),
        ("wait", "refill", [
            ("keep scanning after a skipped line", "    head.is_none() && partial\n", "    head.is_none()\n"),
            ("stop scanning a partial head", "    head.is_none() && partial\n", "    false\n"),
        ]),
        ("wait", "scanned", [
            ("discard a parsed head", "Ok(Scanned::Parsed(head, Parsed(())))", "Ok(Scanned::Idle(Head(())))"),
            ("expire a skipped line", "Ok(Ok(None)) => Ok(Scanned::Idle(Head(())))", "Ok(Ok(None)) => Err(expired)"),
            ("treat head expiry as idle", "Err(_) => Err(expired),", "Err(_) => Ok(Scanned::Idle(Head(()))),"),
        ]),
        ("wait", "ending", [
            ("attempt a second final", "if matches!(sending, steps::Sending::NotStarted)", "if true"),
            ("finish after failure", "else if clean.is_some()", "else if true"),
            ("keep fallback persistent", "*keep = false;", "*keep = true;"),
        ]),
        ("wait", "drained", [("report End on expiry", "Err(_) => Ok(false),", "Err(_) => Ok(true),"),
                             ("report End on drain error", "Ok(done) => done,", "Ok(done) => Ok(true),")]),
        ("wait", "discard_after_close", [("linger on close-delimited output", "(unread && !until_close)\n}", "unread\n}")]),
        ("wait", "paced", [("restore blocked credit", "limit.min(t.saturating_sub(blocked))", "limit.min(t)"),
                           ("ignore write cap", "limit.min(t.saturating_sub(blocked))", "t.saturating_sub(blocked)")]),
        ("wait", "dispatch", [("handle CONNECT", "if connect {\n", "if false {\n"),
                              ("admit unsupported expectation", "else if unknown {", "else if false {")]),
        ("wait", "settle", [("lose a returned core", "Some((returned?, Returned(())))", "None")]),
        ("wait", "complete", [("settle a failed handler as clean", "Some(error) => Err(error)",
                              "Some(error) => Ok(Clean(()))")]),
        ("wait", "conclude", [
            ("drain without a final", "match sending.conclude", "match steps::Sending::Complete.conclude"),
            ("drain a failed exchange", "unflushed, clean.is_some(), keep", "unflushed, true, keep"),
        ]),
        ("wait", "resume", [("return before body end", "steps::reuse(done, shutdown)", "steps::reuse(true, shutdown)"),
                            ("reopen at shutdown", "steps::reuse(done, shutdown)", "steps::reuse(done, false)")]),
        ("steps", "failure", [("treat panic as clean", "None => Some(panicked),\n    }", "None => None,\n    }")]),
        ("steps", "reject", [("keep a timed out request", "*keep = false;", "*keep = true;"),
                             ("lose rejection status", "*failure = Some(status);", "*failure = None;")]),
        ("transport_steps", "end_send", [("release on failed resume", "result?;", "let _ = result;")]),
        ("transport_steps", "look", [
            ("close on an interrupted look", "Poll::Pending if !fresh || woken => Look::Unknown", "Poll::Pending if !fresh => Look::Unknown"),
        ]),
        ("transport_steps", "buffered", [("replay old input", "&input[start..]", "&input[..]")]),
    ]:
        refuse("crates", sources[module], server, changes,
               "--verify-only-module", module, "--verify-function", routine,
               also=shared + [path for name, path in sources.items() if name != module])
    refuse("crates", sources["steps"], server, SERVER,
           also=[*shared, sources["transport_steps"], sources["wait"]])
    refuse("crates", sources["transport_steps"], server, TRANSPORT,
           also=[*shared, sources["steps"], sources["wait"]])
    # The whole connection. The last is a claim about B, one tick too small.
    refuse("crates", hold, server, [
        ("restart the write limit at each byte", "n.sent = super::steps::credit(n.sent, k);",
         "n.sent = super::steps::credit(n.sent, k); n.blocked = 0;"),
        ("take another request at any age", "n.age < c.max_connection_age, streamed", "true, streamed"),
        ("skip empty lines without end", "Event::Blank if !n.blank =>", "Event::Blank =>"),
        ("drain again after the limit", "Event::Bad | Event::End | Event::Lost | Event::Expired => (n.at, n.spent) = wait_for(Wait::Close)",
         "Event::Bad | Event::End | Event::Lost | Event::Expired => (n.at, n.spent) = wait_for(Wait::Drain)"),
        ("claim a smaller bound", "(c.max_connection_age - 1 + 2", "(c.max_connection_age - 2 + 2"),
    ], "--verify-only-module", "hold", also=[p for p in [*shared, *sources.values()] if p != hold])
    root = "ritsu-http-proto/proofs/framing.rs"
    crates = ROOT / "crates"
    files = reached([crates / root], {})
    refuse("crates", "ritsu-http/src/server_input.rs", root, INPUT,
           "--verify-module", "server_input", also=[p.relative_to(crates) for p in files])
    for module, wrong in [
        ("body", [("start at the trailers", "state: Chunk::Size,", "state: Chunk::Trailers,"),
                  ("forget fixed framing", "=> Kind::Length(length),", "=> Kind::Length(0),")]),
        ("scan", [("charge a phantom head byte", "total: 0,", "total: 1,")]),
    ]:
        refuse("crates", f"ritsu-http-proto/src/{module}.rs", root, wrong,
               "--verify-module", module, also=[p.relative_to(crates) for p in files])
