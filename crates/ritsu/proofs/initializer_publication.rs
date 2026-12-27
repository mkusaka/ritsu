// Publish before waking readers. A reader callback failure cannot bypass
// the initializer mutex's final handoff during unwinding.
include!("initialization.rs");
include!("support/failure.rs");
include!("shared/visits.rs");
include!("../../verus-async/src/cancellation.rs");
#[path = "../src/primitives/finish_steps.rs"]
mod finish_steps;
use vstd::atomic::{PAtomicBool, PermissionBool};

verus! {
// The Vec records the order of into_values for the visitor proof. It
// does not represent an allocation by the runtime. Fix any target key,
// including a waiter whose waker compares equal to another's.
#[verifier::spinoff_prover]
fn ordered_values<W>(queue:BTreeMap<u128,W>,target:u128)->(items:Vec<W>)
    requires btree_map_wf(&queue),queue@.contains_key(target),
        queue@.dom().len()<=usize::MAX,
    ensures items.len()==queue@.dom().len(),ahead(queue@,target).len()<items.len(),
        items@[ahead(queue@,target).len() as int]==queue@[target],
{
    let ghost start=queue@;
    let ghost rank=ahead(start,target).len();
    let mut remaining=queue;
    let mut values=Vec::<W>::new();
    assert(start.contains_key(target));
    loop
        invariant
            start==queue@,start.contains_key(target),rank==ahead(start,target).len(),
            btree_map_wf(&remaining),
            start.dom().len()<=usize::MAX,
            values.len()+remaining@.dom().len()==start.dom().len(),
            if remaining@.contains_key(target) {
                values.len()+ahead(remaining@,target).len()==rank && remaining@[target]==start[target]
            } else {
                rank<values.len() && values@[rank as int]==start[target]
            },
        decreases remaining@.dom().len(),
    {
        let ghost before=remaining@;
        let Some((key,observer))=extract(&mut remaining) else {
            assert(remaining@ =~= Map::<u128,W>::empty());
            assert(before==remaining@);
            assert(!before.contains_key(target));
            assert(remaining@.dom().len()==0);
            assert(values.len()==start.dom().len());
            assert(rank<values.len());
            return values;
        };
        proof {
            assert(remaining@.dom() =~= before.dom().remove(key));
            assert(remaining@.dom().len()+1==before.dom().len());
            if before.contains_key(target) {
                if key==target {
                    assert(ahead(before,target) =~= Set::<u128>::empty());
                    assert(rank==values.len());
                } else {
                    assert(key<target);
                    rank_after_removal(before,key,target);
                }
            }
        }
        values.push(observer);
    }
}
}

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
// Quantify over a physical registered token and arbitrary detached
// observer order. Only the signal identity and eligibility are required.
// Callbacks may change the mutex queue, so supply its release-time cut.
#[verifier::spinoff_prover]
fn publish_ranked<T,W,M,F,R:Fn(W)->Outcome<F>,D:Fn(F),A:FnOnce(M),B:FnOnce(M)>(
    value:T,slot:&mut Option<T>,token:&mut Option<PAtomicBool>,
    Tracked(state):Tracked<&mut PermissionBool>,readers:&mut BTreeMap<u128,W>,target:u128,
    run:R,dispose:D,locks:&mut BTreeMap<u128,M>,turn:&mut Option<()>,reserved:&mut bool,
    next:u128,guarded:A,ordinary:B)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Option<(u128,M)>>))
    requires old(slot).is_none(),old(token).is_some(),
        old(state).id()==old(token).unwrap().id(),!old(state).value(),
        btree_map_wf(old(readers)),old(readers)@.contains_key(target),
        old(readers)@.dom().len()<=usize::MAX,
        forall|w:W| #[trigger] run.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
        forall|m:M| #[trigger] guarded.requires((m,)),
        forall|m:M| #[trigger] ordinary.requires((m,)),
        old(turn).is_none(),!*old(reserved),btree_map_wf(old(locks)),
        valid(old(locks)@,old(locks)@.dom(),next,false,false),
    ensures *final(slot)==Some(value),final(token).is_none(),
        final(state).value(),final(state).id()==old(state).id(),
        btree_map_wf(final(readers)),final(readers)@==Map::<u128,W>::empty(),
        out.1@.len()==old(readers)@.dom().len(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        ahead(old(readers)@,target).len()<out.1@.len(),
        run.ensures((old(readers)@[target],),out.1@[ahead(old(readers)@,target).len() as int]),
        final(turn).is_some(),btree_map_wf(final(locks)),
        valid(final(locks)@,old(locks)@.dom(),next,true,*final(reserved)),
        selected(old(locks)@,final(locks)@,out.2@),
        if let Some((_,wake))=out.2@ {
            if out.0.is_some() {guarded.ensures((wake,),())}
            else {ordinary.ensures((wake,),())}
        } else {true},
{
    let ghost rank=ahead(readers@,target).len() as int;
    *slot=Some(value);
    let flag=publish_observers(token).unwrap();
    let permission=Tracked(state);
    let batch=sticky_broadcast!(publish flag.swap(permission,true),detach(readers)).unwrap();
    let items=ordered_values(batch,target);
    let ghost list=items@;
    let (saved,log)=visit_all(items,run,dispose);
    proof {
        earliest(log@);
        assert(run.ensures((list[rank],),log@[rank]));
    }
    let ghost live=locks@.dom();
    let chosen=return_guard(turn,(),locks,reserved,next,Ghost(live));
    let ghost delivered=chosen;
    if let Some((_,wake))=chosen {
        finish_steps::finish_one(wake,saved.is_some(),guarded,ordinary);
    }
    (saved,log,Ghost(delivered))
}
}
