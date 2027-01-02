#![feature(proc_macro_hygiene, allocator_ext)]
// The framing and admission contracts are checked in their own proof roots.
// verify-module: cut
#[path = "../../ritsu-http-proto/proofs/framing.rs"]
mod http;
use http::{body::BodyDecoder, collect, compact, packed, parse, server_input, transport_steps::Look};
#[path = "../src/client_steps.rs"]
mod client;
#[path = "../src/idle_steps.rs"]
mod idle;
use vstd::prelude::*;
fn main() {}

mod cut {
use super::*;
verus! {
// The stream may suspend on refilling after NeedInput. That decoder,
// even with an empty input buffer and a flushed upload, cannot be pooled.
fn drop_at_refill(mut body: BodyDecoder, input: &[u8], mut start: usize,
    dst: &mut [u8], sent: bool, unflushed: bool, phase: client::Phase)
    requires body.wf(), start <= input.len(), old(dst).len() > 0,
{
    let ghost before = body;
    let ghost at = start;
    if let Ok(None) = server_input::take(&mut body, input, &mut start, dst) {
        assert(before.consumed(body, input@.subrange(at as int, start as int), 0));
        let empty = start == input.len();
        let mut slot = Some(body);
        let returned = idle::take_reusable(&mut slot,
            |b: &BodyDecoder| -> (r: bool)
                ensures r == (matches!(phase, client::Phase::Fresh | client::Phase::Answered)
                    && sent && !unflushed && b.done() && empty),
            { client::clean(phase, sent, unflushed, b.is_done(), empty) });
        assert(returned.is_none());
    }
}
}
}
