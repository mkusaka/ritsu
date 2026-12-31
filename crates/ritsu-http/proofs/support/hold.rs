//! The longest time that a peer can hold an HTTP/1 connection after its setup. The limits
//! and the next wait come from production. [Load] and [World] are trusted: a clock, the operating
//! system, an async adapter that charges every wait, and a scheduler that runs the task
//! when a limit ends. The handler works for a limited time in each exchange.
use super::{
    steps::{eligible, Next, Sending},
    wait::{self, Wait},
    Duration, ServerConfig,
};
use vstd::prelude::*;

verus! {

enum At { Peer(Wait), Handler, Gone }

struct Conn {
    at: At,
    /// In this wait.
    spent: Duration,
    /// An empty line was skipped.
    blank: bool,
    begun: bool, returned: bool, keep: bool, dead: bool,
    age: Duration,
    waited: Duration, worked: Duration, blocked: Duration,
    received: u64, sent: u64,
}

// What the peer, the clock and the handler can do. Each is defined in each phase.
#[derive(Clone, Copy)]
enum Event {
    Input(u64), Done, Blank, Bad, End, Lost, Expired, Interrupted,
    Read, Begin { streamed: bool, shutdown: bool, remaining: u64 }, Send, Return { clean: bool },
}

trait Load {
    // The largest request body, the bytes written from one request to the next, the time
    // of the handler, and what the smallest rates allow for a count of bytes.
    spec fn body(&self) -> u64;
    spec fn reply(&self) -> u64;
    spec fn work(&self) -> nat;
    spec fn upload(&self, n: u64) -> Duration;
    spec fn download(&self, n: u64) -> Duration;
    proof fn ordered(&self, a: u64, b: u64)
        requires a <= b,
        ensures self.upload(a) <= self.upload(b), self.download(a) <= self.download(b);
    fn uploaded(&self, n: u64) -> (out: Duration) ensures out == self.upload(n);
    fn downloaded(&self, n: u64) -> (out: Duration) ensures out == self.download(n);
}
trait World: Load {
    fn next(&self, c: &ServerConfig, s: &Conn) -> (out: (Event, Duration))
        requires fits(c, self, s),
        ensures allowed(c, self, s, out.0, out.1 as nat);
}

spec fn least(a: nat, b: nat) -> nat { if a < b { a } else { b } }
spec fn bodies<W: Load + ?Sized>(c: &ServerConfig, w: &W) -> nat {
    least(c.body_total_timeout as nat, w.upload(w.body()) as nat)
}
spec fn exchange<W: Load + ?Sized>(c: &ServerConfig, w: &W) -> nat {
    bodies(c, w) + w.work() + w.download(w.reply()) as nat
}
spec fn ending(c: &ServerConfig) -> nat { (c.write_timeout + c.drain_timeout) as nat }
spec fn head(c: &ServerConfig, blank: bool) -> nat {
    (c.header_timeout + if blank { 0 } else { c.idle_timeout + c.header_timeout }) as nat
}
// A whole last exchange, from an idle connection on.
spec fn fresh<W: Load + ?Sized>(c: &ServerConfig, w: &W) -> nat {
    c.idle_timeout as nat + head(c, false) + exchange(c, w) + ending(c)
}
// From a response head written just before the greatest age.
spec fn closing<W: Load + ?Sized>(c: &ServerConfig, w: &W) -> nat {
    exchange(c, w) + c.drain_timeout as nat + fresh(c, w)
}
spec fn bound<W: Load + ?Sized>(c: &ServerConfig, w: &W) -> nat {
    let exchange = least(c.body_total_timeout as nat, w.upload(w.body()) as nat) + w.work()
        + w.download(w.reply()) as nat;
    (c.max_connection_age - 1 + 2 * (c.idle_timeout + c.header_timeout) + 2 * exchange
        + c.write_timeout + 2 * c.drain_timeout) as nat
}

// Every wait has its share here. A new one does not compile without it.
spec fn share(c: &ServerConfig, wait: Wait) -> nat {
    match wait {
        Wait::Idle => c.idle_timeout as nat,
        Wait::Head => c.header_timeout as nat,
        Wait::Body(rate, waited) => {
            let cap = least(c.body_total_timeout as nat, rate as nat);
            if waited >= cap { 0 } else { least((cap - waited) as nat, c.body_timeout as nat) }
        },
        Wait::Write => c.write_timeout as nat,
        Wait::Drain => c.drain_timeout as nat,
        Wait::Close => c.write_timeout as nat,
        Wait::Linger(Some(t)) => if t < c.drain_timeout { (c.drain_timeout - t) as nat } else { 0 },
        Wait::Linger(None) => 0,
    }
}
// Time until the limit of the present wait.
spec fn room<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn) -> nat {
    match s.at {
        At::Peer(wait) => {
            let rest = (share(c, wait) - s.spent) as nat;
            if wait is Write { least(rest, (w.download(s.sent) - s.blocked) as nat) } else { rest }
        },
        At::Handler => (w.work() - s.worked) as nat,
        At::Gone => 0,
    }
}
spec fn fits<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn) -> bool {
    &&& c.max_connection_age > 0
    &&& s.sent <= w.reply() && s.blocked <= w.download(s.sent) <= w.download(w.reply())
    &&& s.received <= w.body() && w.upload(s.received) <= w.upload(w.body())
    &&& s.waited <= least(c.body_total_timeout as nat, w.upload(s.received) as nat)
    &&& s.worked <= w.work() <= Duration::MAX
    &&& s.returned ==> s.begun
    &&& match s.at {
        At::Peer(wait) => s.spent <= share(c, wait) && match wait {
            Wait::Body(rate, before) => rate == w.upload(s.received) && s.waited == before + s.spent,
            _ => true,
        },
        _ => true,
    }
}
spec fn allowed<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn, e: Event, dt: nat) -> bool {
    &&& dt <= room(c, w, s)
    &&& e is Expired ==> dt == room(c, w, s)
    &&& fitting(w, s, e)
}

