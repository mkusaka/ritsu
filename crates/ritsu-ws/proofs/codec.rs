#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "support/text.rs"]
mod text;
#[path = "../src/utf8.rs"]
mod utf8;
#[path = "../src/message.rs"]
mod message;
use message::{CloseCode, CloseFrame, Message};
#[path = "../src/frame.rs"]
mod frame;
use frame::*;
use vstd::prelude::*;
fn main() {}

verus! {
fn next(mut d: Decoder, a: &mut [u8], b: &mut [u8])
    requires d.wf(), d.failed().is_none(),
{
    let ghost limits = d.bounds();
    let first = d.decode(a);
    let second = d.decode(b);
    match first {
        Err(e) => assert(second == Err::<(usize, Option<Event>), ProtocolError>(e)),
        Ok((_, Some(Event::Close(_)))) => assert(second == Ok((old(b).len(), None::<Event>))),
        _ => (),
    }
    assert(second.is_ok() ==> d.wf() && d.held() <= limits.max_message);
}
}
