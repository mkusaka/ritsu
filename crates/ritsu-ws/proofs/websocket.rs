#![feature(proc_macro_hygiene)]
#[path = "../src/frame/rules.rs"]
mod rules;
#[path = "support/ws_header.rs"]
mod wire_lemma;
#[path = "../src/frame/mask.rs"]
mod mask;
use vstd::prelude::*;
fn main() {}

verus! {
fn inversion(bytes: &mut [u8], key: [u8; 4], offset: usize, out: &mut Vec<u8>)
    ensures final(bytes)@ == old(bytes)@, final(out)@ == old(out)@ + old(bytes)@,
{
    mask::apply_mask(key, offset, bytes);
    mask::extend_masked(out, mask::turned(key, offset), bytes);
    mask::apply_mask(key, offset, bytes);
    assert forall|i: int| 0 <= i < bytes.len() implies #[trigger] bytes@[i] == old(bytes)@[i] by {
        let x = old(bytes)@[i];
        let y = key@[(offset + i) % 4];
        assert((x ^ y) ^ y == x) by(bit_vector);
    }
    assert(bytes@ =~= old(bytes)@);
    assert(out@ =~= old(out)@ + old(bytes)@);
}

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

// Compose production header collection and payload consumption. A completed
// header starts a fresh payload, even if there are no more input bytes.
fn receive(input: &[u8], mut h: [u8; 14], mut filled: usize, role: rules::Role,
           open: bool, mut size: usize, limits: (usize, usize))
    requires filled < 14, size <= limits.1,
{
    let old_size = size;
    if let Ok((mut used, frame)) = rules::read_header(input, &mut h, &mut filled, role, open, &mut size, limits) {
        if let Some(mut f) = frame {
            let start = used;
            let count = rules::consume(&mut f.received, f.length, &mut used, input.len());
            let bytes = &input[used - count..used];
            assert(bytes@ == input@.subrange(start as int, used as int));
            assert(used > 0 && (f.received == f.length || used == input.len()));
            if f.opcode.is_control() {
                assert(bytes.len() <= 125 && size == old_size);
            } else {
                assert(bytes.len() <= limits.0 && bytes.len() <= size && size <= limits.1);
                if open { assert(old_size + bytes.len() <= size); }
            }
        } else {
            assert(used == input.len() && filled < 14 && size == old_size);
        }
    }
}

// Hide the independent admission and round-trip facts from the coupled client.
fn read(bytes: &[u8], h: &mut [u8;14], filled: &mut usize, role: rules::Role, open: bool,
        size: &mut usize, limits: (usize,usize)) -> (r: Result<(usize, Option<rules::Frame>), rules::ProtocolError>)
    requires *old(filled) < 14, *old(size) <= limits.1,
    ensures ({
        let p = old(h)@.take(*old(filled) as int);
        let (n,d) = wire_lemma::scan(p,bytes@,role,open,*old(size),limits);
        &&& *final(filled) == *old(filled) + n && 0 <= n <= bytes.len()
        &&& final(h)@.take(*final(filled) as int) == p + bytes@.take(n)
        &&& *final(size) == wire_lemma::charged(d, *old(size))
        &&& d == match r { Ok((_, f)) => Ok(f), Err(e) => Err(e) }
        &&& r.is_ok() ==> r.unwrap().0 == n
        &&& d == Ok(None::<rules::Frame>) ==> *final(filled) < 14 && n == bytes.len()
    }),
{
    rules::read_header(bytes,h,filled,role,open,size,limits)
}

// Compare live prefixes and charges, not the unfilled scratch array.
fn split_header(h: [u8;14], filled: usize, size: usize, role: rules::Role, open: bool,
                limits: (usize,usize), bytes: &[u8], cut: usize)
    requires filled < 14, size <= limits.1, cut <= bytes.len(),
{
    let (mut u, mut v) = (h,h);
    let (mut a, mut b) = (filled,filled);
    let (mut x, mut y) = (size,size);
    let all = read(bytes,&mut u,&mut a,role,open,&mut x,limits);
    let first = read(&bytes[..cut],&mut v,&mut b,role,open,&mut y,limits);
    let divided = match first {
        Ok((_,None)) => {
            assert(b == filled + cut && y == size);
            assert(v@.take(b as int) == h@.take(filled as int) + bytes@.take(cut as int));
            read(&bytes[cut..],&mut v,&mut b,role,open,&mut y,limits)
        },
        _ => first,
    };
    proof {
        let p = h@.take(filled as int);
        let l = bytes@.take(cut as int);
        let r = bytes@.skip(cut as int);
        assert(l+r =~= bytes@);
        assert(l =~= bytes@.subrange(0,cut as int));
        assert(l.take(cut as int) =~= l);
        wire_lemma::split(p,l,r,role,open,size,limits);
        assert(a == b && x == y);
        if a - filled <= cut { assert(bytes@.take(a-filled) =~= l.take(a-filled)); }
        if a >= filled + cut { assert(p + bytes@.take(a-filled) =~= (p+l) + r.take(a-filled-cut)); }
        assert(u@.take(a as int) == v@.take(b as int));
    }
    match (all, divided) {
        (Err(e),Err(f)) => assert(e == f),
        (Ok((n,f)),Ok((k,g))) => {
            assert(f == g);
            assert(n == if first == Ok((cut,None::<rules::Frame>)) { cut + k } else { k as int });
        },
        _ => assert(false),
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
