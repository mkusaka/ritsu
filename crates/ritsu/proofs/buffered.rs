use vstd::prelude::*;
include!("../src/io/cursor.rs");
macro_rules! check {
    (fn advance($b:ident:usize,$e:ident:usize,$n:ident:usize)->Option<usize> $body:block) => {
        verus! {
            fn advance($b:usize,$e:usize,$n:usize)->(out:Option<usize>)
                ensures
                    out.is_some() <==> $b as int+$n<=$e,
                    out.is_some() ==> $b<=out.unwrap()<=$e && out.unwrap()==$b+$n,
            $body
        }
    }
}
cursor_steps!(check);

verus! {
// Any accepted split preserves the same unread suffix as one consumption,
// including when the second step consumes the final available byte.
fn split(begin:usize,end:usize,x:usize,y:usize)
    requires begin as int+x+y<=end,
{
    let middle=advance(begin,end,x).unwrap();
    let finish=advance(middle,end,y).unwrap();
    let direct=advance(begin,end,x+y).unwrap();
    assert(direct==finish);
    assert(end-finish == end-begin-x-y);
}

fn refill(capacity:usize,reported:usize,consumed:usize)
    requires consumed<=reported,reported<=capacity,
{
    let end=advance(0,capacity,reported).unwrap();
    let begin=advance(0,end,consumed).unwrap();
    assert(end-begin==reported-consumed);
    let drained=advance(begin,end,end-begin).unwrap();
    assert(drained==end);
    let over=advance(drained,end,1);
    assert(over.is_none());
}
}
fn main(){}

include!("../src/io/transfer_steps.rs");
macro_rules! transfer {
    (fn commit_count($p:ident:&mut usize,$l:ident:usize,$n:ident:usize)->bool $body:block) => {
        verus! {
            fn commit_count($p:&mut usize,$l:usize,$n:usize)->(ok:bool)
                ensures ok <==> $n>0 && *old($p) as int+$n <= $l,
                    ok ==> *old($p)<*final($p)<=$l && *final($p)==*old($p)+$n,
                    !ok ==> *final($p)==*old($p),
            $body
        }
    }
}
transfer_steps!(transfer);

verus! {
fn confirmed_prefix(end:usize,counts:Vec<usize>)->(result:usize)
    ensures result<=end,
{
    let mut pos=0usize;
    let mut i=0usize;
    while i<counts.len()
        invariant i<=counts@.len(),pos<=end,
        decreases counts.len()-i,
    {
        let before=pos;
        if !commit_count(&mut pos,end,counts[i]){
            assert(pos==before);
            return pos;
        }
        assert(end-pos < end-before);
        i+=1;
    }
    pos
}
}

include!("../src/io/delimiter_steps.rs");
macro_rules! check_scan {
    (fn scan_record($b:ident:&[u8],$d:ident:u8)->(usize,bool) {
        let mut $index:ident=0usize;
        while $src:ident.len()-$pos:ident>=8 $wide:block
        while $i:ident<$bytes:ident.len() $body:block
        $tail:expr
    }
    fn append_record($v:ident:&mut Vec<u8>,$part:ident:&[u8]) $copy:block) => {
        verus! {
            fn scan_record($b:&[u8],$d:u8)->(out:(usize,bool))
                ensures out.0<=$b.len(), $b.len()>0 ==> out.0>0,
                    !out.1 ==> out.0==$b.len(),
                    out.1 ==> out.0>0 && $b@[out.0-1]==$d,
                    forall|j:int|0<=j<out.0-(if out.1 {1int}else{0int}) ==> #[trigger] $b@[j]!=$d,
            {
                let mut $index=0usize;
                while $src.len()-$pos>=8
                    invariant $index<=$b.len(),
                        forall|j:int|0<=j<$index ==> #[trigger] $b@[j]!=$d,
                    decreases $b.len()-$index,
                $wide
                while $i<$bytes.len()
                    invariant $index<=$b.len(),
                        forall|j:int|0<=j<$index ==> #[trigger] $b@[j]!=$d,
                    decreases $b.len()-$index,
                $body
                $tail
            }
            fn append_record($v:&mut Vec<u8>,$part:&[u8])
                requires old($v)@.len()+$part.len()<=usize::MAX,
                ensures final($v)@==old($v)@+$part@,
            $copy
        }
    };
}
delimiter_steps!(check_scan);

verus! {
// A completed scan, append and consume has no suspension point. All
// bounds use the existing prefix, even when resuming after cancellation.
fn transfer_chunk(input:&[u8],delimiter:u8,dst:&mut Vec<u8>,limit:usize,
    begin:usize,end:usize)->(out:(usize,bool))
    requires begin<end,old(dst).len()<limit,
        input.len()==if end-begin<limit-old(dst).len(){end-begin}else{limit-old(dst).len()},
    ensures begin<out.0<=end,old(dst).len()<final(dst).len()<=limit,
        final(dst)@==old(dst)@+input@.take(out.0-begin),
        out.1 ==> final(dst)@.last()==delimiter,
        !out.1 ==> out.0==end || final(dst).len()==limit,
        forall|j:int|old(dst).len()<=j<final(dst).len()-(if out.1{1int}else{0int}) ==>
            #[trigger] final(dst)@[j]!=delimiter,
{
    let (n,found)=scan_record(input,delimiter);
    let part=&input[..n];
    append_record(dst,part);
    let after=advance(begin,end,n).unwrap();
    proof {
        assert(part@ =~= input@.take(n as int));
        assert forall|j:int|old(dst).len()<=j<dst.len()-(if found{1int}else{0int}) implies
            #[trigger] dst@[j]!=delimiter by {
            assert(input@[j-old(dst).len()]!=delimiter);
        }
    }
    (after,found)
}
}
