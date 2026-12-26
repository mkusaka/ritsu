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
