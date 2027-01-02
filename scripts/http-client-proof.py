"""Check that the production exchange gate rejects premature reuse."""
from wrong_rules import REFUSED, ROOT, refuse

OBSERVATION = "ritsu-http/src/transport/observation.rs"
STEPS = "ritsu-http/src/client_steps.rs"
TRANSPORT = "ritsu-http/src/transport_steps.rs"
POLL = "verus-async/proofs/shared/poll.rs"
LOOK = "ritsu-http/proofs/support/look.rs"


def forwards_mark(text):
    # A Boolean handed to the checked classifier is not proof that fill saw the mark.
    probe = text.split("pub async fn probe(", 1)[1].split("    ///", 1)[0]
    cut = """let poll = coop::look(|| fill.as_mut().poll(&mut Context::from_waker(&waker)));
            seen = look(poll, woken.0.load(Ordering::Acquire), true);"""
    return probe.count(cut) == 1


def client(production, changes, *options):
    refuse("crates", production, "ritsu-http/proofs/client.rs", changes, *options,
           also=tuple(s for s in (OBSERVATION, STEPS, TRANSPORT, POLL, LOOK) if s != production))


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
    ("evict from the wrong end", "queue.pop_front().unwrap());\n        remaining", "queue.pop_back().unwrap());\n        remaining"),
    ("return the oldest entry", "queue.pop_back()", "queue.pop_front()"),
]

URL = [
    ("allow a space in the target", "if !bytes[i].is_ascii_graphic() {",
     "if !bytes[i].is_ascii_graphic() && bytes[i] != 32 {"),
    ("leave a parent segment on the stack", "if count == 2 {", "if count == 1 {"),
    ("lose a trailing slash", "if last {\n", "if false {\n"),
    ("discard an ordinary segment", "0 => kept.push(segment),", "0 => (),"),
]

def pool_boundaries():
    for routine, reason, old, new in [
        ("reserve", "leave the increment to the caller after unlock", "counter.increment();", ""),
        ("reserve", "reserve at the limit", "counter.read() < limit", "counter.read() <= limit"),
        ("reserve", "lose the victim's place", "Reservation::Transfer(item)", "Reservation::Wait"),
        ("reserve", "open while every place is closing or used", "Reservation::Wait\n    }", "Reservation::Fresh\n    }"),
        ("evict", "detach the newest entry", "queue.pop_front()", "queue.pop_back()"),
        ("release", "forget a release", "counter.decrement();", ""),
        ("keep_account", "remove the last borrower's account", "owners > 1\n}", "owners > 2\n}"),
        ("rebind", "refund the replacement instead of the victim", "std::mem::swap(origin, &mut place);", ""),
        ("rebind", "lose the displaced origin charge", "Some(place)\n        }", "None\n        }"),
        ("complete", "skip the total reservation", "reserve(total, limit, victim)", "Reservation::<T>::Fresh"),
        ("complete", "take a second place for a local victim", "return Opening::Same(t)", "place()"),
        ("complete", "open instead of refunding the origin", "Opening::Refund(guard)", "Opening::New(guard)"),
        ("complete", "discard the global victim", "Opening::Replace(t, guard)", "Opening::New(guard)"),
    ]:
        refuse("crates/ritsu-http", "src/capacity_steps.rs", "proofs/open_bound.rs",
               [(reason, old, new)], "--verify-only-module", "steps", "--verify-function", routine,
               also=("src/idle_steps.rs",))
    for root, routine, reason, old, new in [
        ("idle", "take_reusable", "return a dirty connection", "if reusable(&item) {", "if !reusable(&item) {"),
        ("idle", "cache_enabled", "cache despite a disabled limit", "local != 0 && total != 0", "local != 0 || total != 0"),
        ("idle", "full", "miss a full pool", "count >= limit\n}", "count > limit\n}"),
        ("idle", "elapsed", "lend at the timeout", "age >= timeout\n}", "age > timeout\n}"),
        ("idle", "insert", "reverse age order on return", "queue.push_back(item);", "queue.push_front(item);"),
        ("url", "host_end", "split inside IPv6", "raw[i - 1] == b']'", "false"),
        ("url", "explicit_port", "discard a decimal place", "n * 10 +", "n * 9 +"),
        ("pool", "retry_body", "retain unused retry credit", "let body = prepared.take();",
         "if !unanswered { return None; } let body = prepared.take();"),
    ]:
        refuse("crates/ritsu-http", f"src/{root}_steps.rs", f"proofs/{root}.rs",
               [(reason, old, new)], "--verify-only-module", "steps", "--verify-function", routine)