spec fn rest<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn) -> nat {
    match s.at {
        At::Gone => 0,
        At::Handler => within(c, w, s),
        At::Peer(wait) => match wait {
            Wait::Idle => (c.idle_timeout - s.spent) as nat + head(c, s.blank) + exchange(c, w) + ending(c),
            Wait::Head => (head(c, s.blank) - s.spent) as nat + exchange(c, w) + ending(c),
            Wait::Body(..) | Wait::Write => within(c, w, s),
            Wait::Drain => (c.drain_timeout - s.spent) as nat + fresh(c, w),
            Wait::Close => (c.write_timeout - s.spent) as nat + c.drain_timeout as nat,
            Wait::Linger(_) => (share(c, wait) - s.spent) as nat,
        },
    }
}
spec fn within<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn) -> nat {
    (bodies(c, w) - s.waited) as nat + (w.work() - s.worked) as nat
        + (w.download(w.reply()) - s.blocked) as nat
        + if s.begun && s.keep { c.drain_timeout as nat + fresh(c, w) } else { ending(c) }
}
// The longest hold from here. Before the greatest age another request can follow.
spec fn hold<W: Load + ?Sized>(c: &ServerConfig, w: &W, s: &Conn) -> nat {
    let young = s.keep && s.age < c.max_connection_age && match s.at {
        At::Gone => false,
        At::Handler => true,
        At::Peer(wait) => match wait {
            Wait::Idle | Wait::Head | Wait::Body(..) | Wait::Write | Wait::Drain => true,
            Wait::Close | Wait::Linger(_) => false,
        },
    };
    if young { (c.max_connection_age - 1 - s.age) as nat + closing(c, w) } else { rest(c, w, s) }
}
// Waits still to come if the peer only lets limits pass.
spec fn waits(s: &Conn) -> nat {
    match s.at {
        At::Gone => 0,
        At::Handler => if s.dead { 1 } else { 6 },
        At::Peer(wait) => match wait {
            Wait::Linger(_) => 2,
            Wait::Close => 3,
            Wait::Idle | Wait::Drain => 4,
            Wait::Write => if s.returned { 5 } else { 7 },
            Wait::Head => 8,
            Wait::Body(..) => 8,
        },
    }
}

