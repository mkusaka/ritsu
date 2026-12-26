// Confirmed output and unread bytes partition the source prefix.
include!("buffered.rs");
include!("../src/io/copy_steps.rs");
macro_rules! checked_copy {
    (fn room($c:ident:usize,$t:ident:u64,$l:ident:u64)->usize $room:block
     fn write_boundary($i:ident:usize,$j:ident:usize,$v:ident:u64,$u:ident:u64)->usize $bound:block
     fn commit_write($s:ident:&mut usize,$e:ident:usize,$b:ident:&mut u64,$n:ident:usize)->bool $write:block) => {
        verus! {
            fn room($c:usize,$t:u64,$l:u64)->(out:usize)
                requires $t<=$l,
                ensures out<=$c,$t as int+out<=$l,
                    out==0 <==> $c==0 || $t==$l,
                    out<$c ==> $t as int+out==$l,
            $room
            fn write_boundary($i:usize,$j:usize,$v:u64,$u:u64)->(out:usize)
                requires $i<=$j,$v<=$u,
                ensures $i<=out<=$j,$v as int+out-$i<=$u,
                    out==$j || $v as int+out-$i==$u,
                    $v<$u && $i<$j ==> $i<out,
            $bound
            fn commit_write($s:&mut usize,$e:usize,$b:&mut u64,$n:usize)->(ok:bool)
                ensures ok <==> $n>0 && *old($s) as int+$n<=$e && *old($b) as int+$n<=u64::MAX,
                    ok ==> *final($s)==*old($s)+$n && *final($b)==*old($b)+$n,
                    !ok ==> *final($s)==*old($s) && *final($b)==*old($b),
            $write
        }
    };
}
copy_steps!(checked_copy);

verus! {
spec fn exact(src:Seq<u8>,sink:Seq<u8>,buf:Seq<u8>,begin:usize,end:usize,total:u64)->bool {
    &&& begin<=end<=buf.len()
    &&& sink.len()==total
    &&& src==sink+buf.subrange(begin as int,end as int)
    &&& src.len()<=u64::MAX
}

// A refill always starts with an empty pending suffix.
fn fill(total:u64,buf:&[u8],reported:usize,Ghost(done):Ghost<Seq<u8>>)->(out:Option<usize>)
    requires done.len()==total,
    ensures out.is_some() ==> out==Some(reported) &&
        exact(done+buf@.take(reported as int),done,buf@,0,out.unwrap(),total),
        reported>buf.len() ==> out.is_none(),
{
    let n=room(buf.len(),total,u64::MAX);
    advance(0,n,reported)
}

// Interruption and cancellation between polls do not mutate the
// cursor. A completed write commits precisely its accepted prefix.
fn drain(buf:&[u8],start:&mut usize,end:usize,total:&mut u64,n:usize,
    Ghost(src):Ghost<Seq<u8>>,Ghost(done):Ghost<Seq<u8>>)->(ok:bool)
    requires exact(src,done,buf@,*old(start),end,*old(total)),
    ensures ok <==> n>0 && *old(start) as int+n<=end,
        ok ==> exact(src,done+buf@.subrange(*old(start) as int,*final(start) as int),buf@,*final(start),end,*final(total))
            && *final(start)>*old(start),
        !ok ==> *final(start)==*old(start) && *final(total)==*old(total),
        *final(start)==end ==> *final(total)==src.len(),
{
    let ghost i=*start as int;
    let ok=commit_write(start,end,total,n);
    if ok {
        let ghost mid=*start as int;
        assert(buf@.subrange(i,end as int) =~= buf@.subrange(i,mid)+buf@.subrange(mid,end as int));
        assert(src =~= (done+buf@.subrange(i,mid))+buf@.subrange(mid,end as int));
    }
    ok
}
}

verus! {
// Only an existing suffix can be larger than the target remainder.
spec fn within_frame(start:usize,boundary:usize,end:usize,total:u64,target:u64)->bool {
    &&& start<=boundary<=end
    &&& total as int+boundary-start<=target
    &&& boundary==end || total as int+boundary-start==target
}
fn begin_copy(start:usize,end:usize,total:u64,target:u64)->(boundary:usize)
    requires start<=end,total<=target,
    ensures within_frame(start,boundary,end,total,target),
{
    write_boundary(start,end,total,target)
}

fn bounded_fill(capacity:usize,total:u64,target:u64,n:usize)->(end:Option<usize>)
    requires total<target,capacity>0,
    ensures end.is_some() <==> n<=capacity && total as int+n<=target,
        end.is_some() ==> end.unwrap()==n && within_frame(0,n,n,total,target),
{
    let size=room(capacity,total,target);
    advance(0,size,n)
}

// A caller may shorten the target after cancellation, even when the
// loan already includes bytes beyond it. Never discard that suffix.
fn bounded_drain(buf:&[u8],start:&mut usize,end:usize,total:&mut u64,target:u64,boundary:usize,n:usize,
    Ghost(src):Ghost<Seq<u8>>,Ghost(done):Ghost<Seq<u8>>)->(ok:bool)
    requires exact(src,done,buf@,*old(start),end,*old(total)),
        within_frame(*old(start),boundary,end,*old(total),target),
    ensures within_frame(*final(start),boundary,end,*final(total),target),
        ok <==> n>0 && *old(start) as int+n<=end && *old(total) as int+n<=target,
        ok ==> exact(src,done+buf@.subrange(*old(start) as int,*final(start) as int),buf@,*final(start),end,*final(total))
            && *old(total)<*final(total)<=target && *final(start)==*old(start)+n,
        !ok ==> *final(start)==*old(start) && *final(total)==*old(total),
{
    let ghost i=*start as int;
    let ok=commit_write(start,boundary,total,n);
    if ok {
        let ghost mid=*start as int;
        assert(buf@.subrange(i,end as int) =~= buf@.subrange(i,mid)+buf@.subrange(mid,end as int));
        assert(src =~= (done+buf@.subrange(i,mid))+buf@.subrange(mid,end as int));
    }
    ok
}
}
