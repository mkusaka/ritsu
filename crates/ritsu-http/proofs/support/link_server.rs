//! scripts/http-links.py puts the server's keep-alive decisions here. The
//! stream, the decoder, the response writes and the clock are models.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(proc_macro_hygiene)]
#[path = "crates/ritsu-http/src/server_steps.rs"]
mod steps;
#[path = "crates/ritsu-http/src/server_wait.rs"]
mod wait;
use steps::Sending;
use vstd::prelude::*;
fn main() {}

verus! {
// Duration in nanoseconds, as in proofs/http_server.rs.
type Duration = u128;
struct ServerConfig {
    idle_timeout: Duration, header_timeout: Duration,
    body_timeout: Duration, body_total_timeout: Duration, drain_timeout: Duration, write_timeout: Duration,
    max_connection_age: Duration,
    max_drain_bytes: u64, max_body_bytes: Option<u64>,
}
#[derive(Debug)]
enum Error { Parse, Other }
struct Head { request: Ghost<nat>, keep: bool, expect: bool }
struct Decoder { of: Ghost<nat>, done: bool, length: Option<u64> }
impl Decoder {
    // A fixed length without bytes left is a complete body, see BodyDecoder.
    spec fn wf(&self) -> bool { self.length == Some(0u64) ==> self.done }
    #[verifier::external_body]
    fn new(head: &Head) -> (r: Decoder) ensures r.of == head.request, r.wf() { unimplemented!() }
    fn remaining(&self) -> (r: Option<u64>) ensures r == self.length { self.length }
}
struct Core {
    config: ServerConfig, body: Decoder, received: u64, waited: Duration, limit: Option<u64>,
    body_failed: bool, overrun: bool, keep_alive: bool, expect: bool, sending: Sending,
    failure: Option<u16>, gone: bool, lost: bool,
    broken: bool, unflushed: bool, shutdown: bool,
    // Transport reads for bodies.
    reads: Ghost<nat>, buffered: bool,
}
// What a drain leaves alone.
spec fn response(a: Core, b: Core) -> bool {
    a.sending == b.sending && a.gone == b.gone && a.broken == b.broken && a.unflushed == b.unflushed
        && a.keep_alive == b.keep_alive
}
impl Core {
    #[verifier::external_body]
    fn restart_pace(&mut self) ensures *final(self) == *old(self) { unimplemented!() }

    fn prepare(&mut self, head: &Head)
        ensures
            final(self).body.of == head.request, final(self).body.wf(),
            final(self).received == 0, final(self).waited == 0,
            final(self).limit == old(self).config.max_body_bytes,
            !final(self).body_failed, !final(self).overrun, final(self).failure.is_none(),
            final(self).sending == Sending::NotStarted, final(self).keep_alive == head.keep,
    {
        /* PREPARE */
    }

    // Response writes do not touch the request's body.
    #[verifier::external_body]
    fn refuse(&mut self, status: u16)
        ensures final(self).body == old(self).body, final(self).keep_alive == old(self).keep_alive,
    { unimplemented!() }
    #[verifier::external_body]
    fn flush_terminal_chunk(&mut self) -> (r: Result<(), Error>)
        requires !old(self).broken,
        ensures final(self).body == old(self).body, final(self).keep_alive == old(self).keep_alive,
            final(self).config == old(self).config,
    { unimplemented!() }
    // Finish only reads the checked framing state in the production borrow.
    fn body_output(&self) -> (r: Result<Sending, Error>)
        ensures r.is_ok() == !self.broken, r.is_ok() ==> r.unwrap() == self.sending,
    {
        /* BODY_OUTPUT */
    }
    fn finish(&mut self) -> (r: Result<(), Error>)
        ensures final(self).body == old(self).body, final(self).keep_alive == old(self).keep_alive,
            final(self).config == old(self).config,
            old(self).broken ==> r.is_err() && *final(self) == *old(self),
    {
        /* FINISH */
    }
    #[verifier::external_body]
    fn close(&mut self) ensures final(self).body == old(self).body { unimplemented!() }

    // The contract of server_input::drain_buffer, proved in proofs/framing.rs.
    #[verifier::external_body]
    fn drain_body(&mut self, left: &mut u64) -> (r: Result<Option<bool>, Error>)
        ensures final(self).body.of == old(self).body.of, final(self).body.wf(),
            final(self).shutdown == old(self).shutdown, response(*old(self), *final(self)),
            r.is_ok() && r.unwrap() == Some(true) ==> final(self).body.done,
    { unimplemented!() }
    #[verifier::external_body]
    fn fill(&mut self) -> (r: Result<usize, Error>)
        ensures final(self).body == old(self).body, final(self).shutdown == old(self).shutdown,
            response(*old(self), *final(self)),
    { unimplemented!() }

    #[verifier::exec_allows_no_decreases_clause]
    fn drain_loop(&mut self, mut left: u64) -> (r: Result<bool, Error>)
        requires old(self).body.wf(),
        ensures final(self).body.of == old(self).body.of, final(self).shutdown == old(self).shutdown,
            r.is_ok() && r.unwrap() ==> final(self).body.done,
            response(*old(self), *final(self)),
    {
        loop
            invariant self.body.wf(), self.body.of == old(self).body.of, self.shutdown == old(self).shutdown,
                response(*old(self), *self),
        {
            /* DRAIN_LOOP */
        }
    }

    fn drain(&mut self, drain: wait::Drain, mut left: u64, expired: bool) -> (r: Result<Option<wait::Head>, Error>)
        requires old(self).body.wf(),
        ensures final(self).body.of == old(self).body.of, response(*old(self), *final(self)),
            r.is_ok() && r.unwrap().is_some() ==> final(self).body.done && !final(self).shutdown,
    {
        /* DRAIN_SHORT */
        let drained = if expired { Err(()) } else { Ok(self.drain_loop(left)) };
        /* DRAIN_END */
    }

    // Another head is awaited only after a complete exchange whose request
    // body has been consumed, so what follows on the stream starts a request.
    fn conclude(&mut self, clean: Option<wait::Clean>, expired: bool)
        -> (r: Result<Option<wait::Head>, Error>)
        requires old(self).body.wf(),
        ensures final(self).body.of == old(self).body.of,
            r.is_ok() && r.unwrap().is_some() ==> clean.is_some() && final(self).body.done
                && !final(self).shutdown && final(self).sending == Sending::Complete
                && !final(self).gone && !final(self).broken && !final(self).unflushed
                && final(self).keep_alive,
    {
        /* CONCLUDE */
    }

    #[verifier::external_body]
    fn take_buffered(&mut self) -> (r: Result<Option<usize>, Error>)
        ensures final(self).reads == old(self).reads, final(self).buffered == old(self).buffered,
            old(self).buffered ==> r.is_ok() && r.unwrap().is_some(),
    { unimplemented!() }
    #[verifier::external_body]
    fn read_body(&mut self, limit: Duration) -> (r: Result<usize, Error>)
        ensures final(self).reads@ == old(self).reads@ + 1,
    { unimplemented!() }
    #[verifier::external_body]
    fn failed(&mut self, error: &Error)
        ensures final(self).reads == old(self).reads,
    { unimplemented!() }

    // A spent allowance starts no transport read and loses no buffered piece.
    fn read_piece(&mut self, rate: Duration) -> (r: Result<usize, Error>)
        ensures ({
            let total = old(self).config.body_total_timeout;
            let least = if total < rate { total } else { rate };
            let spent = old(self).waited >= least && (old(self).received != 0 || old(self).waited != 0);
            &&& spent ==> final(self).reads == old(self).reads
            &&& spent && old(self).buffered ==> r.is_ok()
            &&& r.is_err() ==> !final(self).keep_alive
        }),
    {
        /* SPENT */
        /* RESULT */
        /* FAILED */
        result
    }
}
}