def cancelled_acquire():
    root = "ritsu-http/proofs/pool_delivery.rs"
    sources = (
        "ritsu-http/src/capacity_steps.rs", "ritsu-http/src/idle_steps.rs",
        "verus-memory/proofs/support/std_specs.rs",
        "ritsu-core-proto/proofs/support/requests.rs", "ritsu-core-proto/src/task/requests.rs",
        *(f"ritsu/proofs/{name}.rs" for name in ("semaphore_history", "credit", "grant", "wait_queue",
                                               "specs/tickets", "specs/credits")),
        *(f"ritsu/src/{name}.rs" for name in ("permit_steps", "sync/grant_request",
                                            "primitives/credit_steps", "primitives/grant_steps",
                                            "primitives/wait_steps", "primitives/reset_steps")),
    )
    # Change the two calls in the cut client, not the compiler's drop glue.
    refuse("crates", root, root, [
        ("leave the total ticket live", "if ticket.is_some() {\n        let (_, wake)",
         "if false {\n        let (_, wake)"),
        ("strand the origin permit", "let first = handoff(origin,&mut owned,origin_free,origin_next,origin_cap,\n"
         "        Ghost(origin_live),Ghost(origin_held),Ghost(origin_history),origin_log);",
         "let _: &mut Option<u128> = &mut owned; let first: Ghost<Option<(u128,Waker)>> = Ghost(None);"),
    ], "--verify-root", "--verify-function", "cancel_total", also=sources)


def redirects():
    root = "ritsu-http/proofs/redirects.rs"
    policy = "ritsu-http/src/origin_steps.rs"
    compact = "ritsu-http-proto/src/compact.rs"
    packed = "ritsu-http-proto/src/packed.rs"
    location = "ritsu-http/src/location.rs"
    follow = "ritsu-http/src/follow.rs"
    selection = "ritsu-http-proto/src/selection.rs"
    sources = (policy, compact, packed, location, follow, selection, "ritsu-http/src/url_steps.rs",
               "verus-memory/proofs/support/std_specs.rs")

    def reject(source, module, routine, *changes, expected=REFUSED):
        refuse("crates", source, root, changes, "--verify-only-module", module,
               "--verify-function", routine, also=tuple(s for s in sources if s != source), expected=expected)

    reject(location, "location", "scan", ("swallow the query into authority", "b == b'?'", "false"))
    reject(location, "location", "resolve",
           ("change the scheme of a network reference", "(base?.scheme, 2)", "(Scheme::Http, 2)"),
           ("ignore an absolute scheme", "raw[i] != b':'", "true"),
           ("change a relative port", "port: b.port", "port: 80"))
    reject(location, "location", "parse",
           ("discard a nondefault explicit port", "origins::port(scheme, explicit)", "origins::port(scheme, None)"),
           ("fold only the first host byte", "&raw[..k]", "&raw[..1]"))
    reject(follow, "follow", "Sent::parts", ("drop the permit Host", "url.origin.authority()", "String::new()"))
    reject(policy, "origins", "Origin::authority", ("lose the Host separator", "out.push(':');", "out.push('/');"))
    reject(policy, "origins", "push_port", ("drop the high digits", "if n >= 10 {", "if false {"),
           expected=("assertion failed",))
    reject(follow, "follow", "Sent::locate", ("compare the new key with itself", "origin.same_as(&url.origin)", "origin.same_as(&origin)"))
    reject(follow, "follow", "Pending::advance",
           ("bypass selection", "if origins::filter_needed(get, moved)", "if false"))
    reject(follow, "follow", "Pending::advance",
           ("hide a move from the text callback", "name.as_bytes(), get, moved", "name.as_bytes(), get, false"),
           expected=("unable to prove post-condition of closure",))
    reject(selection, "selection", "Headers::get",
           ("return the field name instead of its value", "return Some(value);", "return Some(other);"),
           ("skip the first matching field", "if matches_name(other, key)", "if false"))
    reject(follow, "follow", "Pending::advance",
           ("discard the permitted target", "Url { origin, target }", "Url { origin, target: String::new() }"))
    reject(selection, "selection", "Headers::retain", ("skip the packed pass", "self.keep(filter);", ""))
    for routine, reason, old, new in [
        ("omit_port", "omit a nondefault Host port", "value == port(scheme, None)", "true"),
        ("port", "default HTTPS to 80", "Scheme::Https => 443", "Scheme::Https => 80"),
        ("Origin::same_as", "ignore the port", "&& self.port == other.port\n", ""),
        ("Origin::same_as", "ignore the scheme", "matches!(other.scheme, Scheme::Https)",
         "matches!(self.scheme, Scheme::Https)"),
        ("fold", "stop folding uppercase letters", "if b.is_ascii_uppercase()", "if false"),
        ("matches", "compare the first byte only", "i += 1;", "i = a.len();"),
        ("is_preference", "allow Cookie in place of Accept", 'matches(n, "accept".', 'matches(n, "cookie".'),
        ("forward", "forward unknown fields on a move", "!moved || is_preference(name)", "true"),
        ("filter_needed", "skip filtering a move without GET", "moved || get", "get"),
    ]:
        reject(policy, "origins", routine, (reason, old, new))
    reject(compact, "compact", "compact",
        ("substitute a different text name", "Ok(name) => f(name)", 'Ok(name) => f("accept")'),
        ("discard accepted duplicates", "if retain {", "if retain && to == 0 {"),
        ("leave the discarded suffix for the next hop", "text.truncate(to);", "text.truncate(end);"),
    )