fn wait_for(at: Wait) -> (out: (At, Duration)) ensures out == (At::Peer(at), 0 as Duration) { (At::Peer(at), 0) }

fn conclude(c: &ServerConfig, clean: bool, keep: bool) -> (out: At)
    ensures out == if clean && keep { At::Peer(Wait::Drain) } else { At::Peer(Wait::Close) },
{
    match Sending::Complete.conclude(false, false, false, clean, keep, 0) {
        Next::Drain(_) => At::Peer(Wait::Drain),
        Next::Close => At::Peer(Wait::Close),
        Next::Stop | Next::Reuse => { assert(false); At::Gone },
    }
}

fn arrive(input: Option<Result<usize, ()>>) -> (out: At)
    ensures out == match input {
        Some(Ok(n)) if n > 0 => At::Peer(Wait::Head),
        _ => At::Peer(Wait::Close),
    },
{
    match wait::arrival(input) {
        wait::Arrival::Scan => At::Peer(Wait::Head),
        // The last look found nothing. What it finds is an Input at the limit.
        wait::Arrival::Close | wait::Arrival::Probe => At::Peer(Wait::Close),
    }
}

spec fn fitting<W: Load + ?Sized>(w: &W, s: &Conn, e: Event) -> bool {
    match (s.at, e) {
        (At::Peer(Wait::Body(..)), Event::Input(n)) => s.received + n <= w.body(),
        (At::Peer(Wait::Write), Event::Input(n)) => s.sent + n <= w.reply(),
        _ => true,
    }
}

proof fn ample<W: Load>(c: &ServerConfig, w: &W, s: &Conn)
    requires fits(c, w, s),
    ensures rest(c, w, s) <= closing(c, w),
{}

// Time passes in a wait or in the handler.
#[verifier::spinoff_prover]
fn pass<W: Load>(c: &ServerConfig, w: &W, s: Conn, dt: Duration) -> (out: Conn)
    requires fits(c, w, &s), dt <= room(c, w, &s), !(s.at is Gone),
    ensures
        fits(c, w, &out),
        hold(c, w, &out) + dt <= hold(c, w, &s),
        out == (Conn { spent: out.spent, age: out.age, waited: out.waited, worked: out.worked, blocked: out.blocked, ..s }),
{
    let mut n = s;
    let left = match n.at {
        At::Peer(wait) => {
            let rest = wait::limit(wait, c).saturating_sub(n.spent);
            match wait {
                Wait::Write => wait::paced(rest, Some(w.downloaded(n.sent)), n.blocked),
                Wait::Idle | Wait::Head | Wait::Body(..) | Wait::Drain | Wait::Close | Wait::Linger(_) => rest,
            }
        },
        At::Handler | At::Gone => dt,
    };
    assert(s.at is Peer ==> left == room(c, w, &s));
    wait::charge(&mut n.age, dt);
    match n.at {
        At::Peer(wait) => {
            wait::charge(&mut n.spent, dt);
            match wait {
                Wait::Body(..) => wait::charge(&mut n.waited, dt),
                Wait::Write => wait::charge(&mut n.blocked, dt),
                Wait::Idle | Wait::Head | Wait::Drain | Wait::Close | Wait::Linger(_) => (),
            }
        },
        At::Handler => wait::charge(&mut n.worked, dt),
        At::Gone => (),
    }
    proof {
        assert(fits(c, w, &n));
        assert(rest(c, w, &n) + dt <= rest(c, w, &s));
        ample(c, w, &n);
        ample(c, w, &s);
        assert(n.age == s.age + dt || n.age == Duration::MAX);
    }
    n
}

