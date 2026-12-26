// Generic projection of the pool reference held by Acquire, its temporary
// delivery guard, and OwnedPermit. A release returns the reference for
// disposal. Only the credit transfer changes the permit accounting.
include!("credit.rs");
include!("../src/primitives/lease_steps.rs");
macro_rules! checked_lease {
    (fn free_turn($f:ident:usize)->bool $available:block
     fn stage_lease<P>($s:ident:&mut Option<P>,$r:ident:bool)->Option<P> $stage:block
     fn commit_lease<P>($d:ident:&mut Option<P>)->P $commit:block) => {
        verus! {
            fn free_turn($f:usize)->(ok:bool) ensures ok==($f>0), $available
            fn stage_lease<P>($s:&mut Option<P>,$r:bool)->(out:Option<P>)
                requires old($s).is_some(),
                ensures if $r {out==*old($s) && final($s).is_none()}
                    else {out.is_none() && *final($s)==*old($s)},
            $stage
            fn commit_lease<P>($d:&mut Option<P>)->(out:P)
                requires old($d).is_some(),
                ensures Some(out)==*old($d),final($d).is_none(),
            $commit
        }
    }
}
lease_steps!(checked_lease);

verus! {
fn acquire_lease<W,P>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    free:&mut usize,wake:W,source:&mut Option<P>,Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>,cap:usize)->(out:(Option<P>,Option<W>))
    requires btree_map_wf(old(q)),*old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,old(source).is_some(),
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),out.0.is_some()==final(ticket).is_none(),
        if out.0.is_some() {out.0==*old(source) && final(source).is_none()}
        else {*final(source)==*old(source)},
        balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),held+if out.0.is_some() {1nat}else{0nat},cap),
        old(ticket).is_none() ==> (out.0.is_some()==(*old(free)>0)),
        *final(free)+(if old(ticket).is_none() && out.0.is_some() {1int}else{0int})==*old(free),
        *final(next)==*old(next)+(if old(ticket).is_none() && !out.0.is_some() {1int}else{0int}),
        !out.0.is_some() ==> *final(ticket)==if old(ticket).is_some(){*old(ticket)}else{Some(*old(next))},
        out.0.is_some() ==> final(q)@==old(q)@ && out.1==Some(wake),
        out.0.is_none() ==> final(q)@==old(q)@.insert(final(ticket).unwrap(),wake)
            && out.1==if old(ticket).is_some() {Some(old(q)@[old(ticket).unwrap()])} else {None},
        old(ticket).is_some() ==> final(q)@.dom()==old(q)@.dom()
            && out.0.is_some()==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> final(q)@.dom()==if out.0.is_some() {
            old(q)@.dom()
        } else {old(q)@.dom().insert(*old(next))},
{
    let (ready,old_wake)=attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap);
    let mut delivery=stage_lease(source,ready);
    if ready {
        let permit=commit_lease(&mut delivery);
        assert(delivery.is_none());
        (Some(permit),old_wake)
    } else {
        assert(delivery.is_none());
        (None,old_wake)
    }
}

fn release_lease<W,P>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,cap:usize,
    permit:P,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>)->(out:(P,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),held>0,
    ensures btree_map_wf(final(q)),balanced(final(q)@,live,next,*final(free),(held-1) as nat,cap),
        out.0==permit,given(old(q)@,*old(free),final(q)@,*final(free),out.1,false),
{
    let wake=release_owned(q,free,next,cap,Ghost(live),Ghost(held));
    (permit,wake)
}
}
