macro_rules! check_clear {
    (fn clear_bytes($b:ident:&mut [u8]){
        let mut $index:ident=0usize;
        while $i:ident<$bytes:ident.len() $body:block
    })=>{
        verus! {
            fn clear_bytes($b:&mut [u8])
                ensures final($b).len()==old($b).len(),
                    forall|j:int|0<=j<final($b).len() ==> #[trigger] final($b)@[j]==0,
            {
                let mut $index=0usize;
                while $i<$bytes.len()
                    invariant $index<=$b.len(),$b.len()==old($b).len(),
                        forall|j:int|0<=j<$index ==> #[trigger] $b@[j]==0,
                    decreases $b.len()-$index,
                $body
            }
        }
    };
}
clear_steps!(check_clear);

verus! {
// Every buffer in storage is covered by exactly one available credit,
// selected waiter, checked-out permit awaiting pop, or unpublished return.
// The last category accounts for the step between push and grant.
spec fn covered(len:nat,free:usize,selected:nat,held:nat,unpublished:nat)->bool{
    len==free+selected+held+unpublished
}

fn cache_return(cache:&mut Vec<Vec<u8>>,mut dirty:Vec<u8>,free:usize,
    Ghost(s):Ghost<nat>,Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>)
    requires old(cache).len()<usize::MAX,covered(old(cache)@.len(),free,s,h,u),
    ensures covered(final(cache)@.len(),free,s,h,u+1),
        final(cache)@.len()==old(cache)@.len()+1, final(cache)@.drop_last()==old(cache)@,
        final(cache)@.last().len()==dirty.len(),
        forall|j:int|0<=j<dirty.len() ==> #[trigger] final(cache)@.last()@[j]==0,
{
    clear_bytes(dirty.as_mut_slice());
    recycle(cache,dirty);
    assert(cache@.drop_last() =~= old(cache)@);
}
}
