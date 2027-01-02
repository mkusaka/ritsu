#![feature(proc_macro_hygiene, allocator_ext)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
// The protocol modules call these same bodies. Check each serialized
// decision, then compose line scans and body windows across input splits.
use vstd::prelude::*;
use vstd::string::StringSliceAdditionalSpecFns;
fn main() {}

#[path = "../src/plain.rs"]
mod plain;
#[path = "../src/packed.rs"]
pub(crate) mod packed;
#[path = "../src/collect.rs"]
pub(crate) mod collect;
#[path = "../src/declared.rs"]
mod declared;
#[path = "../src/field_line.rs"]
mod field_line;
#[path = "../src/compact.rs"]
pub(crate) mod compact;
#[path = "../src/headers.rs"]
mod headers;
#[path = "../src/message.rs"]
mod message;
#[path = "../src/parse.rs"]
pub(crate) mod parse;
#[path = "../src/scan.rs"]
mod scan;
#[path = "../src/extensions.rs"]
mod extensions;
#[path = "../src/body.rs"]
mod body;
#[path = "../src/outgoing.rs"]
mod outgoing;
#[path = "support/http_roundtrip.rs"]
mod http_roundtrip;
use parse::{Limits, ParseError, Framing};

// Check the server's cursor and drain loop against the actual decoder.
mod proto {
    pub(crate) use super::{body::{BodyDecoder, BodyEvent}, parse::ParseError};
}
#[path = "../../ritsu-http/src/server_steps.rs"]
mod server_steps;
#[path = "../../ritsu-http/src/server_input.rs"]
mod server_input;
#[path = "../../ritsu-http/src/transport_steps.rs"]
mod transport_steps;
use transport_steps::Look;
#[path = "../../ritsu-http/src/client_steps.rs"]
mod client_steps;
#[path = "../../ritsu-http/src/idle_steps.rs"]
mod idle_steps;
use checked as framing;
use headers::{Headers, InvalidHeader};
use message::{Method, RequestHead, ResponseHead, Status, Version};

