// Publish before waking readers. A reader callback failure cannot bypass
// the initializer mutex's final handoff during unwinding.
include!("initialization.rs");
include!("support/failure.rs");
include!("shared/visits.rs");
include!("../../verus-async/src/cancellation.rs");
#[path = "../src/primitives/finish_steps.rs"]
mod finish_steps;
use vstd::atomic::PAtomicBool;

verus! {
// Exercise the real token swap and queue detachment for two observers.
// Extracting the two booked IDs in order models BTreeMap::into_values.
fn publish_two<T,W,F,R:Fn(W)->Outcome<F>,D:Fn(F)>(
    value:T,slot:&mut Option<T>,first:W,later:W,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires old(slot).is_none(),
        forall|w:W| #[trigger] run.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures *final(slot)==Some(value),out.1@.len()==2,
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        run.ensures((first,),out.1@[0]),run.ensures((later,),out.1@[1]),
{
    let mut signals=None;
    let first_token=subscribe_cell(&mut signals,slot.is_some(),1);
    let second_token=subscribe_cell(&mut signals,slot.is_some(),2);
    let (flag,Tracked(mut state))=PAtomicBool::new(false);
    let mut observers=BTreeMap::<u128,W>::new();
    let mut next=0u128;
    let a=book(&mut observers,&mut next,first);
    let b=book(&mut observers,&mut next,later);
    *slot=Some(value);
    let published=publish_observers(&mut signals);
    assert(published==Some(1u64) && first_token==published && second_token==published);
    let permission=Tracked(&mut state);
    let detached=sticky_broadcast!(publish flag.swap(permission,true),
        detach(&mut observers));
    assert(observers@ =~= Map::empty());
    let mut batch=detached.unwrap();
    let x=withdraw(&mut batch,a).unwrap();
    let y=withdraw(&mut batch,b).unwrap();
    assert(batch@ =~= Map::empty());
    let mut items=Vec::new();
    items.push(x);
    items.push(y);
    let ghost list=items@;
    let (saved,log)=visit_all(items,run,dispose);
    proof {
        earliest(log@);
        assert(list[0]==first && list[1]==later);
        assert(run.ensures((list[0],),log@[0]));
        assert(run.ensures((list[1],),log@[1]));
    }
    (saved,log)
}
}

verus! {
// The mutex queue at guard destruction is an independent input: a
// reader callback can cancel or register other initializers. The guarded
// adapter absorbs any additional panic when unwinding is already active.
#[verifier::spinoff_prover]
fn publish_and_release<T,W,M,F,R:Fn(W)->Outcome<F>,D:Fn(F),A:FnOnce(M),B:FnOnce(M)>(
    value:T,slot:&mut Option<T>,first:W,later:W,run:R,dispose:D,
    locks:&mut BTreeMap<u128,M>,turn:&mut Option<()>,reserved:&mut bool,
    next:u128,guarded:A,ordinary:B)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Option<(u128,M)>>))
    requires old(slot).is_none(),
        forall|w:W| #[trigger] run.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
        forall|m:M| #[trigger] guarded.requires((m,)),
        forall|m:M| #[trigger] ordinary.requires((m,)),
        old(turn).is_none(),!*old(reserved),btree_map_wf(old(locks)),
        valid(old(locks)@,old(locks)@.dom(),next,false,false),
    ensures *final(slot)==Some(value),out.1@.len()==2,
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        run.ensures((first,),out.1@[0]),run.ensures((later,),out.1@[1]),
        final(turn).is_some(),btree_map_wf(final(locks)),
        valid(final(locks)@,old(locks)@.dom(),next,true,*final(reserved)),
        selected(old(locks)@,final(locks)@,out.2@),
        if let Some((_,wake))=out.2@ {
            if out.0.is_some() {guarded.ensures((wake,),())}
            else {ordinary.ensures((wake,),())}
        } else {true},
{
    let (saved,log)=publish_two(value,slot,first,later,run,dispose);
    let ghost live=locks@.dom();
    let chosen=return_guard(turn,(),locks,reserved,next,Ghost(live));
    let ghost delivered=chosen;
    if let Some((_,wake))=chosen {
        finish_steps::finish_one(wake,saved.is_some(),guarded,ordinary);
    }
    (saved,log,Ghost(delivered))
}
}
