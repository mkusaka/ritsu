//! scripts/http-links.py puts the client's exchange decisions here. The
//! stream, the parser and the request body are models.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(proc_macro_hygiene)]
#[path = "crates/ritsu-http/src/client_steps.rs"]
mod steps;
#[path = "crates/ritsu-http/src/transport_steps.rs"]
mod transport_steps;
use steps::{advance, clean, observe, ready, Checked, Event, Idle, Phase};
use transport_steps::Look;
use vstd::prelude::*;
fn main() {}

verus! {
#[derive(Debug)]
struct Error;
struct Head { keep: bool }
struct Framing { until_close: bool }
// The exchange whose response head announced this body.
struct Decoder { of: Ghost<nat>, done: bool }
struct Connection {
    phase: Phase, lost: bool, body: Decoder, exchange: Ghost<nat>,
    // What the upload and the transport say.
    sent: bool, unflushed: bool, empty: bool,
}
impl Connection {
    spec fn reusable(&self) -> bool {
        (self.phase == Phase::Fresh || self.phase == Phase::Answered)
            && self.sent && !self.unflushed && self.body.done && self.empty
    }
    // The decoder is never taken for that of a later request.
    spec fn owned(&self) -> bool { !self.lost ==> self.body.of@ == self.exchange@ }

    fn is_reusable(&self) -> (r: bool)
        ensures r == self.reusable(),
    {
        /* REUSABLE */
    }
    // Only the request changes: its bytes and whether they are all sent.
    #[verifier::external_body]
    fn start_upload(&mut self)
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body == old(self).body, final(self).empty == old(self).empty,
            final(self).exchange@ == old(self).exchange@ + 1,
    { unimplemented!() }
    // A send can be dropped here. It has to leave a retired connection.
    #[verifier::external_body]
    fn next_head(&mut self) -> (r: Result<Head, Error>)
        requires !old(self).reusable(), old(self).lost, old(self).phase == Phase::Waiting,
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body == old(self).body, final(self).exchange == old(self).exchange,
    { unimplemented!() }
    #[verifier::external_body]
    fn framing(&self, head: &Head) -> Result<Framing, Error> { unimplemented!() }
    #[verifier::external_body]
    fn decoder(&self) -> (r: Decoder) ensures r.of == self.exchange { unimplemented!() }

    fn transact(&mut self, idle: Option<Idle>) -> (r: Result<Head, Error>)
        requires old(self).owned(),
        ensures final(self).owned(),
            r.is_ok() ==> !final(self).lost && final(self).body.of == final(self).exchange
                && final(self).exchange@ == old(self).exchange@ + 1,
            r.is_err() ==> *final(self) == *old(self) || (final(self).lost && !final(self).reusable()),
            !old(self).reusable() ==> r.is_err() && *final(self) == *old(self),
            old(self).phase == Phase::Answered && idle.is_none() ==> r.is_err(),
    {
        /* TRANSACT */
    }

    // Reads only the decoder of the present exchange.
    #[verifier::external_body]
    fn read_message(&mut self) -> (r: Result<usize, Error>)
        requires !old(self).lost, old(self).body.of == old(self).exchange,
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body.of == old(self).body.of, final(self).exchange == old(self).exchange,
            r.is_ok() && r.unwrap() == 0 ==> final(self).body.done,
    { unimplemented!() }
    #[verifier::external_body]
    fn check_end(&mut self) -> (r: Result<(), Error>)
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body == old(self).body, final(self).exchange == old(self).exchange,
    { unimplemented!() }

    fn read_body(&mut self) -> (r: Result<usize, Error>)
        requires old(self).owned(),
        ensures final(self).owned(), final(self).phase == old(self).phase,
            final(self).lost == old(self).lost, final(self).exchange == old(self).exchange,
            old(self).lost ==> r.is_err(),
    {
        /* READ_BODY */
    }

    fn read(&mut self, dst: &[u8]) -> (r: Result<usize, Error>)
        requires old(self).owned(),
        ensures final(self).owned(), final(self).lost == old(self).lost,
            final(self).exchange == old(self).exchange,
            r.is_err() ==> !final(self).reusable() && final(self).phase == Phase::Closed,
            old(self).lost && dst@.len() > 0 ==> r.is_err(),
    {
        /* READ */
    }

    // The rest of a request goes out only once its response has been read.
    #[verifier::external_body]
    fn send_rest(&mut self) -> (r: Result<(), Error>)
        requires !old(self).lost, old(self).body.done, old(self).empty,
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body == old(self).body, final(self).exchange == old(self).exchange,
    { unimplemented!() }

    fn finish_request(&mut self) -> (r: Result<(), Error>)
        requires old(self).owned(),
        ensures final(self).owned(), r.is_err() && *final(self) != *old(self) ==> !final(self).reusable(),
    {
        /* FINISH */
    }

    // The probe may take input into the buffer.
    #[verifier::external_body]
    fn probe(&mut self) -> (r: Look<Result<usize, Error>>)
        ensures final(self).phase == old(self).phase, final(self).lost == old(self).lost,
            final(self).body == old(self).body, final(self).exchange == old(self).exchange,
            final(self).sent == old(self).sent, final(self).unflushed == old(self).unflushed,
    { unimplemented!() }

    fn check_idle(&mut self) -> (r: Result<Checked<()>, Error>)
        requires old(self).owned(),
        ensures final(self).owned(),
            r.is_ok() && old(self).phase == Phase::Answered && old(self).reusable() ==>
                final(self).reusable(),
            r.is_err() ==> !final(self).reusable(),
            // What the checkout proof takes from an idle answer.
            r.is_ok() && r.unwrap().idle.is_some() ==> old(self).phase == Phase::Answered
                && old(self).reusable() && final(self).reusable(),
    {
        /* CHECK_IDLE */
    }
}

// One write of a blocked upload after its time: the response that has arrived
// is still found if one look was interrupted.
struct Duplex { interrupts: u8, input: bool }
impl Duplex {
    fn fill_now(&mut self) -> (r: Option<Result<usize, Error>>)
        ensures final(self).input == old(self).input,
            old(self).interrupts > 0 ==> r.is_none() && final(self).interrupts == old(self).interrupts - 1,
            old(self).interrupts == 0 ==> final(self).interrupts == 0 && r.is_some() == old(self).input,
            r.is_some() ==> r == Some(Ok::<usize, Error>(1usize)),
    {
        if self.interrupts > 0 { self.interrupts -= 1; None }
        else if self.input { Some(Ok(1)) } else { None }
    }
    #[verifier::external_body]
    fn push_last(&mut self) -> Option<()> { unimplemented!() }
}
fn expired(io: &mut Duplex, read: bool, reading: &mut bool) -> (r: Result<Option<usize>, Error>)
    ensures read && old(io).input && old(io).interrupts <= 1 ==> r == Ok::<Option<usize>, Error>(Some(1usize)),
{
    let mut written: Option<()> = None;
    // The expiry found by the first look at input is the one that keeps both.
    let look = read;
    /* FIRST_PROBE */
    /* LAST */
    Ok(None)
}
}