if __name__ == "__main__":
    for routine, changes in [
        ("start", [("discard a coalesced body", "head.extend_from_slice(&bytes);", ""),
                   ("queue an empty head", "Arc::new(head)", "Arc::new(Vec::new())")]),
        ("front", [("offer the last piece first", "queue[0].clone()", "queue[queue.len() - 1].clone()")]),
        ("offer", [("replay the accepted prefix", "&piece[sent..]", "piece")]),
        ("accept", [
            ("accept a zero write", "count == 0 || ", ""),
            ("forget a partial write", "*sent += count;", "*sent = count;"),
            ("remove the last piece first", "queue.pop_front();", "queue.pop_back();"),
        ]),
    ]:
        refuse("crates/ritsu-http", "src/upload_steps.rs", "proofs/upload_cursor.rs", changes,
               "--verify-only-module", "steps", "--verify-function", routine,
               expected=("postcondition not satisfied",))
    pool_boundaries()
    cancelled_acquire()
    redirects()
    client(OBSERVATION, [
        ("report ready input as pending", "Some(output)", "None"),
        ("wait again on pending", "Poll::Pending => None,\n", "Poll::Pending => return Poll::Pending,\n"),
    ], "--verify-only-module", "observation", "--verify-function", "once")
    client(TRANSPORT, [
        ("take an interruption for silence", "Poll::Pending if !fresh || woken => Look::Unknown", "Poll::Pending if !fresh => Look::Unknown"),
        ("take a poll without fresh evidence for silence", "Poll::Pending if !fresh || woken => Look::Unknown", "Poll::Pending if woken => Look::Unknown"),
        ("never find a connection idle", "Poll::Pending => Look::Empty(ConfirmedEmpty(()))", "Poll::Pending => Look::Unknown"),
    ], "--verify-only-module", "transport_steps", "--verify-function", "look")
    transport = (ROOT / "crates/ritsu-http/src/transport.rs").read_text()
    if not forwards_mark(transport):
        raise SystemExit("probe must classify the same poll it ran under coop::look")
    dropped = transport.replace(
        "coop::look(|| fill.as_mut().poll(&mut Context::from_waker(&waker)))",
        "fill.as_mut().poll(&mut Context::from_waker(&waker))",
    )
    if forwards_mark(dropped):
        raise SystemExit("the probe source check accepted a wrapper that drops the mark")
    print("Rejected by source check: a wrapper that drops the mark")
    evidence = "ritsu-http/proofs/idle_evidence.rs"
    refuse("crates", evidence, evidence, [
        ("claim that a wrapper preserved the missing mark", "look(read, woken, socket.marked)", "look(read, woken, true)"),
        ("take foreign Pending for fresh evidence", "(Poll::Pending, woken, false)", "(Poll::Pending, woken, true)"),
    ], also=[STEPS, TRANSPORT, POLL, LOOK, "ritsu-core-proto/proofs/support/source_attempt.rs",
             "ritsu-core-proto/src/source/attempt.rs"])
    client(POLL, [
        ("reuse on an unknown answer", "|| report == Outcome::Empty", "|| action == Use::Reuse || report == Outcome::Empty"),
    ], "--verify-only-module", "poll", "--verify-function", "safety")
    for routine, changes in [
        ("observe", [
            ("ignore return gate", "&& reusable && !stale", "&& !stale"),
            ("skip idle observation", "!stale(empty, read)", "true"),
        ]),
        ("Checked::is_idle", [("lend an unprobed connection", "        self.idle.is_some()", "        true")]),
        ("ready", [("begin without idle permit", "Phase::Answered => idle.is_some()", "Phase::Answered => true")]),
        ("failure", [("ignore bytes received", "(error, !received && closed)", "(error, closed)"),
                     ("ignore an earlier write failure", "Some(first) => first", "Some(first) => read")]),
        ("stale", [
            ("ignore buffered input after the probe", "!empty || !matches!(read, Look::Empty(_))", "!matches!(read, Look::Empty(_))"),
            ("admit data", "!matches!(read, Look::Empty(_))", "!matches!(read, Look::Empty(_) | Look::Done(Ok(1..)))"),
            ("admit EOF", "!matches!(read, Look::Empty(_))", "!matches!(read, Look::Empty(_) | Look::Done(Ok(0)))"),
            ("admit a read error", "!matches!(read, Look::Empty(_))", "!matches!(read, Look::Empty(_) | Look::Done(Err(_)))"),
            ("admit an interrupted look", "!matches!(read, Look::Empty(_))", "matches!(read, Look::Done(_))"),
            ("reject a pending read", "!matches!(read, Look::Empty(_))", "true"),
        ]),
    ]:
        client(STEPS, changes, "--verify-only-module", "steps", "--verify-function", routine)
    client(STEPS, WRONG)
    refuse("crates/ritsu-http", "src/pool_steps.rs", "proofs/pool.rs", POOL)
    refuse("crates/ritsu-http", "src/idle_steps.rs", "proofs/idle.rs", IDLE)
    refuse("crates/ritsu-http", "src/url_steps.rs", "proofs/url.rs", URL)