fn work<W: Load>(c: &ServerConfig, w: &W, s: Conn, e: Event) -> (out: Conn)
    requires fits(c, w, &s), fitting(w, &s, e), s.at is Handler,
    ensures
        fits(c, w, &out),
        hold(c, w, &out) <= hold(c, w, &s),
{
    let mut n = s;
    match e {
        Event::Read => if !n.dead {
            proof { w.ordered(n.received, w.body()); }
            n.at = At::Peer(Wait::Body(w.uploaded(n.received), n.waited));
            n.spent = 0;
        },
        Event::Begin { streamed, shutdown, remaining } => if !n.begun {
            n.begun = true;
            n.keep = eligible(n.keep, false, shutdown, n.age < c.max_connection_age, streamed, remaining, 0);
        },
        Event::Send => if !n.dead { (n.at, n.spent) = wait_for(Wait::Write); },
        Event::Return { clean } => {
            n.returned = true;
            n.spent = 0;
            if n.dead {
                n.begun = true;
                n.at = At::Gone;
            } else if !n.begun {
                n.keep = false;
                n.begun = true;
                n.at = At::Peer(Wait::Write);
            } else if clean {
                n.at = At::Peer(Wait::Write);
            } else {
                n.at = conclude(c, false, n.keep);
            }
        },
        // The server does not look at the peer now.
        Event::Input(_) | Event::Done | Event::Blank | Event::Bad | Event::End | Event::Lost
        | Event::Expired | Event::Interrupted => (),
    }
    n
}

fn answer<W: Load>(c: &ServerConfig, w: &W, s: Conn, wait: Wait, e: Event) -> (out: Conn)
    requires fits(c, w, &s), fitting(w, &s, e), s.at == At::Peer(wait),
    ensures
        fits(c, w, &out),
        hold(c, w, &out) <= hold(c, w, &s),
        e is Expired ==> waits(&out) < waits(&s),
{
    let mut n = s;
    match wait {
        Wait::Idle => match e {
            Event::Input(_) => { n.at = arrive(Some(Ok(1))); n.spent = 0; },
            Event::End => { n.at = arrive(Some(Ok(0))); n.spent = 0; },
            Event::Lost => { n.at = arrive(Some(Err(()))); n.spent = 0; },
            Event::Expired => { n.at = arrive(None); n.spent = 0; },
            Event::Done | Event::Blank | Event::Bad | Event::Interrupted | Event::Read
            | Event::Begin { .. } | Event::Send | Event::Return { .. } => (),
        },
        Wait::Head => match e {
            Event::Done => {
                proof { w.ordered(0, w.body()); w.ordered(0, w.reply()); }
                n = Conn { at: At::Handler, spent: 0, blank: false, begun: false, returned: false,
                    keep: n.keep, dead: false, age: n.age, waited: 0, worked: 0, blocked: 0,
                    received: 0, sent: 0 };
            },
            Event::Blank if !n.blank => { n.blank = true; (n.at, n.spent) = wait_for(Wait::Idle); },
            // The refusal still counts against the message before it.
            Event::Blank | Event::Bad | Event::Expired => {
                n.keep = false; n.begun = true; n.returned = true;
                (n.at, n.spent) = wait_for(Wait::Write);
            },
            Event::End | Event::Lost => n.at = At::Gone,
            Event::Input(_) | Event::Interrupted | Event::Read | Event::Begin { .. } | Event::Send
            | Event::Return { .. } => (),
        },
        Wait::Body(..) => match e {
            Event::Input(k) => {
                proof { w.ordered(n.received, (n.received + k) as u64); w.ordered((n.received + k) as u64, w.body()); }
                n.received = super::steps::credit(n.received, k);
                n.at = At::Handler;
            },
            Event::Done => n.at = At::Handler,
            Event::Bad | Event::Expired | Event::End | Event::Lost => {
                n.keep = false;
                n.dead = !matches!(e, Event::Bad | Event::Expired);
                n.at = At::Handler;
            },
            Event::Blank | Event::Interrupted | Event::Read | Event::Begin { .. } | Event::Send
            | Event::Return { .. } => (),
        },
        Wait::Write => match e {
            Event::Input(k) => {
                proof { w.ordered(n.sent, (n.sent + k) as u64); w.ordered((n.sent + k) as u64, w.reply()); }
                n.sent = super::steps::credit(n.sent, k);
                n.spent = 0;
            },
            Event::Done => {
                n.at = if n.returned { conclude(c, true, n.keep) } else { At::Handler };
                n.spent = 0;
            },
            Event::Lost | Event::Expired => {
                n.keep = false; n.dead = true;
                n.at = if n.returned { At::Gone } else { At::Handler };
            },
            // The input is not read during a write.
            Event::Blank | Event::Bad | Event::End | Event::Interrupted | Event::Read
            | Event::Begin { .. } | Event::Send | Event::Return { .. } => (),
        },
        Wait::Drain => match e {
            Event::Done => { n.blank = false; (n.at, n.spent) = wait_for(Wait::Idle); },
            Event::Bad | Event::End | Event::Lost | Event::Expired => (n.at, n.spent) = wait_for(Wait::Close),
            Event::Input(_) | Event::Blank | Event::Interrupted | Event::Read | Event::Begin { .. }
            | Event::Send | Event::Return { .. } => (),
        },
        Wait::Close => match e {
            Event::Done => (n.at, n.spent) = wait_for(Wait::Linger(Some(0))),
            Event::Lost | Event::Expired => n.at = At::Gone,
            Event::Input(_) | Event::Blank | Event::Bad | Event::End | Event::Interrupted | Event::Read
            | Event::Begin { .. } | Event::Send | Event::Return { .. } => (),
        },
        Wait::Linger(_) => match e {
            Event::Done | Event::End | Event::Lost | Event::Expired => n.at = At::Gone,
            // Discarded input does not start the time again.
            Event::Input(_) | Event::Blank | Event::Bad | Event::Interrupted | Event::Read
            | Event::Begin { .. } | Event::Send | Event::Return { .. } => (),
        },
    }
    n
}

