use super::*;
use encode::{header, literal, promoted, reference, representation, sent};

verus! {
pub(super) proof fn next_cost(fs: Seq<Field>, i: int)
    requires 0 <= i < fs.len(),
    ensures size(fs.take(i)) + cost(fs[i]) == size(fs.take(i + 1)) <= size(fs),
    decreases fs.len() - i,
{
    assert(fs.take(i + 1).drop_last() =~= fs.take(i));
    assert(fs.take(i + 1).last() == fs[i]);
    reveal_with_fuel(size, 2);
    if i + 1 < fs.len() {
        next_cost(fs, i + 1);
    } else {
        assert(fs.take(i + 1) =~= fs);
    }
}

// Isolate multiplication by the two place values from the sequence proof.
proof fn places(a: nat, b: nat)
    ensures a * weight(1) == a, b * weight(2) == 128 * b,
{
    assert(weight(1) == 1 && weight(2) == 128) by (compute);
    assert(a * weight(1) == a && b * weight(2) == 128 * b) by (nonlinear_arith)
        requires weight(1) == 1, weight(2) == 128;
}

// Only the two masks and disjoint tags used by the encoder are needed.
proof fn prefix(tag: u8, mask: u8, n: usize, tail: Seq<u8>)
    requires n <= 8192, mask == 15 || mask == 127, tag & mask == 0,
    ensures
        parsed(header(tag, mask, n) + tail, mask) == Some((n, header(tag, mask, n).len() as usize)),
        (header(tag, mask, n) + tail).skip(header(tag, mask, n).len() as int) == tail,
        tag <= (header(tag, mask, n) + tail)[0] <= tag + mask,
{
    let h = header(tag, mask, n);
    let s = h + tail;
    assert(s.skip(h.len() as int) =~= tail);
    let x = if n < mask { n as u8 } else { mask };
    assert(s[0] == tag | x);
    assert((mask == 15u8 || mask == 127u8) && tag & mask == 0u8 && x <= mask ==>
        (tag | x) & mask == x && tag <= (tag | x) && (tag | x) as u16 <= tag as u16 + mask as u16)
        by (bit_vector);
    if n >= mask {
        let r = (n - mask) as usize;
        reveal_with_fuel(digits, 3);
        places((s[1] & 127u8) as nat, if r < 128 { 0nat } else { (s[2] & 127u8) as nat });
        assert(n == mask + r && n <= usize::MAX);
        assert(s.len() >= 2);
        if r < 128 {
            assert(s[1] == r as u8);
            assert(r < 128usize ==> (r as u8 & 127u8) as usize == r) by (bit_vector);
            assert(s[1] < 128);
            assert(mask + (s[1] & 127u8) as nat * weight(1) == n);
            assert(digits(s, 1, mask as nat) == Some((n, 2usize)));
        } else {
            assert(s[1] == 128u8 | r as u8 && s[2] == (r >> 7) as u8);
            assert(r <= 8192usize ==> (128u8 | r as u8) >= 128u8 && ((r >> 7) as u8) < 128u8 &&
                ((128u8 | r as u8) & 127u8) as u32 + 128u32 * (((r >> 7) as u8 & 127u8) as u32) == r as u32)
                by (bit_vector);
            assert(s[1] >= 128 && s[2] < 128);
            assert((s[1] & 127u8) as nat + 128 * (s[2] & 127u8) as nat == r);
            let mid = mask as nat + (s[1] & 127u8) as nat * weight(1);
            assert(mid + (s[2] & 127u8) as nat * weight(2) == n);
            assert(s.len() >= 3);
            assert(digits(s, 2, mid) == Some((n, 3usize)));
            assert(digits(s, 1, mask as nat) == Some((n, 3usize)));
        }
    }
}

proof fn raw(tree: bits::Tree, data: Seq<u8>, tail: Seq<u8>, room: nat)
    requires data.len() <= room <= 8192,
    ensures decode::text(tree, literal(data) + tail, room) == Some((data, tail)),
{
    reveal(decode::text);
    let n = data.len() as usize;
    let s = literal(data) + tail;
    assert(s =~= header(0, 127, n) + (data + tail));
    assert(0u8 & 127u8 == 0u8) by (bit_vector);
    prefix(0, 127, n, data + tail);
    assert(header(0, 127, n).len() <= 3);
    let b = s[0];
    assert(b <= 127u8 ==> b & 128u8 == 0u8) by (bit_vector);
    assert((data + tail).take(n as int) =~= data);
    assert((data + tail).skip(n as int) =~= tail);
}

spec fn normalized(f: Field) -> Field {
    Field { name: f.name, value: f.value, sensitive: promoted(f) }
}

// With an empty table the instruction cannot depend on a dynamic entry.
proof fn one(t: decode::Fixed, tree: bits::Tree, f: Field, b: Seq<u8>, tail: Seq<u8>, room: nat)
    requires representation(t, f, promoted(f), b), f.name@.len() + f.value@.len() <= room <= 8192,
    ensures
        (b + tail)[0] < 32 || (b + tail)[0] >= 128,
        instruction(t, tree, Seq::empty(), b + tail, room, normalized(f), tail),
{
    let tag = if promoted(f) { 16u8 } else { 0u8 };
    assert((tag == 0u8 || tag == 16u8) ==> tag & 15u8 == 0u8) by (bit_vector);
    let s = b + tail;
    let value = literal(f.value@) + tail;
    raw(tree, f.value@, tail, (room - f.name@.len()) as nat);
    if b == header(tag, 15, 0) + literal(f.name@) + literal(f.value@) {
        assert(s =~= header(tag, 15, 0) + (literal(f.name@) + value));
        prefix(tag, 15, 0, literal(f.name@) + value);
        raw(tree, f.name@, value, room);
    } else {
        let i = choose|i: usize| reference(t, f, promoted(f), b, i);
        if b == header(tag, 15, i) + literal(f.value@) {
            assert(s =~= header(tag, 15, i) + value);
            prefix(tag, 15, i, value);
        } else {
            assert(b =~= header(128, 127, i));
            assert(128u8 & 127u8 == 0u8) by (bit_vector);
            prefix(128, 127, i, tail);
        }
    }
}

// The encoder appends at the back; the decoder needs the split at the front.
proof fn peel(t: decode::Fixed, fs: Seq<Field>, s: Seq<u8>)
    requires sent(t, fs, s), fs.len() > 0,
    ensures exists|b: Seq<u8>, rest: Seq<u8>| s == #[trigger] (b + rest) &&
        representation(t, fs[0], promoted(fs[0]), b) && sent(t, fs.drop_first(), rest),
    decreases fs.len(),
{
    let (prior, last) = choose|prior: Seq<u8>, last: Seq<u8>| s == #[trigger] (prior + last) &&
        sent(t, fs.drop_last(), prior) && representation(t, fs.last(), promoted(fs.last()), last);
    if fs.len() == 1 {
        assert(fs.last() == fs[0]);
        assert(fs.drop_first() =~= fs.drop_last());
        assert(s =~= last + prior);
    } else {
        let front = fs.drop_last();
        peel(t, front, prior);
        let (b, r) = choose|b: Seq<u8>, r: Seq<u8>| prior == #[trigger] (b + r) &&
            representation(t, front[0], promoted(front[0]), b) && sent(t, front.drop_first(), r);
        assert(front[0] == fs[0]);
        assert(front.drop_first() =~= fs.drop_first().drop_last());
        assert(fs.drop_first().last() == fs.last());
        assert(sent(t, fs.drop_first(), r + last)) by { reveal_with_fuel(sent, 2); }
        assert(s =~= b + (r + last));
    }
}

// Several inputs can have the same wire (in particular, before and after
// promotion). Keep every possible source list, not just one witness.
pub(super) open spec fn candidate(t: decode::Fixed, block: Block, input: Seq<u8>, fs: Seq<Field>) -> bool {
    input.len() <= 65536 && decode::bounded(fs, block) && sent(t, fs, input)
}

#[verifier::opaque]
pub(super) open spec fn needed(t: decode::Fixed, block: Block, input: Seq<u8>) -> bool {
    exists|fs: Seq<Field>| candidate(t, block, input, fs)
}

pub(super) open spec fn agrees(fs: Seq<Field>, out: Seq<Field>) -> bool {
    &&& out.len() <= fs.len()
    &&& forall|i: int| 0 <= i < out.len() ==> {
        (#[trigger] out[i]).name@ == fs[i].name@ && out[i].value@ == fs[i].value@ && out[i].sensitive == promoted(fs[i])
    }
}

// The produced prefix agrees, its exact charge is known and the remaining
// bytes still encode precisely the untouched suffix.
pub(super) open spec fn progress(t: decode::Fixed, fs: Seq<Field>, out: Seq<Field>, s: Seq<u8>) -> bool {
    &&& agrees(fs, out)
    &&& size(out) == size(fs.take(out.len() as int))
    &&& sent(t, fs.skip(out.len() as int), s)
}

#[verifier::opaque]
pub(super) open spec fn track(t: decode::Fixed, block: Block, input: Seq<u8>, out: Seq<Field>, s: Seq<u8>) -> bool {
    forall|fs: Seq<Field>| #[trigger] candidate(t, block, input, fs) ==> progress(t, fs, out, s)
}

pub(super) open spec fn expected(t: decode::Fixed, tree: bits::Tree, block: Block, out: Seq<Field>, s: Seq<u8>,
    f: Field, rest: Seq<u8>) -> bool {
    &&& out.len() < 100
    &&& size(out) + cost(f) <= decode::budget(block)
    &&& cost(f) <= 8224
    &&& s[0] < 32 || s[0] >= 128
    &&& instruction(t, tree, Seq::empty(), s, allowance(block, out), f, rest)
}

proof fn next(t: decode::Fixed, tree: bits::Tree, block: Block, fs: Seq<Field>, out: Seq<Field>, s: Seq<u8>)
    requires decode::bounded(fs, block), progress(t, fs, out, s), s.len() > 0,
    ensures out.len() < fs.len(), exists|rest: Seq<u8>|
        #[trigger] expected(t, tree, block, out, s, normalized(fs[out.len() as int]), rest) &&
        sent(t, fs.skip(out.len() as int + 1), rest),
{
    let i = out.len() as int;
    let todo = fs.skip(i);
    assert(todo.len() > 0);
    next_cost(fs, i);
    assert(todo[0] == fs[i]);
    assert(todo.drop_first() =~= fs.skip(i + 1));
    peel(t, todo, s);
    let (b, rest) = choose|b: Seq<u8>, rest: Seq<u8>| s == #[trigger] (b + rest) &&
        representation(t, todo[0], promoted(todo[0]), b) && sent(t, todo.drop_first(), rest);
    one(t, tree, fs[i], b, rest, allowance(block, out));
    assert(expected(t, tree, block, out, s, normalized(fs[i]), rest));
}

pub(super) proof fn start(t: decode::Fixed, tree: bits::Tree, block: Block, input: Seq<u8>, cap: usize)
    ensures track(t, block, input, Seq::empty(), input),
        needed(t, block, input) ==> input.len() <= 65536 && leading(input, cap, 0) == Some((input, cap)),
{
    reveal(track);
    reveal(needed);
    let empty = Seq::<Field>::empty();
    assert forall|fs: Seq<Field>| #[trigger] candidate(t, block, input, fs) implies
        progress(t, fs, empty, input) by {
        assert(fs.take(0) =~= empty);
        assert(fs.skip(0) =~= fs);
    }
    if needed(t, block, input) && input.len() > 0 {
        let fs = choose|fs: Seq<Field>| candidate(t, block, input, fs);
        next(t, tree, block, fs, empty, input);
        let tag = input[0];
        assert((tag < 32u8 || tag >= 128u8) ==> tag & 224u8 != 32u8) by (bit_vector);
    }
}

pub(super) proof fn ready(t: decode::Fixed, tree: bits::Tree, block: Block, input: Seq<u8>, out: Seq<Field>, s: Seq<u8>)
    requires track(t, block, input, out, s), needed(t, block, input), s.len() > 0,
    ensures exists|f: Field, rest: Seq<u8>| expected(t, tree, block, out, s, f, rest),
{
    reveal(track);
    reveal(needed);
    let fs = choose|fs: Seq<Field>| candidate(t, block, input, fs);
    next(t, tree, block, fs, out, s);
}

// At a static index both tables give the same answer. Raw names and
// values use the same deterministic text parser and the same allowance.
proof fn unique(t: decode::Fixed, tree: bits::Tree, table: Seq<Field>, s: Seq<u8>, room: nat,
    f: Field, rest: Seq<u8>, g: Field, tail: Seq<u8>)
    requires instruction(t, tree, Seq::empty(), s, room, f, rest),
        instruction(t, tree, table, s, room, g, tail),
    ensures f.name@ == g.name@, f.value@ == g.value@, f.sensitive == g.sensitive, rest == tail,
{
    let mask = if s[0] >= 128 { 127u8 } else if s[0] >= 64 { 63u8 } else { 15u8 };
    let index = parsed(s, mask).unwrap().0;
    assert(index <= 61);
    assert(resolve(t, Seq::empty(), index) == resolve(t, table, index));
}

pub(super) proof fn advance(t: decode::Fixed, tree: bits::Tree, block: Block, input: Seq<u8>,
    out: Seq<Field>, table: Seq<Field>, s: Seq<u8>, rest: Seq<u8>)
    requires out.len() > 0, s.len() > 0, track(t, block, input, out.drop_last(), s),
        instruction(t, tree, table, s, allowance(block, out.drop_last()), out.last(), rest),
    ensures track(t, block, input, out, rest),
{
    reveal(track);
    let prior = out.drop_last();
    let i = prior.len() as int;
    assert forall|fs: Seq<Field>| #[trigger] candidate(t, block, input, fs) implies
        progress(t, fs, out, rest) by {
        next(t, tree, block, fs, prior, s);
        let f = normalized(fs[i]);
        let tail = choose|tail: Seq<u8>| #[trigger] expected(t, tree, block, prior, s, f, tail) &&
            sent(t, fs.skip(i + 1), tail);
        unique(t, tree, table, s, allowance(block, prior), f, tail, out.last(), rest);
        next_cost(fs, i);
        reveal_with_fuel(size, 2);
        assert forall|j: int| 0 <= j < out.len() implies
            (#[trigger] out[j]).name@ == fs[j].name@ && out[j].value@ == fs[j].value@ &&
                out[j].sensitive == promoted(fs[j]) by {
            if j < i { assert(out[j] == prior[j]); } else { assert(out[j] == out.last()); }
        }
    }
}

proof fn finish(t: decode::Fixed, block: Block, input: Seq<u8>, fs: Seq<Field>, out: Seq<Field>)
    requires candidate(t, block, input, fs), track(t, block, input, out, Seq::empty()),
    ensures out.len() == fs.len(), agrees(fs, out),
{
    reveal(track);
    let todo = fs.skip(out.len() as int);
    assert(sent(t, todo, Seq::empty()));
    if todo.len() > 0 { peel(t, todo, Seq::empty()); }
}

// The decoder may already hold any valid dynamic table, at any legal limit.
fn round_trip(d: &mut decode::Decoder, send: Block, receive: Block, fs: &[Field],
    t: &decode::Fixed, tree: &bits::Tree) -> (out: Vec<Field>)
    requires decode::valid(*old(d)), old(d).failure.is_none(),
        decode::bounded(fs@, send), decode::bounded(fs@, receive),
    ensures out.len() == fs.len(), agrees(fs@, out@), decode::unchanged(*final(d), *old(d)),
{
    let bytes = encode::encode(send, fs, t).unwrap();
    proof {
        reveal(needed);
        assert(candidate(*t, receive, bytes@, fs@));
        assert(needed(*t, receive, bytes@));
    }
    let out = d.block(receive, &bytes, t, tree).unwrap();
    proof { finish(*t, receive, bytes@, fs@, out@); }
    out
}

fn fresh(block: Block, fs: &[Field], t: &decode::Fixed, tree: &bits::Tree) -> (out: Vec<Field>)
    requires decode::bounded(fs@, block),
    ensures out.len() == fs.len(), agrees(fs@, out@),
{
    let mut d = decode::Decoder::new();
    round_trip(&mut d, block, block, fs, t, tree)
}
}
