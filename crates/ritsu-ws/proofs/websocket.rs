#![feature(proc_macro_hygiene)]
#[path = "../src/frame/rules.rs"]
mod rules;
use vstd::prelude::*;
fn main() {}

verus! {
// A peer at the same fragmentation boundary recovers FIN and the opcode.
fn first_byte(mut sender: rules::Encoder, open: bool, fin: bool, op: rules::Opcode,
              length: usize, masked: bool)
    requires open == sender.fragmented(),
{
    if let Ok(byte) = sender.begin(fin, op, length, masked) {
        let code = op.bits();
        assert(code <= 10);
        assert(byte == (if fin { 128u8 } else { 0u8 }) | code);
        assert((byte & 15u8) == code && (byte & 112u8) == 0 && ((byte & 128u8) != 0) == fin) by(bit_vector)
            requires code <= 10, byte == (if fin { 128u8 } else { 0u8 }) | code;
        let parsed = rules::start(byte, open);
        assert(parsed == Ok::<(bool, rules::Opcode), rules::ProtocolError>((fin, op)));
    }
}

// Only the consumed prefix belongs to this frame, even when a second
// frame follows it or the first part already finishes the payload.
fn split(input: &[u8], cut: usize, received: usize, length: usize)
    requires cut <= input.len(), received <= length,
{
    let mut whole = received;
    let mut parts = received;
    let mut used = 0;
    let mut left = 0;
    let mut right = 0;
    let n = rules::consume(&mut whole, length, &mut used, input.len());
    let a = rules::consume(&mut parts, length, &mut left, cut);
    let b = rules::consume(&mut parts, length, &mut right, input.len() - cut);
    assert(whole == parts && n == a + b);
    assert(input@.take(n as int) =~= input@.take(a as int) + input@.subrange(cut as int, cut + b));
}
}