fn step<W: Load>(c: &ServerConfig, w: &W, s: Conn, e: Event, dt: Duration) -> (out: Conn)
    requires fits(c, w, &s), allowed(c, w, &s, e, dt as nat), !(s.at is Gone),
    ensures
        fits(c, w, &out),
        hold(c, w, &out) + dt <= hold(c, w, &s),
        e is Expired && s.at is Peer ==> waits(&out) < waits(&s),
{
    let n = pass(c, w, s, dt);
    match n.at {
        At::Peer(wait) => answer(c, w, n, wait, e),
        At::Handler => work(c, w, n, e),
        At::Gone => n,
    }
}

// Whatever the peer does and in whatever order, the time from the first wait to any
// later point is within the bound. At the bound only the release is left.
fn connection<W: World>(c: &ServerConfig, w: &W, mut turns: usize) -> (held: Ghost<nat>)
    requires c.max_connection_age > 0, w.work() <= Duration::MAX,
    ensures held@ <= bound(c, w),
{
    proof { w.ordered(0, w.body()); w.ordered(0, w.reply()); }
    let mut s = Conn { at: At::Peer(Wait::Idle), spent: 0, blank: false, begun: false, returned: false,
        keep: true, dead: false, age: 0, waited: 0, worked: 0, blocked: 0, received: 0, sent: 0 };
    let ghost mut held = 0nat;
    assert(hold(c, w, &s) == bound(c, w));
    while turns > 0
        invariant fits(c, w, &s), held + hold(c, w, &s) <= bound(c, w),
        decreases turns,
    {
        if matches!(s.at, At::Gone) { break; }
        let (e, dt) = w.next(c, &s);
        s = step(c, w, s, e, dt);
        proof { held = held + dt as nat; }
        turns -= 1;
    }
    Ghost(held)
}
}