use packed::{fields, name, tail, value, valid, word};
verus! {
// The stream may suspend on refilling after NeedInput. That decoder,
// even with an empty input buffer and a flushed upload, cannot be pooled.
fn drop_at_refill(mut body: body::BodyDecoder, input: &[u8], mut start: usize,
    dst: &mut [u8], sent: bool, unflushed: bool, phase: client_steps::Phase)
    requires body.wf(), start <= input.len(), old(dst).len() > 0,
{
    let ghost before = body;
    let ghost at = start;
    if let Ok(None) = server_input::take(&mut body, input, &mut start, dst) {
        assert(before.consumed(body, input@.subrange(at as int, start as int), 0));
        let empty = transport_steps::buffered(input, start).is_empty();
        let mut slot = Some(body);
        let returned = idle_steps::take_reusable(&mut slot,
            |b: &body::BodyDecoder| -> (r: bool)
                ensures r == (matches!(phase, client_steps::Phase::Fresh | client_steps::Phase::Answered)
                    && sent && !unflushed && b.done() && empty),
            { client_steps::clean(phase, sent, unflushed, b.is_done(), empty) });
        assert(returned.is_none());
    }
}

// Refill only after the whole previous buffer was consumed. The first
// slice can be the suffix of a head or a partial handler read.
spec fn wire(buffers: Seq<&[u8]>, i: int) -> Seq<u8>
    decreases i,
{
    if i <= 0 { Seq::empty() } else { wire(buffers, i-1) + buffers[i-1]@ }
}

// At any cut the handler can stop reading and leave the remainder to
// drain. Limits may change between calls. Only positive successful reads
// deliver bytes, including after a previously unlimited prefix.
fn read_then_drain<T,F:Fn(&[u8])->Result<T,ParseError> + Copy>(body: &mut body::BodyDecoder,
    buffers: &[&[u8]], dst: &mut [u8], limits: &[Option<u64>], budget: u64,
    h: &mut scan::Head<T>, line: F)
    requires old(body).wf(), old(dst).len() > 0, old(h).wf(), old(h).failure.is_none(),
        forall|s:&[u8]| call_requires(line,(s,)),
        forall|s:&[u8],r:Result<T,ParseError>| call_ensures(line,(s,),r) ==> scan::action(line)(s@)==r,
{
    let mut received = 0u64;
    let mut i = 0usize;
    let mut j = 0usize;
    let mut start = 0usize;
    let ghost mut delivered = 0int;
    proof { body.empty_prefix(); }
    while i < buffers.len()
        invariant i <= buffers.len(), j <= limits.len(), body.wf(), dst.len() > 0,
            h.wf(), h.failure.is_none(),
            forall|s:&[u8]| call_requires(line,(s,)),
            forall|s:&[u8],r:Result<T,ParseError>| call_ensures(line,(s,),r) ==> scan::action(line)(s@)==r,
            i < buffers.len() ==> start <= buffers@[i as int].len(),
            received == if delivered <= u64::MAX { delivered } else { u64::MAX as int },
            i < buffers.len() ==> old(body).consumed(*body,
                wire(buffers@, i as int) + buffers@[i as int]@.take(start as int), delivered),
        decreases buffers.len()-i, limits.len()-j,
    {
        let input = buffers[i];
        let ghost prior = *body;
        let ghost pos = start;
        let ghost prefix = wire(buffers@, i as int) + input@.take(pos as int);
        if j == limits.len() {
            let mut left = budget;
            let result = server_input::drain_buffer(body, input, &mut start, &mut left);
            if matches!(result, Err(_) | Ok(Some(false))) { return; }
            proof {
                old(body).join_prefix(prior, *body, prefix, input@.subrange(pos as int, start as int),
                    delivered, budget-left);
                assert(prefix + input@.subrange(pos as int, start as int) =~=
                    wire(buffers@, i as int) + input@.take(start as int));
            }
            if let Ok(Some(true)) = result {
                assert(body.done() && left <= budget);
                let next = transport_steps::buffered(input, start);
                assert(input@.take(start as int) + next@ =~= input@);
                assert(old(body).consumed(*body, wire(buffers@, i as int) + input@.take(start as int),
                    delivered+budget-left));
                let _ = h.feed(next, line);
                return;
            }
            let ghost middle = *body;
            let more = &buffers[i+1..];
            if let Some((k, cut, balance)) = drain_history(body, more, left) {
                proof {
                    let a = wire(buffers@, i as int) + input@;
                    assert(input@.take(start as int) =~= input@);
                    let b = wire(more@, k as int) + more@[k as int]@.take(cut as int);
                    old(body).join_prefix(middle, *body, a, b, delivered+budget-left, left-balance);
                    assert(body.done() && balance <= budget &&
                        old(body).consumed(*body, a+b, delivered+budget-balance));
                }
                let next = transport_steps::buffered(more[k], cut);
                assert(more@[k as int]@.take(cut as int) + next@ =~= more@[k as int]@);
                let _ = h.feed(next, line);
            }
            return;
        }
        let limit = limits[j];
        if !server_steps::account(&mut received, 0, body.remaining().unwrap_or(0), limit) { return; }
        let Ok(piece) = server_input::take(body, input, &mut start, dst) else { return; };
        let n = piece.unwrap_or(0) as u64;
        if !server_steps::account(&mut received, n, body.remaining().unwrap_or(0), limit) { return; }
        proof {
            old(body).join_prefix(prior, *body, prefix, input@.subrange(pos as int, start as int),
                delivered, n as int);
            assert(prefix + input@.subrange(pos as int, start as int) =~=
                wire(buffers@, i as int) + input@.take(start as int));
            delivered = delivered + n;
            assert(n > 0 && limit.is_some() ==> delivered <= limit.unwrap());
        }
        if piece.is_none() {
            assert(input@.take(start as int) =~= input@);
            i += 1;
            start = 0;
        } else {
            j += 1;
        }
    }
}

fn drain_history(body: &mut body::BodyDecoder, buffers: &[&[u8]], budget: u64)
    -> (result: Option<(usize, usize, u64)>)
    requires old(body).wf(),
    ensures match result {
        None => true,
        Some((i, start, left)) => i < buffers.len() && start <= buffers@[i as int].len()
            && left <= budget && final(body).done()
            && old(body).consumed(*final(body), wire(buffers@, i as int)
                + buffers@[i as int]@.take(start as int), budget-left),
    },
{
    let mut i = 0usize;
    let mut left = budget;
    proof { body.empty_prefix(); }
    while i < buffers.len()
        invariant i <= buffers.len(), left <= budget, body.wf(),
            old(body).consumed(*body, wire(buffers@, i as int), budget-left),
        decreases buffers.len()-i,
    {
        let mut start = 0usize;
        let input = buffers[i];
        let ghost before = *body;
        let ghost prior = left;
        let result = server_input::drain_buffer(body, input, &mut start, &mut left);
        if matches!(result, Err(_) | Ok(Some(false))) { return None; }
        proof {
            assert(input@.subrange(0, start as int) =~= input@.take(start as int));
            old(body).join_prefix(before, *body, wire(buffers@, i as int),
                input@.take(start as int), budget-prior, prior-left);
        }
        if let Ok(Some(true)) = result { return Some((i, start, left)); }
        assert(input@.take(start as int) =~= input@);
        i += 1;
    }
    None
}

// Start at an arbitrary pipeline offset and rearm storage only after a
// partial scan has used the entire suffix. The callback is deterministic.
fn head_history<T,F:Fn(&[u8])->Result<T,ParseError> + Copy>(h: &mut scan::Head<T>,
    mut input: Vec<u8>, mut pos: usize, fills: &[&[u8]], start: F)
    requires old(h).wf(), old(h).failure.is_none(), pos <= input.len() <= 8192,
        forall|s:&[u8]| call_requires(start,(s,)),
        forall|s:&[u8],r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> scan::action(start)(s@)==r,
{
    let ghost init = Ok(h.cursor(false));
    let ghost mut previous = Seq::<u8>::empty();
    let mut i = 0usize;
    proof { reveal(scan::walk); }
    loop
        invariant i <= fills.len(), pos <= input.len() <= 8192, h.wf(), h.failure.is_none(),
            h.limits == old(h).limits, h.skip_blank == old(h).skip_blank,
            h.cursor(false).total == old(h).cursor(false).total + previous.len(),
            scan::walk(init,previous,h.limits,h.skip_blank,scan::action(start)) == Ok(h.cursor(false)),
            forall|s:&[u8]| call_requires(start,(s,)),
            forall|s:&[u8],r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> scan::action(start)(s@)==r,
        decreases fills.len()-i,
    {
        let offered = transport_steps::buffered(&input, pos);
        let result = h.feed(offered, start);
        assert(h.total <= old(h).limits.head_bytes);
        let Ok((used, done)) = result else { return; };
        proof { scan::split_head(init,previous,offered@,h.limits,h.skip_blank,scan::action(start)); }
        transport_steps::consume(&mut pos, used, input.len());
        if done {
            assert(input@.skip(pos as int) =~= offered@.skip(used as int));
            assert(h.cursor(true).total == old(h).cursor(false).total + previous.len() + used);
            assert(scan::walk(init,previous+offered@,h.limits,h.skip_blank,scan::action(start)) == Ok(h.cursor(true)));
            return;
        }
        if i == fills.len() { return; }
        proof { previous = previous + offered@; }
        let limit = transport_steps::refill(&mut pos, &mut input);
        let more = fills[i];
        if more.len() == 0 || more.len() > limit { return; }
        input.extend_from_slice(more);
        i += 1;
    }
}

// Run the actual scanner and length fold on the same object. The field
// list on the right is obtained from raw input, not from packed offsets.
fn wire_decision<T,F:Fn(&[u8])->Result<T,ParseError>>(h:&mut scan::Head<T>, input:&[u8], start:F, legacy:bool, n:u64)
    requires old(h).wf(), old(h).failure.is_none(),
        forall|s:&[u8]| call_requires(start,(s,)),
        forall|s:&[u8],r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> scan::action(start)(s@)==r,
{
    let ghost state = h.cursor(false);
    let ghost run = scan::walk(Ok(state),input@,h.limits,h.skip_blank,scan::action(start));
    if let Ok((used,true)) = h.feed(input,start) {
        assert(run.is_ok() && run.unwrap().total == state.total + used);
        let ghost fs = run.unwrap().entries;
        let entries = h.incoming.headers().raw();
        assert(fields(entries.0@)==fs);
        let decision = declared::declared(entries,legacy);
        let ghost lengths = declared::list(fs, declared::cl_key());
        let ghost transfer = declared::list(fs, declared::te_key());
        assert((decision == Ok(None)) == (lengths.len()==0 && transfer.len()==0));
        assert((decision == Ok(Some(Framing::Chunked))) == (lengths.len()==0 && !legacy && declared::chunked(transfer)));
        assert(declared::fixed(decision,n) == (transfer.len()==0 && declared::unanimous(lengths,n)));
    }
}

// One more raw field after any valid prefix. The decision sees precisely
// the old field sequence plus the normalized bytes of this line.
fn collected_decision(text: &mut Vec<u8>, mut end: usize, mut count: usize, limit: usize, legacy: bool, n:u64)
    requires end + 12 <= old(text).len(), valid(old(text)@.take(end as int)),
{
    let ghost before = fields(text@.take(end as int));
    let ghost line = text@.skip(end+12);
    let result = collect::commit_field(text, &mut end, &mut count, limit);
    if let Ok(key) = result {
        let ghost v = packed::stripped(line.skip(key.len()+1));
        let ghost fs = before.push((key@, v));
        assert(collect::parsed(line, key@, v));
        let raw = &text[..end];
        assert(raw@ =~= text@.take(end as int));
        assert(fields(raw@) == fs);
        let entries = packed::Entries(raw);
        let decision = declared::declared(entries, legacy);
        assert(declared::fixed(decision, n) ==
            (declared::te(entries.0@).len() == 0 && declared::unanimous(declared::cl(entries.0@), n)));
        let ghost lengths = declared::list(fs, declared::cl_key());
        let ghost transfer = declared::list(fs, declared::te_key());
        assert((decision == Ok(None)) == (lengths.len() == 0 && transfer.len() == 0));
        assert((decision == Ok(Some(parse::Framing::Chunked))) ==
            (lengths.len() == 0 && !legacy && declared::chunked(transfer)));
        assert(lengths == declared::cl(raw@));
        assert(transfer == declared::te(raw@));
        assert((decision == Ok(Some(parse::Framing::Length(n)))) ==
            (transfer.len() == 0 && declared::unanimous(lengths,n)));
    }
}

// Compare real calls, ignoring Data event boundaries. A finite length ends
// before any suffix, while an EOF-delimited stream keeps accepting input.
fn plain_read<'a>(d: &mut body::BodyDecoder, input: &'a [u8], max: usize) -> (data: &'a [u8])
    requires max > 0, old(d).wf(), !old(d).chunked(),
    ensures final(d).wf(), !final(d).chunked(),
        data.len() == checked::window(input.len() as nat,old(d).available(),max as nat),
        data.len() <= input.len(), data.len() <= max, data@ == input@.take(data.len() as int),
        match old(d).left() {
            Some(n) => final(d).left() == Some((n-data.len()) as u64) && final(d).done() == (n == data.len()),
            None => final(d).left().is_none() && final(d).done() == old(d).done(),
        },
{
    let (used,event) = d.decode(input,max).unwrap();
    let bytes = match event { body::BodyEvent::Data(data) => data, _ => &input[..0] };
    assert(used == bytes.len());
    bytes
}

fn plain_split(mut whole: body::BodyDecoder, mut parts: body::BodyDecoder, input: &[u8], cut:usize, max:usize)
    requires whole == parts, whole.wf(), !whole.chunked(), cut <= input.len(), max > 0,
        whole.left().is_some() ==> whole.done() == (whole.left() == Some(0u64)),
{
    let all = plain_read(&mut whole,input,max);
    let a = plain_read(&mut parts,&input[..cut],max);
    if a.len() < max {
        let b = plain_read(&mut parts,&input[cut..],max-a.len());
        assert(a.len()+b.len() == all.len());
        assert(a@ + b@ =~= all@);
        assert(input@.skip(all.len() as int) =~= input@.skip(a.len()+b.len()));
    } else { assert(a@ =~= all@); }
    assert(whole.left() == parts.left() && whole.done() == parts.done());
}

proof fn record(e: Seq<u8>, p: Seq<u8>, pair: (Seq<u8>, Seq<u8>))
    requires p.len() == 12, e.take(12) == p, word(p,0) == e.len(),
        word(p,4) == pair.0.len(), word(p,8) == pair.1.len(),
        12+pair.0.len()+pair.1.len() <= e.len(),
        e.subrange(12,12+pair.0.len() as int) == pair.0,
        e.skip(e.len()-pair.1.len()) == pair.1,
    ensures valid(e), fields(e) == seq![pair],
{
    assert(word(e,0)==e.len());
    assert(word(e,4)==pair.0.len());
    assert(word(e,8)==pair.1.len());
    assert(name(e) =~= pair.0);
    assert(value(e) =~= pair.1);
    assert(tail(e) =~= Seq::<u8>::empty());
    assert(valid(tail(e)));
    assert(valid(e));
    assert(fields(tail(e)).len()==0);
    assert(fields(e) =~= seq![pair]);
}

// Adding a record after an arbitrary number of already packed records never
// changes their decoded slices or order.
proof fn append_fields(a: Seq<u8>, b: Seq<u8>)
    requires packed::valid(a), packed::valid(b),
    ensures packed::valid(a+b), packed::fields(a+b) == packed::fields(a) + packed::fields(b),
    decreases a.len(),
{
    if a.len() == 0 {
        assert(a+b =~= b);
    } else {
        let n = word(a, 0);
        assert(12 <= n <= a.len());
        assert(word(a+b, 0) == n);
        assert(word(a+b, 4) == word(a, 4));
        assert(word(a+b, 8) == word(a, 8));
        assert(name(a+b) =~= name(a));
        assert(value(a+b) =~= value(a));
        assert(tail(a+b) =~= tail(a)+b);
        append_fields(tail(a), b);
        assert(valid(a+b));
        assert(fields(a+b) =~= fields(a) + fields(b));
    }
}
}

