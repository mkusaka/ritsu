use super::bounds::{size, Field};
use super::line::*;
use super::number::*;
use vstd::prelude::*;

verus! {
pub open spec fn bounded(fs: Seq<Field>, limit: usize) -> bool {
    fs.len() <= 100 && size(fs) <= limit &&
    forall|i:int| 0 <= i < fs.len() ==> len(item(#[trigger] fs[i])) <= 8192
}

pub proof fn prefix_size(fs: Seq<Field>, i: int)
    requires 0 <= i <= fs.len(),
    ensures size(fs.take(i)) <= size(fs),
    decreases fs.len() - i,
{
    if i == fs.len() { assert(fs.take(i) =~= fs); }
    else {
        prefix_size(fs.drop_last(), i);
        assert(fs.take(i) =~= fs.drop_last().take(i));
    }
}

pub open spec fn literal(f: Item) -> Bytes {
    prefix(if f.2 { 48 } else { 32 }, 7, f.0.len()) + f.0 + prefix(0, 127, f.1.len()) + f.1
}

pub open spec fn indexed(t: Seq<Entry>, f: Item, i: int) -> bool {
    0 <= i < t.len() && !f.2 && t[i].0@ == f.0 && t[i].1@ == f.1
}

pub open spec fn emitted(t: Seq<Entry>, f: Item, w: Bytes) -> bool {
    w == literal(f) || (exists|i: int| #[trigger] indexed(t, f, i) && w == prefix(192, 63, i as nat))
}

proof fn prefix_inverse(tag: u8, mask: u8, n: nat, rest: Bytes)
    requires tag + mask <= 255, n <= 8192,
    ensures ({
        let p = prefix(tag, mask, n);
        1 <= p.len() <= 3 && tag <= p[0] <= tag + mask &&
        read(p + rest, tag, mask) == Some((n, p.len()))
    }),
{
    let p = prefix(tag, mask, n);
    let w = p + rest;
    reveal_with_fuel(digits, 3);
    if n >= mask {
        assert(w.skip(1)[0] == p[1]);
        if n >= mask + 128 {
            assert(w.skip(1).skip(1)[0] == p[2]);
            assert((n-mask)%128 + 128*((n-mask)/128) == n-mask);
        }
    }
}

proof fn string_inverse(tag: u8, mask: u8, data: Bytes, rest: Bytes)
    requires tag + mask <= 255, data.len() <= 8192,
    ensures ({
        let w = prefix(tag, mask, data.len()) + data + rest;
        w.len() > 0 && tag <= w[0] <= tag + mask && plain(w, tag, mask) == Some((data, rest))
    }),
{
    prefix_inverse(tag, mask, data.len(), data + rest);
    let p = prefix(tag, mask, data.len());
    let w = p + data + rest;
    assert(w =~= p + (data + rest));
    assert(w.subrange(p.len() as int, (p.len()+data.len()) as int) =~= data);
    assert(w.skip((p.len()+data.len()) as int) =~= rest);
}

pub proof fn line_inverse(t: Seq<Entry>, f: Item, w: Bytes, rest: Bytes)
    requires t.len() == 99, len(f) <= 8192, emitted(t, f, w),
    ensures raw(t, w+rest) == Some((f,rest)), w.len() > 0,
        f.2 ==> 48 <= w[0] <= 55,
{
    if w == literal(f) {
        let tag = if f.2 { 48u8 } else { 32u8 };
        let v = prefix(0, 127, f.1.len()) + f.1 + rest;
        string_inverse(0, 127, f.1, rest);
        string_inverse(tag, 7, f.0, v);
        assert(w + rest =~= prefix(tag, 7, f.0.len()) + f.0 + v);
    } else {
        let i = choose|i: int| #[trigger] indexed(t, f, i) && w == prefix(192, 63, i as nat);
        prefix_inverse(192, 63, i as nat, rest);
        assert((w+rest).skip(w.len() as int) =~= rest);
    }
}

// A complete sequence of raw or indexed lines, with an arbitrary unconsumed suffix.
pub open spec fn fits(t: Seq<Entry>, w: Bytes, fs: Seq<Field>, tail: Bytes, room: int) -> bool
    decreases fs.len(),
{
    if fs.len() == 0 { w == tail && room >= 0 }
    else {
        let f = item(fs[0]);
        let r = raw(t,w);
        r.is_some() && r.unwrap().0 == f && r.unwrap().1.len() < w.len() &&
        len(f) <= 8192 && len(f) + 32 <= room &&
        fits(t, r.unwrap().1, fs.skip(1), tail, room-len(f)-32)
    }
}

pub proof fn join(t: Seq<Entry>, w: Bytes, fs: Seq<Field>, mid: Bytes, f: Field, tail: Bytes, room: int)
    requires fits(t,w,fs,mid,room), raw(t,mid) == Some((item(f),tail)),
        tail.len() < mid.len(), len(item(f)) <= 8192,
    ensures fits(t,w,fs.push(f),tail,room+len(item(f))+32),
    decreases fs.len(),
{
    reveal_with_fuel(fits, 2);
    if fs.len() > 0 {
        assert(fs.push(f).skip(1) =~= fs.skip(1).push(f));
        join(t,raw(t,w).unwrap().1,fs.skip(1),mid,f,tail,room-len(item(fs[0]))-32);
    } else {
        assert(fs.push(f).skip(1) =~= Seq::<Field>::empty());
    }
}

pub proof fn more_room(t: Seq<Entry>, w: Bytes, fs: Seq<Field>, a: int, b: int)
    requires fits(t,w,fs,Seq::empty(),a), a <= b,
    ensures fits(t,w,fs,Seq::empty(),b),
    decreases fs.len(),
{
    if fs.len() > 0 {
        let debit = len(item(fs[0])) + 32;
        more_room(t,raw(t,w).unwrap().1,fs.skip(1),a-debit,b-debit);
    }
}

pub open spec fn certificate(t: Seq<Entry>, w: Bytes, fs: Seq<Field>, room: usize) -> bool {
    2 <= w.len() <= 65536 && w[0] == 0 && w[1] == 0 && fs.len() <= 100 &&
    fits(t,w.skip(2),fs,Seq::empty(),room as int)
}

// Each step has a strictly later byte boundary in the original section.
pub open spec fn offsets(t: Seq<Entry>, input: Bytes, done: Seq<Field>, end: int, cuts: Seq<int>) -> bool {
    cuts.len() == done.len()+1 && 2 <= cuts[0] <= 11 && cuts[done.len() as int] == end &&
    forall|i:int| #![trigger cuts[i]] 0 <= i < done.len() ==> 2 <= cuts[i] < cuts[i+1] <= end &&
        resolves(t,input.skip(cuts[i]),item(done[i]))
}

pub open spec fn traced(t: Seq<Entry>, input: Bytes, done: Seq<Field>, end: int) -> bool {
    exists|cuts: Seq<int>| #[trigger] offsets(t,input,done,end,cuts)
}

pub proof fn begin(t: Seq<Entry>, input: Bytes, done: Seq<Field>, end: int)
    requires done.len() == 0, 2 <= end <= 11,
    ensures traced(t,input,done,end),
{
    assert(offsets(t,input,done,end,seq![end]));
}

pub proof fn record(t: Seq<Entry>, input: Bytes, done: Seq<Field>, w: Bytes, f: Field, tail: Bytes)
    requires traced(t,input,done,input.len()-w.len()), w.len() + 2 <= input.len(),
        w == input.skip(input.len()-w.len()), resolves(t,w,item(f)), tail.len() < w.len(),
    ensures traced(t,input,done.push(f),input.len()-tail.len()),
{
    let start = input.len()-w.len();
    let end = input.len()-tail.len();
    let prev = choose|cuts: Seq<int>| #[trigger] offsets(t,input,done,start,cuts);
    let cuts = prev.push(end);
    assert forall|i:int| #![trigger cuts[i]] 0 <= i < done.len()+1 implies
        2 <= cuts[i] < cuts[i+1] <= end &&
        resolves(t,input.skip(cuts[i]),item(done.push(f)[i])) by {
        if i < done.len() {
            assert(cuts[i] == prev[i] && cuts[i+1] == prev[i+1]);
            assert(resolves(t,input.skip(prev[i]),item(done[i])));
        } else {
            assert(cuts[i] == start && cuts[i+1] == end);
            assert(item(done.push(f)[i]) == item(f));
        }
    }
    assert(offsets(t,input,done.push(f),end,cuts));
}

pub open spec fn progress(t: Seq<Entry>, done: Seq<Field>, fs: Seq<Field>, w: Bytes, room: int) -> bool {
    done.len() <= fs.len() && same(done,fs.take(done.len() as int)) &&
    fits(t,w,fs.skip(done.len() as int),Seq::empty(),room)
}

pub proof fn advance_field(t: Seq<Entry>, done: Seq<Field>, fs: Seq<Field>, w: Bytes, room: int, f: Field, tail: Bytes)
    requires progress(t,done,fs,w,room), w.len() > 0, raw(t,w) == Some((item(f),tail)),
    ensures progress(t,done.push(f),fs,tail,room-len(item(f))-32),
{
    let i = done.len() as int;
    let rest = fs.skip(i);
    assert(rest.len() > 0);
    assert(rest.skip(1) =~= fs.skip(i+1));
    assert(item(f) == item(fs[i]));
    assert forall|j:int| #![auto] 0 <= j <= i implies item(done.push(f)[j]) == item(fs.take(i+1)[j]) by {
        if j < i { assert(item(done[j]) == item(fs.take(i)[j])); }
    }
}

pub open spec fn same(a: Seq<Field>, b: Seq<Field>) -> bool {
    a.len() == b.len() && forall|i:int| #![auto] 0 <= i < a.len() ==> item(a[i]) == item(b[i])
}
}
