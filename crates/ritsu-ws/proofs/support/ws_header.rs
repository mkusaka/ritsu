use crate::rules::{network, at, end, length, Frame, Opcode, ProtocolError, Role};
use vstd::prelude::*;

verus! {
pub open spec fn first_error(x: u8, open: bool) -> Option<ProtocolError> {
    let c = x & 15u8;
    if x & 112u8 != 0 { Some(ProtocolError::ReservedBits) }
    else if c != 0 && c != 1 && c != 2 && c != 8 && c != 9 && c != 10 { Some(ProtocolError::UnknownOpcode(c)) }
    else if c >= 8 && x & 128u8 == 0 { Some(ProtocolError::FragmentedControl) }
    else if c == 0 && !open { Some(ProtocolError::UnexpectedContinuation) }
    else if (c == 1 || c == 2) && open { Some(ProtocolError::UnfinishedMessage) }
    else { None }
}

pub open spec fn control(op: Opcode) -> bool {
    op == Opcode::Close || op == Opcode::Ping || op == Opcode::Pong
}

pub open spec fn second_error(x: u8, role: Role, op: Opcode) -> Option<ProtocolError> {
    if role == Role::Server && x & 128u8 == 0 { Some(ProtocolError::Unmasked) }
    else if role == Role::Client && x & 128u8 != 0 { Some(ProtocolError::Masked) }
    else if control(op) && x & 127u8 > 125 { Some(ProtocolError::ControlTooLong) }
    else { None }
}

pub open spec fn charge(op: Opcode, size: usize, n: u64) -> int {
    if control(op) { size as int } else if op == Opcode::Continuation { size + n } else { n as int }
}

pub open spec fn length_error(short: u8, n: u64, op: Opcode, size: usize, limits: (usize, usize)) -> Option<ProtocolError> {
    if n >= 9223372036854775808 { Some(ProtocolError::LengthOverflow) }
    else if (short == 126 && n < 126) || (short == 127 && n < 65536) { Some(ProtocolError::NonMinimalLength) }
    else if n > usize::MAX || (!control(op) && n > limits.0) { Some(ProtocolError::FrameTooBig) }
    else if charge(op, size, n) > limits.1 { Some(ProtocolError::MessageTooBig) }
    else { None }
}

pub type Decision = Result<Option<Frame>, ProtocolError>;

// A length can fail before the four key bytes arrive. No test reads past h.
#[verifier::opaque]
pub(crate) open spec fn decide(h: Seq<u8>, role: Role, open: bool, size: usize, limits: (usize, usize)) -> Decision {
    let op = match h[0] & 15u8 {
        0 => Opcode::Continuation, 1 => Opcode::Text, 2 => Opcode::Binary,
        8 => Opcode::Close, 9 => Opcode::Ping, _ => Opcode::Pong,
    };
    if let Some(e) = first_error(h[0], open) { Err(e) }
    else if h.len() < 2 { Ok(None) }
    else if let Some(e) = second_error(h[1], role, op) { Err(e) }
    else if h.len() < at(h) { Ok(None) }
    else if let Some(e) = length_error(h[1] & 127u8, length(h), op, size, limits) { Err(e) }
    else if h.len() < end(h, role) { Ok(None) }
    else {
        let i = at(h);
        Ok(Some(Frame { fin: h[0] & 128u8 != 0, opcode: op, length: length(h) as usize, received: 0,
            key: if role == Role::Server { Some([h[i], h[i+1], h[i+2], h[i+3]]) } else { None } }))
    }
}

pub(crate) open spec fn charged(d: Decision, size: usize) -> usize {
    match d { Ok(Some(f)) => charge(f.opcode, size, f.length as u64) as usize, _ => size }
}

// Keep the first non-pending result, including its logical byte count on error.
#[verifier::opaque]
pub(crate) open spec fn scan(h: Seq<u8>, w: Seq<u8>, role: Role, open: bool, size: usize, limits: (usize, usize)) -> (int, Decision)
    decreases w.len(),
{
    if w.len() == 0 { (0, Ok(None)) } else {
        let prev = scan(h, w.drop_last(), role, open, size, limits);
        if prev.1 == Ok(None::<Frame>) { (w.len() as int, decide(h + w, role, open, size, limits)) } else { prev }
    }
}

pub(crate) proof fn next(h: Seq<u8>, w: Seq<u8>, n: int, role: Role, open: bool, size: usize, limits: (usize, usize))
    requires 0 < n <= w.len(), scan(h, w.take(n-1), role, open, size, limits) == (n-1, Ok(None::<Frame>)),
    ensures ({
        let d = decide(h + w.take(n), role, open, size, limits);
        &&& scan(h, w.take(n), role, open, size, limits) == (n, d)
        &&& d != Ok(None::<Frame>) ==> scan(h, w, role, open, size, limits) == (n, d)
    }),
    decreases w.len(),
{
    reveal(scan);
    assert(w.take(n).drop_last() =~= w.take(n-1));
    if n < w.len() {
        assert(w.drop_last().take(n-1) =~= w.take(n-1));
        assert(w.drop_last().take(n) =~= w.take(n));
        next(h, w.drop_last(), n, role, open, size, limits);
    } else { assert(w.take(n) =~= w); }
}

// For this admitted header all proper prefixes wait, including each partial key.
pub(crate) proof fn short_data(w: Seq<u8>, size: usize, limits: (usize, usize))
    requires w.len() >= 6, w[0] == 129 || w[0] == 130, w[1] & 128u8 != 0,
        (w[1] & 127u8) < 126, (w[1] & 127u8) <= limits.0, (w[1] & 127u8) <= limits.1,
    ensures scan(Seq::<u8>::empty(), w, Role::Server, false, size, limits) == (6int, Ok(Some(Frame {
        fin: true, opcode: if w[0] == 129 { Opcode::Text } else { Opcode::Binary },
        length: (w[1] & 127u8) as usize, received: 0, key: Some([w[2], w[3], w[4], w[5]]),
    }))),
{
    reveal(decide);
    reveal(scan);
    data_bits(w[0]);
    let h = Seq::<u8>::empty();
    assert forall|i: int| 0 < i <= 6 implies #[trigger] decide(h + w.take(i), Role::Server, false, size, limits) ==
        if i < 6 { Ok(None::<Frame>) } else { Ok(Some(Frame {
            fin: true, opcode: if w[0] == 129 { Opcode::Text } else { Opcode::Binary },
            length: (w[1] & 127u8) as usize, received: 0, key: Some([w[2], w[3], w[4], w[5]]),
        })) } by {
        assert((h+w.take(i))[0] == w[0]);
        if i >= 2 { assert((h+w.take(i))[1] == w[1]); }
        if i == 6 {
            assert forall|j: int| 2 <= j < 6 implies #[trigger] (h+w.take(i))[j] == w[j] by {}
        }
    }
    assert(w.take(0) =~= h);
    next(h, w, 1, Role::Server, false, size, limits);
    next(h, w, 2, Role::Server, false, size, limits);
    next(h, w, 3, Role::Server, false, size, limits);
    next(h, w, 4, Role::Server, false, size, limits);
    next(h, w, 5, Role::Server, false, size, limits);
    next(h, w, 6, Role::Server, false, size, limits);
}

pub(crate) proof fn prefixes(h: Seq<u8>, w: Seq<u8>, role: Role, open: bool, size: usize, limits: (usize, usize))
    ensures ({
        let (n,d) = scan(h, w, role, open, size, limits);
        &&& 0 <= n <= w.len()
        &&& d == Ok(None::<Frame>) ==> n == w.len()
        &&& n == 0 ==> d == Ok(None::<Frame>)
        &&& n > 0 ==> d == decide(h + w.take(n), role, open, size, limits)
        &&& forall|i: int| 0 < i < n ==> #[trigger] decide(h + w.take(i), role, open, size, limits) == Ok(None::<Frame>)
    }),
    decreases w.len(),
{
    reveal(scan);
    if w.len() > 0 {
        let a = w.drop_last();
        prefixes(h, a, role, open, size, limits);
        let (n,d) = scan(h, a, role, open, size, limits);
        assert(w.take(w.len() as int) =~= w);
        assert(w.take(n) =~= a.take(n));
        assert forall|i: int| 0 < i < n implies #[trigger] decide(h + w.take(i), role, open, size, limits) == Ok(None::<Frame>) by {
            assert(w.take(i) =~= a.take(i));
        }
    }
}

