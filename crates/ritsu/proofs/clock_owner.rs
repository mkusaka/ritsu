include!("deadline.rs");
include!("../src/io/clock_owner.rs");
macro_rules! verify_owner {
    (fn detach_worker<T>($w:ident:&mut Option<T>,$e:ident:bool,$s:ident:bool)->Option<T> $body:block
     fn drives_clock($t:ident:Option<bool>)->bool $drive:block) => {
        verus! {
            fn detach_worker<T>($w:&mut Option<T>,$e:bool,$s:bool)->(out:Option<T>)
                ensures if $e && !$s {out==*old($w) && final($w).is_none()}
                    else {out.is_none() && *final($w)==*old($w)},
            $body
            fn drives_clock($t:Option<bool>)->(out:bool)
                ensures out <==> $t==Some(true),
            $drive
        }
    };
}
clock_owner!(verify_owner);

verus! {
// Enrollment and shutdown serialize on one mutex. If the active
// thread changes, the old one must leave the new tree untouched.
fn race<W>(value:W,first:bool,self_join:bool,old_id:u64,new_id:u64)->(out:W)
    requires old_id!=new_id,
    ensures out==value,
{
    let mut owner=Some(old_id);
    let mut entry=Some(value);
    let mut q=BTreeMap::<K,W>::new();
    if first {
        let _=update_timer(&mut q,(1,1),entry.take().unwrap(),false);
    }
    let retired=detach_worker(&mut owner,q.is_empty(),self_join);
    if retired.is_some() {
        assert(!first && !self_join);
        owner=Some(new_id);
    }
    if !first {
        let _=update_timer(&mut q,(1,1),entry.take().unwrap(),false);
    }
    let current=owner.unwrap();
    let old=drives_clock(Some(current==old_id));
    let new=drives_clock(Some(current==new_id));
    assert(old!=new && old==retired.is_none());
    let (_,delivered)=check_clock(&mut q,1);
    assert(q@ =~= Map::<K,W>::empty());
    delivered.unwrap()
}
}
