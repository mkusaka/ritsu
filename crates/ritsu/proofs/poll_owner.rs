use vstd::prelude::*;
use vstd::std_specs::btree::*;
use std::collections::BTreeMap;
include!("../src/io/poll_steps.rs");
macro_rules! checked {
    (fn poll_key($h:ident:u64)->Option<u64> $body:block
    fn retire<T>($m:ident:&mut BTreeMap<u64,T>,$id:ident:u64)->Option<T> $pop:block) => {
        verus! {
            fn poll_key($h:u64)->(out:Option<u64>)
                ensures out.is_none() <==> $h==u64::MAX,
                    out.is_some() ==> out.unwrap()==$h+1,
            $body
            fn retire<T>($m:&mut BTreeMap<u64,T>,$id:u64)->(out:Option<T>)
                requires btree_map_wf(old($m)),
                ensures btree_map_wf(final($m)),
                    final($m)@==old($m)@.remove($id),
                    out==if old($m)@.contains_key($id){Some(old($m)@[$id])}else{None},
            $pop
        }
    };
}
poll_steps!(checked);

verus! {
// Cancellation and delivery use the same removal operation. A poll
// snapshot may still see the old fd after either one takes the entry.
fn stale<T>(m:&mut BTreeMap<u64,T>,key:u64,high:u64,value:T)->(out:(T,T))
    requires btree_map_wf(old(m)),old(m)@.contains_key(key),key<=high<u64::MAX,
        forall|k:u64| #[trigger] old(m)@.contains_key(k) ==> k<=high,
    ensures out==(old(m)@[key],value), final(m)@==old(m)@.remove(key),
{
    let original=retire(m,key).unwrap();
    let next=poll_key(high).unwrap();
    assert(!old(m)@.contains_key(next));
    let _=m.insert(next,value);
    let late=retire(m,key);
    assert(late.is_none());
    let fresh=retire(m,next).unwrap();
    assert(m@ =~= old(m)@.remove(key));
    (original,fresh)
}
}
fn main(){}