pub(crate) proof fn split(h: Seq<u8>, a: Seq<u8>, b: Seq<u8>, role: Role, open: bool, size: usize, limits: (usize, usize))
    ensures ({
        let first = scan(h, a, role, open, size, limits);
        let (n,d) = scan(h + a, b, role, open, size, limits);
        scan(h, a+b, role, open, size, limits) == if first.1 == Ok(None::<Frame>) { (a.len()+n,d) } else { first }
    }),
    decreases b.len(),
{
    reveal(scan);
    if b.len() == 0 {
        assert(a+b =~= a);
        prefixes(h, a, role, open, size, limits);
    } else {
        split(h, a, b.drop_last(), role, open, size, limits);
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert(h+(a+b) =~= (h+a)+b);
    }
}

pub proof fn data_bits(x: u8)
    requires x == 129 || x == 130,
    ensures (x & 112u8) == 0, (x & 128u8) == 128,
        (x & 15u8) == (if x == 129 { 1u8 } else { 2u8 }),
{
    assert((x & 112u8) == 0 && (x & 128u8) == 128 &&
        (x & 15u8) == (if x == 129 { 1u8 } else { 2u8 })) by(bit_vector)
        requires x == 129 || x == 130;
}

pub proof fn same_network(a: Seq<u8>, b: Seq<u8>, i: int)
    requires 2 <= i <= a.len(), i <= b.len(),
        forall|j: int| 0 <= j < i ==> #[trigger] a[j] == b[j],
    ensures network(a, i) == network(b, i),
    decreases i,
{
    reveal_with_fuel(network, 2);
    if i > 2 {
        assert(a[i - 1] == b[i - 1]);
        same_network(a, b, i - 1);
        assert(network(a, i) == ((network(a, i - 1) << 8) | a[i - 1] as u64));
        assert(network(b, i) == ((network(b, i - 1) << 8) | b[i - 1] as u64));
    }
}

pub open spec fn masked(b: Seq<u8>, key: [u8; 4], offset: int) -> Seq<u8> {
    Seq::new(b.len(), |i: int| b[i] ^ key@[(offset + i) % 4])
}

// Whole words before a cut leave the phase of the rest alone.
pub proof fn cut(b: Seq<u8>, key: [u8; 4], at: int)
    requires 0 <= at <= b.len(), at % 4 == 0,
    ensures masked(b.take(at), key, 0) == masked(b, key, 0).take(at),
        masked(b.skip(at), key, 0) == masked(b, key, 0).skip(at),
        masked(b, key, 0) == masked(b.take(at), key, 0) + masked(b.skip(at), key, 0),
{
    let all = masked(b, key, 0);
    assert(masked(b.take(at), key, 0) =~= all.take(at));
    assert(masked(b.skip(at), key, 0) =~= all.skip(at));
    assert(all =~= all.take(at) + all.skip(at));
}
}
