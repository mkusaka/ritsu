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
#[path = "support/ws_header.rs"]
mod wire_lemma;
#[path = "support/ws_stream.rs"]
mod stream;
#[path = "support/trace.rs"]
mod trace;
use vstd::prelude::*;
fn main() {}

verus! {
proof fn big_endian(n: u64, w: Seq<u8>)
    requires w.len() >= 10,
        w[2] == (n >> 56) as u8, w[3] == (n >> 48) as u8,
        w[4] == (n >> 40) as u8, w[5] == (n >> 32) as u8,
        w[6] == (n >> 24) as u8, w[7] == (n >> 16) as u8,
        w[8] == (n >> 8) as u8, w[9] == n as u8,
    ensures rules::network(w, 10) == n,
{
    reveal_with_fuel(rules::network, 10);
    let a = w[2]; let b = w[3]; let c = w[4]; let d = w[5];
    let e = w[6]; let f = w[7]; let g = w[8]; let h = w[9];
    assert({
        let x = (0u64 << 8) | a as u64;
        let x = (x << 8) | b as u64;
        let x = (x << 8) | c as u64;
        let x = (x << 8) | d as u64;
        let x = (x << 8) | e as u64;
        let x = (x << 8) | f as u64;
        let x = (x << 8) | g as u64;
        ((x << 8) | h as u64) == n
    }) by(bit_vector)
        requires a == (n >> 56) as u8, b == (n >> 48) as u8, c == (n >> 40) as u8, d == (n >> 32) as u8,
            e == (n >> 24) as u8, f == (n >> 16) as u8, g == (n >> 8) as u8, h == n as u8;
}

proof fn recover(fin: bool, op: Opcode, b: Seq<u8>, k: Option<[u8; 4]>, role: Role, limits: Limits)
    requires k.is_some() == (role == Role::Server), b.len() < 9223372036854775808,
    ensures ({
        let w = wire(fin, op, b, k);
        &&& fin && (op == Opcode::Text || op == Opcode::Binary) && b.len() <= limits.max_frame && b.len() <= limits.max_message
            ==> rules::ready(w, role, (limits.max_frame, limits.max_message)) && (w[0] == 129) == (op == Opcode::Text)
        &&& (w[0] & 128u8 != 0) == fin && w[0] & 112u8 == 0
        &&& w[0] & 15u8 == match op {
            Opcode::Continuation => 0u8, Opcode::Text => 1u8, Opcode::Binary => 2u8,
            Opcode::Close => 8u8, Opcode::Ping => 9u8, Opcode::Pong => 10u8,
        }
        &&& w.len() == rules::end(w,role) + b.len()
        &&& rules::length(w) == b.len() && (w[1] & 128u8 != 0) == k.is_some()
        &&& w[1] & 127u8 == (if b.len() < 126 { b.len() as u8 } else if b.len() <= 65535 { 126u8 } else { 127u8 })
        &&& k.is_some() ==> rules::key_bytes(w,role) == k.unwrap()@
        &&& plain(w, role) == b
    }),
{
    reveal(rules::ready);
    let n = b.len() as u64;
    let w = wire(fin, op, b, k);
    let header = head(fin, op, n, k);
    let code = match op {
        Opcode::Continuation => 0u8, Opcode::Text => 1u8, Opcode::Binary => 2u8,
        Opcode::Close => 8u8, Opcode::Ping => 9u8, Opcode::Pong => 10u8,
    };
    let first = w[0];
    assert(first & 15u8 == code && first & 112u8 == 0 && (first & 128u8 != 0) == fin) by(bit_vector)
        requires code <= 10, first == (if fin { 128u8 } else { 0u8 }) | code;
    let m = if k.is_some() { 128u8 } else { 0u8 };
    assert(((m | 126u8) & 127u8) == 126 && ((m | 127u8) & 127u8) == 127 &&
        ((m | 126u8) & 128u8) == m && ((m | 127u8) & 128u8) == m) by(bit_vector)
        requires m == 0 || m == 128;
    assert((128u8 | 1u8) == 129 && (128u8 | 2u8) == 130) by(bit_vector);
    if n < 126 {
        assert(((m | n as u8) & 127u8) as u64 == n && ((m | n as u8) & 128u8) == m) by(bit_vector)
            requires n < 126, m == 0 || m == 128;
        assert(rules::at(w) == 2);
    } else if n <= 65535 {
        assert(rules::at(w) == 4);
        reveal_with_fuel(rules::network, 4);
        assert(((((0u64 << 8) | ((n >> 8) as u8) as u64) << 8) | (n as u8) as u64) == n) by(bit_vector)
            requires n <= 65535;
    } else {
        assert(rules::at(w) == 10);
        big_endian(n, w);
    }
    assert(rules::length(w) == n);
    assert(rules::end(w, role) == header.len());
    if let Some(key) = k { assert(rules::key_bytes(w, role) =~= key@); }
    assert forall|i: int| 0 <= i < b.len() implies #[trigger] plain(w, role)[i] == b[i] by {
        let x = b[i];
        let y = rules::key_bytes(w, role)[i % 4];
        assert((x ^ y) ^ y == x && x ^ 0u8 == x) by(bit_vector);
        if k.is_none() { assert(y == 0); }
    }
    assert(plain(w, role) =~= b);
}

fn round_trip(role: Role, op: Opcode, b: &[u8], k: Option<[u8; 4]>, limits: Limits)
    requires op == Opcode::Text || op == Opcode::Binary,
        op == Opcode::Text ==> vstd::utf8::valid_utf8(b@),
        k.is_some() == (role == Role::Client), b.len() < 9223372036854775808,
        b.len() <= usize::MAX - 14, b.len() <= limits.max_frame, b.len() <= limits.max_message,
{
    let peer = match role { Role::Client => Role::Server, Role::Server => Role::Client };
    let mut encoder = Encoder::new(role);
    let mut decoder = Decoder::new(peer, limits);
    let mut w = Vec::new();
    let written = encoder.encode(true, op, b, k, &mut w);
    assert(written.is_ok());
    assert(w@ =~= wire(true, op, b@, k));
    proof { recover(true, op, b@, k, peer, limits); text::classify(b@); }
    assert(decoder.message_input(w@));
    let n = w.len();
    let result = decoder.decode(w.as_mut_slice());
    assert(result.is_ok() && result.unwrap().0 == n);
    assert(match result.unwrap().1 {
        Some(Event::Message(Message::Binary(bytes))) => op == Opcode::Binary && bytes@ == b@,
        Some(Event::Message(Message::Text(s))) => op == Opcode::Text && vstd::utf8::encode_utf8(s@) == b@,
        _ => false,
    });
}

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
