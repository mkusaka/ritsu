// The protocol modules call these same bodies. Check each serialized
// decision, then compose line scans and body windows across input splits.
use vstd::prelude::*;
fn main() {}

mod checked {
use super::*;

macro_rules! framing {
    ($line:item
     pub(super) fn line_byte($v:ident:&mut Vec<u8>,$cr:ident:&mut bool,$b:ident:u8,$lim:ident:usize)->LineStep $push:block
     pub(super) fn scan_line($bytes:ident:&mut Vec<u8>,$crflag:ident:&mut bool,$input:ident:&[u8],$limit:ident:usize)->(usize,LineStep) {
         let mut $i:ident=0usize;
         let mut $step:ident=LineStep::More;
         while $index:ident<$src:ident.len() && matches!($current:ident,LineStep::More) $body:block
         $end:expr
     }
     pub(super) fn extension_total($old:ident:usize,$inc:ident:usize,$max:ident:usize)->Option<usize> $ext:block
     pub(super) fn accumulate($total:ident:u64,$base:ident:u64,$digit:ident:u64)->Option<u64> $number:block
     pub(super) fn body_window($avail:ident:usize,$left:ident:&mut u64,$cap:ident:usize)->usize $window:block
     pub(super) fn consistent($previous:ident:Option<u64>,$value:ident:u64)->bool $same:block
     $boundary:item
     pub(super) fn boundary($len:ident:Option<u64>,$te:ident:bool,$legacy:ident:bool)->Boundary $frame:block
     pub(super) fn is_text($byte:ident:u8)->bool $text:block) => {
        verus! {
            $line
            $boundary

            fn line_byte($v:&mut Vec<u8>,$cr:&mut bool,$b:u8,$lim:usize)->(out:LineStep)
                ensures (Line{bytes:final($v)@,cr:*final($cr),step:out})==
                    advance(Line{bytes:old($v)@,cr:*old($cr),step:LineStep::More},$b,$lim),
            $push

            // Execute the shared byte transition on a prefix. Use the exact current
            // line contents and pending-CR bit, so this also checks resumed scans.
            fn scan_line($bytes:&mut Vec<u8>,$crflag:&mut bool,$input:&[u8],$limit:usize)->(out:(usize,LineStep))
                requires old($bytes)@.len()<=$limit,
                ensures out.0<=$input.len(),final($bytes)@.len()<=$limit,
                    $input.len()>0 ==> out.0>0,
                    out.1==LineStep::More ==> out.0==$input.len(),
                    scan(Scan{line:Line{bytes:old($bytes)@,cr:*old($crflag),step:LineStep::More},used:0},$input@,$limit)
                      ==(Scan{line:Line{bytes:final($bytes)@,cr:*final($crflag),step:out.1},used:out.0 as nat}),
            {
                let ghost start=Scan{line:Line{bytes:$bytes@,cr:*$crflag,step:LineStep::More},used:0};
                let mut $i=0usize;
                let mut $step=LineStep::More;
                while $index<$src.len() && matches!($current,LineStep::More)
                    invariant $i<=$input.len(),$bytes@.len()<=$limit,
                        $i==0 ==> $step==LineStep::More,
                        scan(start,$input@.take($i as int),$limit)==
                            (Scan{line:Line{bytes:$bytes@,cr:*$crflag,step:$step},used:$i as nat}),
                    decreases $input.len()-$i,
                {
                    proof {
                        let larger=$input@.take($i+1);
                        assert(larger.drop_last() =~= $input@.take($i as int));
                        assert(larger.last()==$input@[$i as int]);
                    }
                    $body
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

            fn extension_total($old:usize,$inc:usize,$max:usize)->(out:Option<usize>)
                ensures out.is_some()==($old+$inc<=$max),
                    out.is_some() ==> out.unwrap()==$old+$inc,
            $ext

            fn accumulate($total:u64,$base:u64,$digit:u64)->(out:Option<u64>)
                ensures out.is_some()==($total*$base+$digit<=u64::MAX),
                    out.is_some() ==> out.unwrap()==$total*$base+$digit,
            $number

            fn body_window($avail:usize,$left:&mut u64,$cap:usize)->(used:usize)
                ensures used<=$avail,used<=$cap,used<=*old($left),
                    used==window($avail as nat,*old($left) as nat,$cap as nat),
                    *final($left)+used==*old($left),
                    used<$avail && used<$cap ==> *final($left)==0,
            $window

            fn consistent($previous:Option<u64>,$value:u64)->(ok:bool)
                ensures ok==($previous.is_none() || $previous==Some($value)),
            $same

            fn boundary($len:Option<u64>,$te:bool,$legacy:bool)->(out:Boundary)
                ensures (out==Boundary::Plain)==(!$te),
                    (out==Boundary::Ambiguous)==($te && $len.is_some()),
                    (out==Boundary::InvalidVersion)==($te && $len.is_none() && $legacy),
                    (out==Boundary::CheckCoding)==($te && $len.is_none() && !$legacy),
            $frame

            fn is_text($byte:u8)->(ok:bool)
                ensures ok==($byte==9 || (32<=$byte && $byte!=127)),
                    ok ==> $byte!=10 && $byte!=13,
            $text
        }
    }
}
include!("../src/proto/framing.rs");

verus! {
struct Line { bytes:Seq<u8>, cr:bool, step:LineStep }

spec fn advance(s:Line,b:u8,limit:usize)->Line {
    if s.step!=LineStep::More {s}
    else if s.cr {
        if b==10 {Line{cr:false,step:LineStep::Complete,..s}}
        else {Line{step:LineStep::BareCr,..s}}
    } else if b==13 {Line{cr:true,..s}}
    else if b==10 {Line{step:LineStep::BareLf,..s}}
    else if s.bytes.len()>=limit {Line{step:LineStep::TooLong,..s}}
    else {Line{bytes:s.bytes.push(b),..s}}
}

spec fn window(n:nat,left:nat,cap:nat)->nat {
    if n<=left && n<=cap {n} else if cap<=left {cap} else {left}
}
}

verus! {
struct Scan { line:Line, used:nat }

spec fn feed(s:Scan,byte:u8,limit:usize)->Scan {
    if s.line.step==LineStep::More {
        Scan{line:advance(s.line,byte,limit),used:s.used+1}
    } else {s}
}

spec fn scan(s:Scan,input:Seq<u8>,limit:usize)->Scan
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

proof fn stop(s:Scan,suffix:Seq<u8>,limit:usize)
    requires s.line.step!=LineStep::More,
    ensures scan(s,suffix,limit)==s,
    decreases suffix.len(),
{
    if suffix.len()>0 {stop(s,suffix.drop_last(),limit);}
}

spec fn clean(bytes:Seq<u8>)->bool {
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
}
