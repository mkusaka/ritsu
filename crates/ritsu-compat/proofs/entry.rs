use vstd::prelude::*;
use vstd::std_specs::hash::hash_map_wf;
use std::collections::HashMap;
include!("../src/entry_steps.rs");

macro_rules! check_entry {
    (fn next_task_id($i:ident:u64)->Option<u64> $next:block
     fn reserve_task<T>($a:ident:$ta:ty,$j:ident:u64) $reserve:block
     fn publish_task<T>($b:ident:$tb:ty,$t:ident:T)->Option<T> $publish:block
     fn retire_task<T>($c:ident:$tc:ty,$l:ident:u64)->Option<Option<T>> $retire:block) => {
        verus! {
            broadcast use vstd::std_specs::hash::group_hash_axioms;
            fn next_task_id($i:u64)->(out:Option<u64>)
                ensures match out {Some(n)=>n as int==$i+1,None=>$i==u64::MAX},
            $next
            fn reserve_task<T>($a:$ta,$j:u64)
                requires hash_map_wf(old($a)), !old($a)@.contains_key($j),
                ensures hash_map_wf(final($a)), final($a)@==old($a)@.insert($j,None),
            $reserve
            fn publish_task<T>($b:$tb,$t:T)->(out:Option<T>)
                requires match $b { Some(slot)=>slot.is_none(),None=>true },
                ensures match $b {
                    Some(slot)=>*final(slot)==Some($t) && out.is_none(),
                    None=>out==Some($t),
                },
            $publish
            fn retire_task<T>($c:$tc,$l:u64)->(out:Option<Option<T>>)
                requires hash_map_wf(old($c)),
                ensures hash_map_wf(final($c)), final($c)@==old($c)@.remove($l),
                    out==if old($c)@.contains_key($l) {Some(old($c)@[$l])} else {None},
            $retire
        }
    };
}
entry_steps!(check_entry);
fn main() {}

// At the linearization point get_mut grants the unique slot reference
// or reports an earlier retirement. Either order returns the handle.
use vstd::simple_pptr::PPtr;
verus! {
fn recover<T>(value:T, early:bool)->(out:T)
    ensures out==value,
{
    let (handle,Tracked(right))=PPtr::new(value);
    let mut slot=None;
    let released=publish_task(if early {None} else {Some(&mut slot)}, handle);
    let owned=if early { released.unwrap() } else { slot.unwrap() };
    owned.into_inner(Tracked(right))
}
}
