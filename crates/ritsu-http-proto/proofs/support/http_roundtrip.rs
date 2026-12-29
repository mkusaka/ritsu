//! Compose the checked serializer and the byte refinement of Head::read_head.
use super::{Limits, ParseError, collect, packed, outgoing};
use super::checked::{clean, Line, LineStep, BodyLength, length_line, render};
use super::scan::{Cursor, byte, empty_line, finish_line, split_head, walk, width};
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};

verus! {
type Pair = (Seq<u8>,Seq<u8>);
type Start<T> = spec_fn(Seq<u8>)->Result<T,ParseError>;

spec fn admissible(p: Pair, l: Limits) -> bool {
    &&& packed::token(p.0) && collect::text_value(p.1)
    &&& p.0.len()+2+p.1.len() <= l.header_line
    &&& p.0.len()+14+p.1.len() <= u32::MAX
}
spec fn line(p: Pair) -> Seq<u8> { p.0 + seq![58u8,32u8] + p.1 }
spec fn normal(p: Pair) -> Pair { (p.0, packed::stripped(p.1)) }
spec fn normalized(ps: Seq<Pair>) -> Seq<Pair>
    decreases ps.len(),
{
    if ps.len()==0 { Seq::empty() } else { seq![normal(ps[0])] + normalized(ps.skip(1)) }
}

proof fn trimmed_text(v:Seq<u8>)
    requires collect::text_value(v),
    ensures collect::text_value(packed::stripped(v)), packed::discarded(v) >= 0,
        packed::left(v).len() <= v.len(),
    decreases v.len(),
{
    if v.len()>0 && (v[0]==32 || v[0]==9) {
        assert forall|i:int| 0 <= i < v.skip(1).len() implies v.skip(1)[i]==9 || (v.skip(1)[i]>=32 && v.skip(1)[i]!=127) by {
            assert(v.skip(1)[i] == v[i+1]);
        }
        trimmed_text(v.skip(1));
    } else { right_text(v); }
}
proof fn right_text(v:Seq<u8>)
    requires collect::text_value(v),
    ensures collect::text_value(packed::right(v)), packed::right(v).len() <= v.len(),
    decreases v.len(),
{
    if v.len()>0 && (v.last()==32 || v.last()==9) {
        assert forall|i:int| 0 <= i < v.drop_last().len() implies v.drop_last()[i]==9 || (v.drop_last()[i]>=32 && v.drop_last()[i]!=127) by {
            assert(v.drop_last()[i] == v[i]);
        }
        right_text(v.drop_last());
    }
}
proof fn field(p:Pair, l:Limits, n:int)
    requires admissible(p,l), n < l.headers,
    ensures clean(line(p)), collect::decision(line(p),n,l.headers)==Ok(normal(p)),
        0 <= collect::size(line(p)) <= line(p).len()+12,
{
    reveal(collect::decision);
    let b = line(p);
    let i = p.0.len() as int;
    assert forall|j:int| 0 <= j < b.len() implies b[j]!=13 && b[j]!=10 by {
        if j < i { assert(b[j] == p.0[j]); assert(packed::tchar(p.0[j])); }
        if j >= i+2 { assert(b[j] == p.1[j-i-2]); }
    }
    assert forall|j:int| 0 <= j < i implies b[j]!=58 by {
        assert(b[j]==p.0[j]); assert(packed::tchar(p.0[j]));
    }
    assert(b[i]==58);
    collect::unique(b,i);
    assert(b.take(i) =~= p.0);
    assert(b[0]==p.0[0] && b[i-1]==p.0[i-1]);
    assert(packed::tchar(p.0[0]) && packed::tchar(p.0[i-1]));
    assert(b.skip(i+1)[0]==32 && b.skip(i+1).skip(1) =~= p.1);
    trimmed_text(b.skip(i+1));
    assert(packed::left(b.skip(i+1)) == packed::left(p.1));
    assert(packed::stripped(b.skip(i+1)) == packed::stripped(p.1));
}

proof fn content<T>(s:Cursor<T>, b:Seq<u8>, l:Limits, skip:bool, f:Start<T>)
    requires clean(b), s.line==empty_line(), 0 <= s.base, s.base+b.len() <= width(s,l), s.total+b.len() <= l.head_bytes,
    ensures walk(Ok(s),b,l,skip,f) == Ok(Cursor { total:s.total+b.len(), line:Line { bytes:b, ..s.line }, ..s }),
    decreases b.len(),
{
    reveal(walk); reveal(byte);
    if b.len()==0 { assert(b =~= Seq::<u8>::empty()); } else {
        assert forall|i:int| 0 <= i < b.drop_last().len() implies b.drop_last()[i]!=13 && b.drop_last()[i]!=10 by {
            assert(b.drop_last()[i] == b[i]);
        }
        content(s,b.drop_last(),l,skip,f);
        assert(b.last()==b[b.len()-1]);
        assert(b.drop_last().push(b.last()) =~= b);
    }
}
proof fn complete<T>(s:Cursor<T>, b:Seq<u8>, l:Limits, skip:bool, f:Start<T>)
    requires clean(b), s.line==empty_line(), 0 <= s.base, s.base+b.len() <= width(s,l), s.total+b.len()+2 <= l.head_bytes,
    ensures walk(Ok(s),b+seq![13u8,10u8],l,skip,f) == finish_line(Cursor { total:s.total+b.len()+2,
        line:Line { bytes:b, cr:false, step:LineStep::Complete }, ..s },l,skip,f),
{
    reveal(walk); reveal(byte);
    content(s,b,l,skip,f);
    let cr = b.push(13u8);
    let end = cr.push(10u8);
    assert(cr.drop_last() =~= b && cr.last()==13);
    assert(end.drop_last() =~= cr && end.last()==10);
    assert(end =~= b+seq![13u8,10u8]);
    assert(walk(Ok(s),cr,l,skip,f) == Ok(Cursor { total:s.total+b.len()+1, line:Line { bytes:b, cr:true, ..s.line }, ..s }));
}

proof fn lines<T>(s:Cursor<T>, ps:Seq<Pair>, suffix:Seq<u8>, l:Limits, skip:bool, f:Start<T>)
    requires s.start.is_some(), s.line==empty_line(), 0 <= s.base <= s.total+12*(s.entries.len()+1),
        s.entries.len()+ps.len() <= l.headers, l.head_bytes+12*(l.headers+1) <= usize::MAX,
        s.total+outgoing::serialized(ps).len()+2 <= l.head_bytes,
        forall|i:int| 0 <= i < ps.len() ==> admissible(#[trigger] ps[i],l),
    ensures ({ let r = walk(Ok(s),outgoing::serialized(ps)+seq![13u8,10u8]+suffix,l,skip,f);
        &&& r.is_ok() && r.unwrap().line.step == LineStep::Complete
        &&& r.unwrap().entries == s.entries + normalized(ps) && r.unwrap().start == s.start
        &&& r.unwrap().total == s.total+outgoing::serialized(ps).len()+2 }),
    decreases ps.len(),
{
    let end = seq![13u8,10u8];
    if ps.len()==0 {
        let b = Seq::<u8>::empty();
        complete(s,b,l,skip,f);
        assert(b+end =~= end);
        split_head(Ok(s),end,suffix,l,skip,f);
        split_head(walk(Ok(s),end,l,skip,f),b,suffix,l,skip,f);
        assert(outgoing::serialized(ps)+end+suffix =~= end+suffix);
        assert(s.entries+normalized(ps) =~= s.entries);
    } else {
        let p = ps[0];
        let b = line(p);
        let rest = ps.skip(1);
        let tail = outgoing::serialized(rest)+end+suffix;
        field(p,l,s.entries.len() as int);
        assert(outgoing::serialized(ps) =~= b+end+outgoing::serialized(rest));
        complete(s,b,l,skip,f);
        let t = Cursor { total:s.total+b.len()+2, base:s.base+collect::size(b), entries:s.entries.push(normal(p)), ..s };
        assert(walk(Ok(s),b+end,l,skip,f) == Ok(t));
        assert forall|i:int| 0 <= i < rest.len() implies admissible(#[trigger] rest[i],l) by { assert(rest[i]==ps[i+1]); }
        lines(t,rest,suffix,l,skip,f);
        assert(t.entries+normalized(rest) =~= s.entries+normalized(ps));
        assert(outgoing::serialized(ps)+end+suffix =~= b+end+tail);
        split_head(Ok(s),b+end,tail,l,skip,f);
    }
}

spec fn length_fields(length:BodyLength) -> Seq<Pair> {
    match length {
        BodyLength::None => Seq::empty(),
        BodyLength::Fixed(n) => seq![("Content-Length".spec_bytes(),render(n,10))],
        BodyLength::Chunked => seq![("Transfer-Encoding".spec_bytes(),"chunked".spec_bytes())],
    }
}
spec fn generated(date:Option<Seq<u8>>, connection:Option<&[u8]>, length:BodyLength) -> Seq<Pair> {
    let d = match date { None => Seq::empty(), Some(v) => seq![("Date".spec_bytes(),v)] };
    let c = match connection { None => Seq::empty(), Some(v) => seq![("Connection".spec_bytes(),v@)] };
    d + c + length_fields(length)
}
spec fn date_line(date:Option<Seq<u8>>) -> Seq<u8> {
    match date { None => Seq::empty(), Some(v) => "Date: ".spec_bytes()+v+seq![13u8,10u8] }
}
proof fn joined(a:Seq<Pair>, b:Seq<Pair>)
    ensures outgoing::serialized(a+b) == outgoing::serialized(a)+outgoing::serialized(b),
    decreases a.len(),
{
    if a.len()==0 { assert(a+b =~= b); }
    else {
        joined(a.skip(1),b);
        assert((a+b).skip(1) =~= a.skip(1)+b);
        assert(outgoing::serialized(a+b) =~= outgoing::serialized(a)+outgoing::serialized(b));
    }
}
proof fn generated_wire(date:Option<Seq<u8>>, connection:Option<&[u8]>, length:BodyLength)
    ensures outgoing::serialized(generated(date,connection,length)) == date_line(date)+outgoing::connection_line(connection)+length_line(length),
{
    let d = match date { None => Seq::empty(), Some(v) => seq![("Date".spec_bytes(),v)] };
    let c = match connection { None => Seq::empty(), Some(v) => seq![("Connection".spec_bytes(),v@)] };
    broadcast use vstd::string::is_ascii_spec_bytes;
    reveal_strlit("Date: "); reveal_strlit("Date");
    reveal_strlit("Connection: "); reveal_strlit("Connection");
    reveal_strlit("Content-Length: "); reveal_strlit("Content-Length");
    reveal_strlit("Transfer-Encoding: chunked\r\n"); reveal_strlit("Transfer-Encoding"); reveal_strlit("chunked");
    assert("Date: ".is_ascii() && "Date".is_ascii());
    assert("Connection: ".is_ascii() && "Connection".is_ascii());
    assert("Content-Length: ".is_ascii() && "Content-Length".is_ascii());
    assert("Transfer-Encoding: chunked\r\n".is_ascii() && "Transfer-Encoding".is_ascii() && "chunked".is_ascii());
    assert("Date: ".spec_bytes() =~= "Date".spec_bytes() + seq![58u8,32u8]);
    assert("Connection: ".spec_bytes() =~= "Connection".spec_bytes() + seq![58u8,32u8]);
    assert("Content-Length: ".spec_bytes() =~= "Content-Length".spec_bytes() + seq![58u8,32u8]);
    assert("Transfer-Encoding: chunked\r\n".spec_bytes() =~= "Transfer-Encoding".spec_bytes() + seq![58u8,32u8] + "chunked".spec_bytes() + seq![13u8,10u8]);
    reveal_with_fuel(outgoing::serialized,2);
    assert(outgoing::serialized(d) =~= date_line(date));
    assert(outgoing::serialized(c) =~= outgoing::connection_line(connection));
    assert(outgoing::serialized(length_fields(length)) =~= length_line(length));
    joined(d,c); joined(d+c,length_fields(length));
    assert(outgoing::serialized(generated(date,connection,length)) =~= date_line(date)+outgoing::connection_line(connection)+length_line(length));
}

// The start callback is the only direction-specific part of the scanner.
// Connection values can have OWS; like received values they are trimmed.
proof fn head_roundtrip<T>(start:[&[u8];5], ps:Seq<Pair>, date:Option<Seq<u8>>, connection:Option<&[u8]>,
    length:BodyLength, wire:Seq<u8>, suffix:Seq<u8>, l:Limits, skip:bool, f:Start<T>, first:Seq<u8>, t:T)
    requires outgoing::start_line(start) == first+seq![13u8,10u8], clean(first), 0 < first.len() <= l.start_line, f(first)==Ok(t),
        wire == outgoing::start_line(start)+outgoing::serialized(ps)+date_line(date)+outgoing::connection_line(connection)+length_line(length)+seq![13u8,10u8],
        l.head_bytes+12*(l.headers+1) <= usize::MAX, wire.len() <= l.head_bytes,
        ps.len()+generated(date,connection,length).len() <= l.headers,
        forall|i:int| 0 <= i < ps.len() ==> admissible(#[trigger] ps[i],l),
        forall|i:int| 0 <= i < generated(date,connection,length).len() ==> admissible(#[trigger] generated(date,connection,length)[i],l),
    ensures ({
        let init = Cursor { total:0, base:0, start:None, entries:Seq::empty(), line:empty_line() };
        let r = walk(Ok(init),wire+suffix,l,skip,f);
        &&& r.is_ok() && r.unwrap().start == Some(t) && r.unwrap().line.step==LineStep::Complete
        &&& r.unwrap().total == wire.len() && r.unwrap().entries == normalized(ps+generated(date,connection,length))
    }),
{
    let g = generated(date,connection,length);
    generated_wire(date,connection,length);
    joined(ps,g);
    let init = Cursor { total:0, base:0, start:None, entries:Seq::empty(), line:empty_line() };
    let a = first+seq![13u8,10u8];
    let b = outgoing::serialized(ps+g)+seq![13u8,10u8];
    assert(wire =~= a+b);
    complete(init,first,l,skip,f);
    let s = Cursor { start:Some(t), base:12, total:a.len() as int, ..init };
    assert(walk(Ok(init),a,l,skip,f) == Ok(s));
    assert forall|i:int| 0 <= i < (ps+g).len() implies admissible(#[trigger] (ps+g)[i],l) by {
        if i < ps.len() { assert((ps+g)[i]==ps[i]); } else { assert((ps+g)[i]==g[i-ps.len()]); }
    }
    lines(s,ps+g,suffix,l,skip,f);
    assert(s.entries+normalized(ps+g) =~= normalized(ps+g));
    assert(wire+suffix =~= a+(b+suffix));
    split_head(Ok(init),a,b+suffix,l,skip,f);
}
}