pub(crate) mod checked {
use super::*;

macro_rules! framing {
    ($line:item
     pub(super) fn line_byte($v:ident:&mut Vec<u8>,$cr:ident:&mut bool,$b:ident:u8,$lim:ident:usize)->LineStep $push:block
     pub(super) fn scan_line($bytes:ident:&mut Vec<u8>,$crflag:ident:&mut bool,$input:ident:&[u8],$limit:ident:usize)->(usize,LineStep) {
         let mut $i:ident=$bulk:expr;
         let mut $step:ident=LineStep::More;
         while $index:ident<$src:ident.len() && matches!($current:ident,LineStep::More) $body:block
         $end:expr
     }
     pub(super) fn head_line($buf:ident:&mut Vec<u8>,$pending:ident:&mut bool,$rest:ident:&[u8],
        $width:ident:usize,$seen:ident:&mut usize,$budget:ident:usize)->Option<(usize,LineStep)> $head:block
     $kind:item
     pub(super) fn head_part($started:ident:bool,$empty:ident:bool,$skip:ident:bool,$used:ident:usize)->HeadPart $part:block
     pub(super) fn extension_total($old:ident:usize,$inc:ident:usize,$max:ident:usize)->Option<usize> $ext:block
     fn accumulate($total:ident:u64,$base:ident:u64,$digit:ident:u64)->Option<u64> $number:block
     fn append_digit($val:ident:u64,$ascii:ident:u8,$r:ident:u64)->Option<u64> $digit_step:block
     pub(super) fn number($digits:ident:&[u8],$radix:ident:u64)->Option<u64> {
         let mut $sum:ident=Some(0u64);
         let mut $pos:ident=0usize;
         while $j:ident<$slice:ident.len() && $acc:ident.is_some() $fold:block
         $answer:expr
     }
     pub(super) fn chunk_prefix($hexbytes:ident:&[u8])->(Option<u64>,usize) {
         let mut $hexsum:ident=Some(0u64);
         let mut $hexpos:ident=0usize;
         while $hx:ident<$hext:ident.len() && $hexacc:ident.is_some() && $hxbuf:ident[$hxat:ident]!=$semicolon:literal $hexfold:block
         $hexresult:expr
     }
     fn body_window($avail:ident:usize,$left:ident:&mut u64,$cap:ident:usize)->usize $window:block
     $chunk:item
     pub(super) fn take<'a>($data:ident:&'a [u8],$rem:ident:&mut u64,$quota:ident:usize)->&'a [u8] $take:block
     pub(super) fn chunk_start($size:ident:u64)->Chunk $start:block
     pub(super) fn chunk_data($payload:ident:&[u8],$tail:ident:u64,$ceiling:ident:usize)->(&[u8],Chunk) $consume:block
     pub(super) fn chunk_delimiter($first:ident:bool,$delim:ident:u8)->Option<Chunk> $delimiter:block
     pub(super) fn consistent($previous:ident:Option<u64>,$value:ident:u64)->bool $same:block
     $boundary:item
     pub(super) fn boundary($len:ident:Option<u64>,$te:ident:bool,$legacy:ident:bool)->Boundary $frame:block
     $coding:item
     pub(super) fn coding_step($prior:ident:Coding,$valid:ident:bool,$chunked:ident:bool)->Coding $code:block
     pub(super) fn is_text($byte:ident:u8)->bool $text:block
     $length:item
     fn digit_byte($sym:ident:u64)->u8 $show:block
     fn write_number($dst:ident:&mut Vec<u8>,$original:ident:u64,$rad:ident:u64) {
         let mut $buf20:ident=[0u8;20];
         let mut $start20:ident=20usize;
         let mut $rest20:ident=$initial:ident;
         while $remain:ident >= $div:ident $write:block
         $($tail20:tt)*
     }
     pub(super) fn write_length($output:ident:&mut Vec<u8>,$length_arg:ident:BodyLength) $wire:block
     pub(super) fn write_chunk($sink:ident:&mut Vec<u8>,$payload_arg:ident:&[u8]) $chunk_wire:block
     pub(super) fn write_terminator($terminator_dst:ident:&mut Vec<u8>) $stop_wire:block) => {
        verus! {
            $line
            $boundary
            $coding
            $kind
            $chunk
            $length

            pub(super) fn coding_step($prior:Coding,$valid:bool,$chunked:bool)->(out:Coding)
                ensures (out==Coding::Chunked)==($valid && $chunked && $prior==Coding::Start),
                    (out==Coding::Unsupported)==($valid && $chunked && $prior==Coding::Other),
                    (out==Coding::Other)==($valid && !$chunked &&
                        ($prior==Coding::Start || $prior==Coding::Other)),
                    (out==Coding::Invalid)==(!$valid ||
                        ($prior!=Coding::Start && $prior!=Coding::Other)),
            $code

            pub(super) fn line_byte($v:&mut Vec<u8>,$cr:&mut bool,$b:u8,$lim:usize)->(out:LineStep)
                ensures (Line{bytes:final($v)@,cr:*final($cr),step:out})==
                    advance(Line{bytes:old($v)@,cr:*old($cr),step:LineStep::More},$b,$lim),
            $push

            // Execute the shared byte transition on a prefix. Use the exact current
            // line contents and pending-CR bit, so this also checks resumed scans.
            fn scan_line($bytes:&mut Vec<u8>,$crflag:&mut bool,$input:&[u8],$limit:usize)->(out:(usize,LineStep))
                requires old($bytes)@.len()<=$limit,
                ensures out.0<=$input.len(),final($bytes)@.len()<=$limit,
                    old($bytes)@.len() <= final($bytes)@.len() <= old($bytes)@.len()+out.0,
                    final($bytes)@.take(old($bytes)@.len() as int) == old($bytes)@,
                    $input.len()>0 ==> out.0>0,
                    out.1==LineStep::More ==> out.0==$input.len(),
                    scan(Scan{line:Line{bytes:old($bytes)@,cr:*old($crflag),step:LineStep::More},used:0},$input@,$limit)
                      ==(Scan{line:Line{bytes:final($bytes)@,cr:*final($crflag),step:out.1},used:out.0 as nat}),
            {
                let ghost start=Scan{line:Line{bytes:$bytes@,cr:*$crflag,step:LineStep::More},used:0};
                let mut $i=$bulk;
                proof {
                    if !*old($crflag) {bulk(start,$input@.take($i as int),$limit);}
                    assert($bytes@.take(start.line.bytes.len() as int) =~= start.line.bytes);
                }
                let mut $step=LineStep::More;
                while $index<$src.len() && matches!($current,LineStep::More)
                    invariant $i<=$input.len(),$bytes@.len()<=$limit,
                        start.line.bytes.len() <= $bytes@.len() <= start.line.bytes.len()+$i,
                        $bytes@.take(start.line.bytes.len() as int) == start.line.bytes,
                        scan(start,$input@.take($i as int),$limit)==
                            (Scan{line:Line{bytes:$bytes@,cr:*$crflag,step:$step},used:$i as nat}),
                    decreases $input.len()-$i,
                {
                    proof {
                        let larger=$input@.take($i+1);
                        assert(larger.drop_last() =~= $input@.take($i as int));
                        assert(larger.last()==$input@[$i as int]);
                    }
                    $body;
                    assert($bytes@.take(start.line.bytes.len() as int) =~= start.line.bytes);
                }
                proof {
                    let prefix=$input@.take($i as int);
                    let suffix=$input@.skip($i as int);
                    assert(prefix+suffix =~= $input@);
                    split(start,prefix,suffix,$limit);
                    if $i<$input.len() {stop(scan(start,prefix,$limit),suffix,$limit);}
                }
                $end
            }

            pub(super) fn head_line($buf:&mut Vec<u8>,$pending:&mut bool,$rest:&[u8],
                $width:usize,$seen:&mut usize,$budget:usize)->(out:Option<(usize,LineStep)>)
                requires old($buf)@.len()<=$width, *old($seen)<=$budget,
                ensures out.is_none()==(*old($seen)==$budget),*final($seen)<=$budget,
                    final($buf)@.len()<=$width,
                    old($buf)@.len() <= final($buf)@.len() <= old($buf)@.len()+*final($seen)-*old($seen),
                    final($buf)@.take(old($buf)@.len() as int) == old($buf)@,
                    match out {
                        None=>*final($seen)==*old($seen) && final($buf)@==old($buf)@
                            && *final($pending)==*old($pending),
                        Some((count,status))=>{
                            let n=if $rest.len()<$budget-*old($seen) {$rest.len() as int}else{$budget-*old($seen)};
                            &&& count<=n && *final($seen)==*old($seen)+count
                            &&& $rest.len()>0 ==> count>0
                            &&& status==LineStep::More ==> count==n
                            &&& scan(Scan{line:Line{bytes:old($buf)@,cr:*old($pending),step:LineStep::More},used:0},
                                $rest@.take(n),$width)==
                                (Scan{line:Line{bytes:final($buf)@,cr:*final($pending),step:status},used:count as nat})
                        },
                    },
            $head

            pub(super) fn head_part($started:bool,$empty:bool,$skip:bool,$used:usize)->(out:HeadPart)
                ensures (out==HeadPart::End)==($started && $empty),
                    (out==HeadPart::Field)==($started && !$empty),
                    (out==HeadPart::LeadingBlank)==(!$started && $empty && $skip && $used==2),
                    (out==HeadPart::Start)==(!$started && !($empty && $skip && $used==2)),
            $part

            pub(super) fn extension_total($old:usize,$inc:usize,$max:usize)->(out:Option<usize>)
                ensures out.is_some()==($old+$inc<=$max),
                    out.is_some() ==> out.unwrap()==$old+$inc,
            $ext

            fn accumulate($total:u64,$base:u64,$digit:u64)->(out:Option<u64>)
                ensures out.is_some()==($total*$base+$digit<=u64::MAX),
                    out.is_some() ==> out.unwrap()==$total*$base+$digit,
                no_unwind
            $number

            fn append_digit($val:u64,$ascii:u8,$r:u64)->(out:Option<u64>)
                requires $r==10 || $r==16,
                ensures out==bounded(extend(Some($val as nat),$ascii,$r)),
                no_unwind
            $digit_step

            pub(crate) fn number($digits:&[u8],$radix:u64)->(out:Option<u64>)
                requires $radix==10 || $radix==16,
                ensures out==if $digits.len()==0 {None}else{bounded(magnitude($digits@,$radix))},
                no_unwind
            {
                let mut $sum=Some(0u64);
                let mut $pos=0usize;
                while $j<$slice.len() && $acc.is_some()
                    invariant $radix==10 || $radix==16, $pos<=$digits.len(),
                        $sum==bounded(magnitude($digits@.take($pos as int),$radix)),
                    decreases $digits.len()-$pos,
                {
                    proof {
                        let longer=$digits@.take($pos+1);
                        assert(longer.drop_last() =~= $digits@.take($pos as int));
                        assert(longer.last()==$digits@[$pos as int]);
                    }
                    $fold
                }
                proof {
                    if $pos<$digits.len() {invalid_suffix($digits@,$pos as nat,$radix);}
                    else {assert($digits@.take($pos as int) =~= $digits@);}
                }
                $answer
            }

            pub(super) fn chunk_prefix($hexbytes:&[u8])->(out:(Option<u64>,usize))
                ensures out.1<=$hexbytes.len(),
                    forall|j:int|0<=j<out.1 ==> (#[trigger] $hexbytes@[j])!=59,
                    out.0==if out.1==0 {None} else {bounded(magnitude($hexbytes@.take(out.1 as int),16))},
                    out.1<$hexbytes.len() && (out.1==0 || out.0.is_some()) ==> $hexbytes@[out.1 as int]==59,
            {
                let mut $hexsum=Some(0u64);
                let mut $hexpos=0usize;
                while $hx<$hext.len() && $hexacc.is_some() && $hxbuf[$hxat]!=$semicolon
                    invariant $hexpos<=$hexbytes.len(),
                        forall|j:int|0<=j<$hexpos ==> (#[trigger] $hexbytes@[j])!=59,
                        $hexpos==0 ==> $hexsum==Some(0u64),
                        $hexsum==bounded(magnitude($hexbytes@.take($hexpos as int),16)),
                    decreases $hexbytes.len()-$hexpos,
                {
                    proof {
                        assert($hexbytes@[$hexpos as int]!=59);
                        let longer=$hexbytes@.take($hexpos+1);
                        assert(longer.drop_last() =~= $hexbytes@.take($hexpos as int));
                        assert(longer.last()==$hexbytes@[$hexpos as int]);
                        assert forall|j:int|0<=j<$hexpos+1 implies (#[trigger] $hexbytes@[j])!=59 by {
                            if j>=$hexpos {assert(j==$hexpos);}
                        }
                    }
                    $hexfold
                }
                $hexresult
            }

            fn body_window($avail:usize,$left:&mut u64,$cap:usize)->(used:usize)
                ensures used<=$avail,used<=$cap,used<=*old($left),
                    used==window($avail as nat,*old($left) as nat,$cap as nat),
                    *final($left)+used==*old($left),
                    used<$avail && used<$cap ==> *final($left)==0,
            $window

            pub(super) fn take<'a>($data:&'a [u8],$rem:&mut u64,$quota:usize)->(out:&'a [u8])
                ensures out.len()==window($data.len() as nat,*old($rem) as nat,$quota as nat),
                    out@==$data@.take(out.len() as int),out.len()<=$data.len(),
                    out.len()<=$quota,*final($rem)+out.len()==*old($rem),
            $take

            pub(super) fn chunk_start($size:u64)->(out:Chunk)
                ensures out==if $size==0 {Chunk::Trailers}else{Chunk::Data($size)},
            $start

            pub(super) fn chunk_data($payload:&[u8],$tail:u64,$ceiling:usize)->(out:(&[u8],Chunk))
                requires $tail>0,
                ensures out.0.len()==window($payload.len() as nat,$tail as nat,$ceiling as nat),
                    out.0@==$payload@.take(out.0.len() as int),out.0.len()<=$payload.len(),
                    out.0.len()<=$ceiling,out.0.len()<=$tail,
                    $payload.len()>0 && $ceiling>0 ==> out.0.len()>0,
                    out.1==if $tail==out.0.len() {Chunk::DataEnd(false)}
                        else {Chunk::Data(($tail-out.0.len()) as u64)},
            $consume

            pub(super) fn chunk_delimiter($first:bool,$delim:u8)->(out:Option<Chunk>)
                ensures out==if $first && $delim==10 {Some(Chunk::Size)}
                    else if !$first && $delim==13 {Some(Chunk::DataEnd(true))}
                    else {None},
            $delimiter

            pub(crate) fn consistent($previous:Option<u64>,$value:u64)->(ok:bool)
                ensures ok==($previous.is_none() || $previous==Some($value)),
                no_unwind
            $same

            pub(super) fn boundary($len:Option<u64>,$te:bool,$legacy:bool)->(out:Boundary)
                ensures (out==Boundary::Plain)==(!$te),
                    (out==Boundary::Ambiguous)==($te && $len.is_some()),
                    (out==Boundary::InvalidVersion)==($te && $len.is_none() && $legacy),
                    (out==Boundary::CheckCoding)==($te && $len.is_none() && !$legacy),
            $frame

            pub(crate) fn is_text($byte:u8)->(ok:bool)
                ensures ok==($byte==9 || (32<=$byte && $byte!=127)),
                    ok ==> $byte!=10 && $byte!=13,
                no_unwind
            $text

            fn digit_byte($sym:u64)->(c:u8)
                requires $sym<16,
                ensures c==ascii($sym),symbol(c)==$sym,
            $show

            fn write_number($dst:&mut Vec<u8>,$original:u64,$rad:u64)
                requires $rad==10 || $rad==16,
                ensures final($dst)@==old($dst)@+render($original,$rad),
            {
                let mut $buf20=[0u8;20];
                let mut $start20=20usize;
                let mut $rest20=$initial;
                assert(room(20)==100000000000000000000nat) by (compute);
                assert($buf20@.skip(20) =~= Seq::<u8>::empty());
                while $remain >= $div
                    invariant
                        $rad==10 || $rad==16,
                        0<$start20<=20, $rest20<room($start20 as nat),
                        render($original,$rad)==render($rest20,$rad)+$buf20@.skip($start20 as int),
                    decreases $start20,
                {
                    let ghost previous=$buf20@;
                    let ghost value=$rest20;
                    proof {
                        assert(room(1)==10) by (compute);
                        assert($start20>1);
                        if $rad==16 {} else {assert($rad==10);}
                    }
                    $write;
                    proof {
                        let last=ascii((value%$rad) as u64);
                        assert($buf20@.skip($start20 as int) =~= seq![last]+previous.skip($start20+1));
                        assert(render(value,$rad)==render($rest20,$rad).push(last));
                        assert(render(value,$rad)+previous.skip($start20+1) =~=
                            render($rest20,$rad)+$buf20@.skip($start20 as int));
                    }
                }
                $($tail20)*
            }

            pub(super) fn write_length($output:&mut Vec<u8>,$length_arg:BodyLength)
                ensures final($output)@==old($output)@+length_line($length_arg)+seq![13u8,10u8],
            $wire

            pub(super) fn write_chunk($sink:&mut Vec<u8>,$payload_arg:&[u8])
                ensures final($sink)@==if $payload_arg.len()==0 {old($sink)@} else {
                    old($sink)@+render($payload_arg.len() as u64,16)+seq![13u8,10u8]+$payload_arg@+seq![13u8,10u8]
                },
            $chunk_wire

            pub(super) fn write_terminator($terminator_dst:&mut Vec<u8>)
                ensures final($terminator_dst)@==old($terminator_dst)@+seq![48u8,13u8,10u8,13u8,10u8],
            $stop_wire
        }
    }
}
include!("../src/framing.rs");

verus! {
pub(super) open spec fn ascii(d:u64)->u8 {
    if d<10 {(48+d) as u8} else {(87+d) as u8}
}
spec fn room(k:nat)->nat
    decreases k,
{
    if k==0 {1} else {10*room((k-1) as nat)}
}
pub(super) open spec fn render(v:u64,r:u64)->Seq<u8>
    decreases v,
{
    if (r==10 || r==16) && v>=r {
        render(v/r,r).push(ascii(v%r))
    } else {seq![ascii(v)]}
}
pub(super) open spec fn length_line(l:BodyLength)->Seq<u8> {
    match l {
        BodyLength::None=>Seq::empty(),
        BodyLength::Fixed(n)=>"Content-Length: ".spec_bytes()+render(n,10)+seq![13u8,10u8],
        BodyLength::Chunked=>"Transfer-Encoding: chunked\r\n".spec_bytes(),
    }
}

// Unlimited mathematical interpretation. Syntax errors and excessive
// magnitude are distinct here, but both reject the field on the wire.
pub(crate) open spec fn symbol(b:u8)->nat {
    if 48<=b<=57 {(b-48) as nat}
    else if 65<=b<=70 {(b-55) as nat}
    else if 97<=b<=102 {(b-87) as nat}
    else {16nat}
}

pub(crate) open spec fn extend(prior:Option<nat>,b:u8,radix:u64)->Option<nat> {
    if prior.is_none() || symbol(b)>=radix {None}
    else {Some(prior.unwrap()*(radix as nat)+symbol(b))}
}

pub(crate) open spec fn magnitude(bytes:Seq<u8>,radix:u64)->Option<nat>
    decreases bytes.len(),
{
    if bytes.len()==0 {Some(0nat)}
    else {extend(magnitude(bytes.drop_last(),radix),bytes.last(),radix)}
}

pub(crate) open spec fn bounded(x:Option<nat>)->Option<u64> {
    if x.is_some() && x.unwrap()<=u64::MAX {Some(x.unwrap() as u64)}
    else {None}
}

pub(super) proof fn invalid_suffix(bytes:Seq<u8>,pos:nat,radix:u64)
    requires pos<=bytes.len(),radix==10 || radix==16,
        bounded(magnitude(bytes.take(pos as int),radix)).is_none(),
    ensures bounded(magnitude(bytes,radix)).is_none(),
    decreases bytes.len()-pos,
{
    if pos==bytes.len() {assert(bytes.take(pos as int) =~= bytes);}
    else {
        assert(bytes.drop_last().take(pos as int) =~= bytes.take(pos as int));
        invalid_suffix(bytes.drop_last(),pos,radix);
        assert(radix==10 || radix==16);
    }
}

pub(super) struct Line { pub(super) bytes:Seq<u8>, pub(super) cr:bool, pub(super) step:LineStep }

pub(super) open spec fn advance(s:Line,b:u8,limit:usize)->Line {
    if s.step!=LineStep::More {s}
    else if s.cr {
        if b==10 {Line{cr:false,step:LineStep::Complete,..s}}
        else {Line{step:LineStep::BareCr,..s}}
    } else if b==13 {Line{cr:true,..s}}
    else if b==10 {Line{step:LineStep::BareLf,..s}}
    else if s.bytes.len()>=limit {Line{step:LineStep::TooLong,..s}}
    else {Line{bytes:s.bytes.push(b),..s}}
}

pub open spec fn window(n:nat,left:nat,cap:nat)->nat {
    if n<=left && n<=cap {n} else if cap<=left {cap} else {left}
}
}

verus! {
pub(super) struct Scan { pub(super) line:Line, pub(super) used:nat }

pub(super) open spec fn feed(s:Scan,byte:u8,limit:usize)->Scan {
    if s.line.step==LineStep::More {
        Scan{line:advance(s.line,byte,limit),used:s.used+1}
    } else {s}
}

pub(super) open spec fn scan(s:Scan,input:Seq<u8>,limit:usize)->Scan
    decreases input.len(),
{
    if input.len()==0 {s}
    else {feed(scan(s,input.drop_last(),limit),input.last(),limit)}
}

// Arbitrary split, including a split between CR and LF. Errors and a
// completed line are absorbing. The consumed byte count is identical.
proof fn split(s:Scan,left:Seq<u8>,right:Seq<u8>,limit:usize)
    ensures scan(s,left+right,limit)==scan(scan(s,left,limit),right,limit),
    decreases right.len(),
{
    if right.len()==0 {
        assert(left+right =~= left);
    } else {
        split(s,left,right.drop_last(),limit);
        assert((left+right).drop_last() =~= left+right.drop_last());
        assert((left+right).last()==right.last());
    }
}

// What copy_plain does at once is what the scanner does byte by byte.
proof fn bulk(s:Scan,bytes:Seq<u8>,limit:usize)
    requires s.line.step==LineStep::More,!s.line.cr,clean(bytes),
        s.line.bytes.len()+bytes.len()<=limit,
    ensures scan(s,bytes,limit)==(Scan{
        line:Line{bytes:s.line.bytes+bytes,..s.line},used:s.used+bytes.len()}),
    decreases bytes.len(),
{
    if bytes.len()==0 {
        assert(s.line.bytes+bytes =~= s.line.bytes);
    } else {
        bulk(s,bytes.drop_last(),limit);
        assert((s.line.bytes+bytes.drop_last()).push(bytes.last()) =~= s.line.bytes+bytes);
    }
}

proof fn stop(s:Scan,suffix:Seq<u8>,limit:usize)
    requires s.line.step!=LineStep::More,
    ensures scan(s,suffix,limit)==s,
    decreases suffix.len(),
{
    if suffix.len()>0 {stop(s,suffix.drop_last(),limit);}
}

pub(super) open spec fn clean(bytes:Seq<u8>)->bool {
    forall|i:int|0<=i<bytes.len() ==> #[trigger] bytes[i]!=13 && bytes[i]!=10
}
spec fn initial()->Scan {
    Scan{line:Line{bytes:Seq::empty(),cr:false,step:LineStep::More},used:0}
}

proof fn content(bytes:Seq<u8>,limit:usize)
    requires clean(bytes),bytes.len()<=limit,
    ensures scan(initial(),bytes,limit)==(Scan{
        line:Line{bytes,cr:false,step:LineStep::More},used:bytes.len()}),
    decreases bytes.len(),
{
    if bytes.len()==0 {
        assert(bytes =~= Seq::<u8>::empty());
    } else {
        assert(clean(bytes.drop_last())) by {
            assert forall|i:int|0<=i<bytes.drop_last().len() implies
                bytes.drop_last()[i]!=13 && bytes.drop_last()[i]!=10 by {
                assert(bytes.drop_last()[i]==bytes[i]);
            }
        }
        content(bytes.drop_last(),limit);
        assert(bytes.last()==bytes[bytes.len()-1]);
        assert(bytes.drop_last().push(bytes.last()) =~= bytes);
    }
}

proof fn line_boundary(bytes:Seq<u8>,suffix:Seq<u8>,limit:usize)
    requires clean(bytes),bytes.len()<=limit,
    ensures scan(initial(),bytes.push(13).push(10)+suffix,limit)==(Scan{
        line:Line{bytes,cr:false,step:LineStep::Complete},used:bytes.len()+2}),
{
    content(bytes,limit);
    let cr=bytes.push(13u8);
    let wire=cr.push(10u8);
    assert(cr.drop_last() =~= bytes && cr.last()==13);
    assert(wire.drop_last() =~= cr && wire.last()==10);
    assert(scan(initial(),cr,limit).line.cr);
    assert(scan(initial(),wire,limit).line.step==LineStep::Complete);
    stop(scan(initial(),wire,limit),suffix,limit);
    split(initial(),wire,suffix,limit);
}

// Splitting a payload cannot consume the next message. The remaining
// per-call quota travels with the second part of the split.
fn body_split(a:usize,b:usize,left:u64,quota:usize)->(out:(usize,u64))
    requires a+b<=usize::MAX,
    ensures out.0==window((a+b) as nat,left as nat,quota as nat),
        out.0+out.1==left,out.0<=a+b,out.0<=quota,
        left<=a+b && left<=quota ==> out.0==left,
{
    let mut remaining=left;
    let x=body_window(a,&mut remaining,quota);
    let y=body_window(b,&mut remaining,quota-x);
    (x+y,remaining)
}
}

// The last empty line may arrive with a body or a second message. A CR
// in an earlier read belongs to the existing total. Neither the quota
// nor the optional leading blank can swallow a byte of the next message.
verus! {
fn final_blank(input:&[u8],pending:bool,total:&mut usize,cap:usize,width:usize,skip:bool)
    ->(used:usize)
    requires if pending {
        input.len()>=1 && input@[0]==10 && *old(total)+1<=cap
    } else {
        input.len()>=2 && input@[0]==13 && input@[1]==10 && *old(total)+2<=cap
    },
    ensures used==if pending {1usize}else{2usize},
        *final(total)==*old(total)+used, *final(total)<=cap,
{
    let mut bytes=Vec::new();
    let mut cr=pending;
    let (count,state)=head_line(&mut bytes,&mut cr,input,width,total,cap).unwrap();
    proof {
        let n=if input.len()<cap-*old(total) {input.len() as int}else{cap-*old(total)};
        let wire=input@.take(n);
        reveal_with_fuel(scan,3);
        let prefix=if pending {seq![10u8]}else{seq![13u8,10u8]};
        let start=Scan{line:Line{bytes:Seq::empty(),cr:pending,step:LineStep::More},used:0};
        let suffix=wire.skip(prefix.len() as int);
        assert(prefix+suffix =~= wire);
        if pending {
            assert(prefix.drop_last() =~= Seq::<u8>::empty());
            assert(prefix.last()==10);
        } else {
            assert(prefix.drop_last() =~= seq![13u8]);
            assert(prefix.last()==10);
            assert(prefix.drop_last().last()==13);
            assert(prefix.drop_last().drop_last() =~= Seq::<u8>::empty());
            assert(scan(start,prefix.drop_last(),width).line.cr);
        }
        assert(scan(start,prefix,width)==(Scan{line:Line{bytes:Seq::empty(),cr:false,step:LineStep::Complete},
            used:prefix.len()}));
        split(start,prefix,suffix,width);
        stop(scan(start,prefix,width),suffix,width);
    }
    assert(state==LineStep::Complete);
    let part=head_part(true,bytes.len()==0,skip,*total);
    assert(part==HeadPart::End);
    count
}
}

verus! {
// Decode one positive chunk across an arbitrary payload boundary, then
// feed CR and LF separately. Bytes in the following chunk remain untouched.
fn payload_split(input:&[u8],size:usize,at:usize)->(used:usize)
    requires 0<size,at<size,size+2<=input.len(),
        input@[size as int]==13,input@[size+1]==10,
    ensures used==size+2 && used<=input.len(),
{
    let start=chunk_start(size as u64);
    assert(start==Chunk::Data(size as u64));
    let (a,first)=chunk_data(&input[..at],size as u64,usize::MAX);
    assert(a.len()==at);
    assert(first==Chunk::Data((size-at) as u64));
    let (b,second)=chunk_data(&input[at..],(size-at) as u64,usize::MAX);
    assert(second==Chunk::DataEnd(false));
    let end=a.len()+b.len();
    assert(end==size);
    assert(a@+b@ =~= input@.take(size as int));
    let mid=chunk_delimiter(false,input[end]).unwrap();
    assert(mid==Chunk::DataEnd(true));
    let next=chunk_delimiter(true,input[end+1]).unwrap();
    assert(next==Chunk::Size);
    end+2
}
}

verus! {
pub(super) proof fn roundtrip(v:u64,r:u64)
    requires r==10 || r==16,
    ensures render(v,r).len()>0, magnitude(render(v,r),r)==Some(v as nat),
        clean(render(v,r)),
    decreases v,
{
    let digits=render(v,r);
    if v<r {
        assert(digits.drop_last() =~= Seq::<u8>::empty());
        assert(digits.last()==ascii(v));
        assert(symbol(digits.last())==v);
        assert(magnitude(digits.drop_last(),r)==Some(0nat));
        assert(magnitude(digits,r)==Some(v as nat));
        assert forall|i:int|0<=i<digits.len() implies digits[i]!=13 && digits[i]!=10 by {
            assert(digits[i]==ascii(v));
        }
    } else {
        roundtrip(v/r,r);
        assert(digits.drop_last() =~= render(v/r,r));
        assert(digits.last()==ascii(v%r));
        assert(symbol(digits.last())==v%r);
        assert(magnitude(digits.drop_last(),r)==Some((v/r) as nat));
        assert forall|i:int|0<=i<digits.len() implies digits[i]!=13 && digits[i]!=10 by {
            if i<digits.len()-1 {assert(digits[i]==render(v/r,r)[i]);}
            else {assert(digits[i]==digits.last());}
        }
        if r==10 {assert((v/10)*10+v%10==v);}
        else {assert((v/16)*16+v%16==v);}
        assert((v/r)*r+v%r==v);
        assert(magnitude(digits,r)==Some(v as nat));
    }
}

// Compose the actual mutable output with a subsequent decoder even if
// unrelated bytes preceded the number in the output vector.
fn wire_number(out:&mut Vec<u8>,value:u64,radix:u64)->(parsed:Option<u64>)
    requires radix==10 || radix==16,
    ensures parsed==Some(value),final(out)@==old(out)@+render(value,radix),
{
    let offset=out.len();
    write_number(out,value,radix);
    let digits=&out[offset..];
    assert(digits@ =~= render(value,radix));
    proof {roundtrip(value,radix);}
    number(digits,radix)
}

// Flatten fields in encounter order. Each pair indicates a valid token
// and a case-insensitive exact match for chunked.
fn coding_list(tokens:&[(bool,bool)])->(result:Coding)
    ensures (result==Coding::Chunked)==(tokens.len()==1 && tokens@[0]==(true,true)),
        (result==Coding::Start)==(tokens.len()==0),
{
    let mut state=Coding::Start;
    let mut i=0usize;
    while i<tokens.len()
        invariant i<=tokens.len(),
            (state==Coding::Start)==(i==0),
            (state==Coding::Chunked)==(i==1 && tokens@[0]==(true,true)),
        decreases tokens.len()-i,
    {
        let (valid,chunked)=tokens[i];
        assert(tokens@[i as int]==(valid,chunked));
        let prior=state;
        state=coding_step(prior,valid,chunked);
        if matches!(state,Coding::Invalid) {
            if i==0 {
                assert(prior==Coding::Start);
                assert(!valid);
                assert(tokens@[0].0==valid);
            }
            return state;
        }
        i+=1;
    }
    state
}

pub(crate) open spec fn field_number(field:Seq<u8>)->Option<u64> {
    if field.len()==0 {None} else {bounded(magnitude(field,10))}
}

enum LengthResult { Absent, Length(u64), Malformed(usize), Conflict(usize) }

// Input order follows get_all and comma splitting. Each slice excludes
// the surrounding optional whitespace. Preserve the first error position.
fn length_fields(fields:&Vec<Vec<u8>>)->(out:LengthResult)
    ensures match out {
        LengthResult::Absent=>fields.len()==0,
        LengthResult::Length(n)=>fields.len()>0 && forall|j:int|0<=j<fields.len() ==>
            field_number((#[trigger] fields@[j])@)==Some(n),
        LengthResult::Malformed(at)=>at<fields.len() &&
            field_number(fields@[at as int]@).is_none() &&
            forall|j:int|0<=j<at ==> field_number((#[trigger] fields@[j])@).is_some()
                && field_number(fields@[j]@)==field_number(fields@[0]@),
        LengthResult::Conflict(at)=>0<at<fields.len() &&
            field_number(fields@[at as int]@).is_some() &&
            field_number(fields@[at as int]@)!=field_number(fields@[0]@) &&
            forall|j:int|0<=j<at ==> field_number((#[trigger] fields@[j])@).is_some()
                && field_number(fields@[j]@)==field_number(fields@[0]@),
    },
{
    let mut length=None::<u64>;
    let mut i=0usize;
    while i<fields.len()
        invariant i<=fields.len(),length.is_some()==(i>0),
            i>0 ==> length==field_number(fields@[0]@),
            forall|j:int|0<=j<i ==> field_number((#[trigger] fields@[j])@)==length,
        decreases fields.len()-i,
    {
        let bytes=fields[i].as_slice();
        let parsed=number(bytes,10);
        assert(parsed==field_number(fields@[i as int]@));
        let Some(value)=parsed else {return LengthResult::Malformed(i);};
        if !consistent(length,value) {
            assert(i>0);
            return LengthResult::Conflict(i);
        }
        assert(i==0 || length==Some(value));
        assert forall|j:int|0<=j<i+1 implies
            field_number((#[trigger] fields@[j])@)==Some(value) by {
            if j>=i {assert(j==i);}
        }
        length=Some(value);
        i+=1;
    }
    match length {Some(n)=>LengthResult::Length(n),None=>LengthResult::Absent}
}

// Normalized fields in wire order. An empty token is invalid, not absent.
enum Declared { Absent, Fixed(u64), Chunked, Rejected }

spec fn uniform(fields:Seq<Vec<u8>>,n:u64)->bool {
    fields.len()>0 && forall|i:int| 0<=i<fields.len() ==>
        field_number((#[trigger] fields[i])@)==Some(n)
}

fn declared(fields:&Vec<Vec<u8>>,tokens:&[(bool,bool)],legacy:bool)->(out:Declared)
    ensures (out==Declared::Absent)==(fields.len()==0 && tokens.len()==0),
        (out==Declared::Chunked)==(fields.len()==0 && !legacy
            && tokens.len()==1 && tokens@[0]==(true,true)),
        forall|n:u64| #![trigger uniform(fields@,n)] (out==Declared::Fixed(n)) <==>
            (tokens.len()==0 && uniform(fields@,n)),
        fields.len()>0 && tokens.len()>0 ==> out==Declared::Rejected,
{
    let length=match length_fields(fields) {
        LengthResult::Absent=>None,
        LengthResult::Length(n)=>Some(n),
        LengthResult::Malformed(at)=>{
            assert forall|n:u64| !(#[trigger] uniform(fields@,n)) by {
                if uniform(fields@,n) {assert(field_number(fields@[at as int]@)==Some(n));}
            }
            return Declared::Rejected;
        }
        LengthResult::Conflict(at)=>{
            assert forall|n:u64| !(#[trigger] uniform(fields@,n)) by {
                if uniform(fields@,n) {
                    assert(field_number(fields@[0]@)==Some(n));
                    assert(field_number(fields@[at as int]@)==Some(n));
                }
            }
            return Declared::Rejected;
        }
    };
    assert forall|n:u64| (#[trigger] uniform(fields@,n))==(length==Some(n)) by {
        if uniform(fields@,n) {
            assert(field_number(fields@[0]@)==Some(n));
            assert(field_number(fields@[0]@)==length);
        }
        if length==Some(n) {
            assert forall|j:int|0<=j<fields.len() implies
                field_number((#[trigger] fields@[j])@)==Some(n) by {}
        }
    }
    let present=!tokens.is_empty();
    let transfer=if cfg!(ignore_transfer_control) {false} else {present};
    assert(transfer==present);
    match boundary(length,transfer,legacy) {
        Boundary::Plain=>match length {
            Some(n)=>Declared::Fixed(n), None=>Declared::Absent,
        },
        Boundary::Ambiguous | Boundary::InvalidVersion=>Declared::Rejected,
        Boundary::CheckCoding=>match coding_list(tokens) {
            Coding::Chunked=>Declared::Chunked,
            _=>Declared::Rejected,
        },
    }
}

proof fn no_separator(v:u64)
    ensures forall|i:int|0<=i<render(v,16).len() ==> (#[trigger] render(v,16)[i])!=59,
    decreases v,
{
    if v>=16 {no_separator(v/16);}
    assert forall|i:int|0<=i<render(v,16).len() implies (#[trigger] render(v,16)[i])!=59 by {
        if v<16 {assert(render(v,16)[i]==ascii(v));}
        else if i<render(v/16,16).len() {assert(render(v,16)[i]==render(v/16,16)[i]);}
        else {assert(render(v,16)[i]==ascii(v%16));}
    }
}


// Compare with splitting at the first semicolon, including an empty
// field, invalid digit or overflow before an arbitrary extension.
fn delimited_size(input:&[u8],end:usize)->(out:Option<u64>)
    requires end<=input.len(),
        end<input.len() ==> input@[end as int]==59,
        forall|i:int|0<=i<end ==> (#[trigger] input@[i])!=59,
    ensures out==if end==0 {None} else {bounded(magnitude(input@.take(end as int),16))},
{
    let prefix=&input[..end];
    assert(prefix@ =~= input@.take(end as int));
    let expected=number(prefix,16);
    let (value,used)=chunk_prefix(input);
    if used>end {
        assert(input@[end as int]!=59);
        assert(false);
    }
    if used<end {
        assert(input@[used as int]!=59);
        assert(used>0 && value.is_none());
        proof {
            assert(prefix@.take(used as int) =~= input@.take(used as int));
            invalid_suffix(prefix@,used as nat,16);
        }
    }
    assert(value==expected);
    assert(value.is_some() ==> used==end);
    value
}

fn encoded_size(line:&[u8],size:u64)->(out:u64)
    requires line@==render(size,16),
    ensures out==size,
{
    proof {
        roundtrip(size,16);
        no_separator(size);
        assert(line@.take(line.len() as int) =~= line@);
    }
    delimited_size(line,line.len()).unwrap()
}

// Feed the emitted chunk to the production scanner and chunk reader.
// The following bytes may themselves resemble a size line or delimiter.
fn chunk_roundtrip(data:&[u8],at:usize,suffix:&[u8])->(out:(Vec<u8>,usize,usize))
    requires at<data.len(),
    ensures out.1+data.len()+2==out.2, out.2<=out.0.len(),
        out.0@.subrange(out.1 as int,(out.1+data.len()) as int)==data@,
        out.0@.skip(out.2 as int)==suffix@,
{
    let mut wire=Vec::new();
    write_chunk(&mut wire,data);
    let end=wire.len();
    wire.extend_from_slice(suffix);
    let mut line=Vec::new();
    let mut cr=false;
    let (offset,status)=scan_line(&mut line,&mut cr,wire.as_slice(),usize::MAX);
    let ghost digits=render(data.len() as u64,16);
    proof {
        roundtrip(data.len() as u64,16);
        let tail=data@+seq![13u8,10u8]+suffix@;
        assert(digits.push(13).push(10)+tail =~= wire@);
        assert(digits.len()<=usize::MAX);
        line_boundary(digits,tail,usize::MAX);
        assert(status==LineStep::Complete && line@==digits);
        assert(offset==digits.len()+2);
    }
    let size=encoded_size(line.as_slice(),data.len() as u64);
    assert(size==data.len());
    let input=&wire[offset..];
    assert(input@ =~= data@+seq![13u8,10u8]+suffix@);
    assert(input@[data.len() as int]==13 && input@[data.len()+1]==10);
    let consumed=payload_split(input,size as usize,at);
    let stop=offset+consumed;
    let limit=if cfg!(overread_chunk_control) && stop<wire.len() {stop+1} else {stop};
    assert(limit==end);
    assert(wire@.subrange(offset as int,(offset+data.len()) as int) =~= data@);
    assert(wire@.skip(limit as int) =~= suffix@);
    (wire,offset,limit)
}

// The no-trailer path consists of the size line and one empty line.
fn terminal_suffix(suffix:&[u8])->(out:(Vec<u8>,usize))
    ensures out.1==5,out.0@.skip(out.1 as int)==suffix@,
{
    let mut wire=Vec::new();
    write_terminator(&mut wire);
    wire.extend_from_slice(suffix);
    let mut cr=false;
    let mut digits=Vec::new();
    let (size_end,status)=scan_line(&mut digits,&mut cr,wire.as_slice(),usize::MAX);
    proof {
        let tail=seq![13u8,10u8]+suffix@;
        assert(seq![48u8].push(13).push(10)+tail =~= wire@);
        assert(clean(seq![48u8]));
        line_boundary(seq![48u8],tail,usize::MAX);
        assert(size_end==3 && status==LineStep::Complete && digits@==seq![48u8] && !cr);
        assert(digits@ =~= render(0,16));
        roundtrip(0,16);
    }
    let size=encoded_size(digits.as_slice(),0);
    let state=chunk_start(size);
    assert(state==Chunk::Trailers);
    let mut blank=Vec::new();
    let rest=&wire[size_end..];
    let (n,done)=scan_line(&mut blank,&mut cr,rest,usize::MAX);
    proof {
        let empty=Seq::<u8>::empty();
        assert(empty.push(13).push(10)+suffix@ =~= rest@);
        assert(clean(empty));
        line_boundary(empty,suffix@,usize::MAX);
        assert(done==LineStep::Complete && blank.len()==0 && n==2);
    }
    let used=if cfg!(early_chunk_end_control) {size_end} else {size_end+n};
    assert(used==5);
    assert(wire@.skip(used as int) =~= suffix@);
    (wire,used)
}
}
}
