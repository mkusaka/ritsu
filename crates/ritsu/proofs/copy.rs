// Confirmed output and unread bytes partition the source prefix.
include!("buffered.rs");
include!("../src/io/copy_steps.rs");
macro_rules! checked_copy {
    (fn room($c:ident:usize,$t:ident:u64)->usize $room:block
     fn commit_write($s:ident:&mut usize,$e:ident:usize,$b:ident:&mut u64,$n:ident:usize)->bool $write:block) => {
        verus! {
            fn room($c:usize,$t:u64)->(out:usize)
                ensures out<=$c,$t as int+out<=u64::MAX,
                    out==0 <==> $c==0 || $t==u64::MAX,
                    out<$c ==> $t as int+out==u64::MAX,
            $room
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
    let n=room(buf.len(),total);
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
