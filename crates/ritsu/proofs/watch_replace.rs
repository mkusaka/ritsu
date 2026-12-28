// The tracked payload represents the reference owned by the history.
// Independent subscriber clones stay outside this lock-boundary cut.
#![feature(proc_macro_hygiene)]
include!("support/fanout.rs");
#[path = "../src/channel/fanout/update.rs"]
mod update;
use vstd::simple_pptr::PointsTo;

verus! {
enum Decision<T> { Rejected(T), Conflict(T), Published(T) }

spec fn held<T>(q:&VecDeque<(PPtr<T>,usize)>,owner:PointsTo<T>)->bool {
    &&& owner.is_init()
    &&& q@.len()==1
    &&& q@[0]==(owner.pptr(),0usize)
}

// Stop just before unlocking. A conflict retains the unpublished input
// for disposal, leaving the entire live table unchanged.
fn replace_owned<T>(q:&mut VecDeque<(PPtr<T>,usize)>,Tracked(owner):Tracked<PointsTo<T>>,
    revision:&mut u64,closed:&mut bool,expected:Option<u64>,input:T)
    ->(out:(Decision<T>,Tracked<PointsTo<T>>))
    requires held(old(q),owner),*old(revision)==u64::MAX ==> *old(closed),
    ensures held(final(q),out.1@),*final(revision)==u64::MAX ==> *final(closed),
        if *old(closed) || (expected.is_some() && expected!=Some(*old(revision))) {
            &&& final(q)@==old(q)@ && out.1@==owner
            &&& *final(revision)==*old(revision) && *final(closed)==*old(closed)
            &&& if *old(closed) {out.0==Decision::Rejected(input)}
                else {out.0==Decision::Conflict(input)}
        } else {
            &&& *final(revision)==*old(revision)+1
            &&& *final(closed)==(*final(revision)==u64::MAX)
            &&& out.1@.value()==input && out.0==Decision::Published(owner.value())
        },
{
    let (next,sealed)=match update::prepare(*revision,*closed,expected) {
        update::Update::Closed=>return (Decision::Rejected(input),Tracked(owner)),
        update::Update::Conflict=>return (Decision::Conflict(input),Tracked(owner)),
        update::Update::Publish(next,sealed)=>(next,sealed),
    };
    let (ptr,Tracked(fresh))=PPtr::new(input);
    let (old_value,_)=append(q,1,(ptr,0usize)).unwrap();
    *revision=next;
    *closed=sealed;
    (Decision::Published(old_value.into_inner(Tracked(owner))),Tracked(fresh))
}

fn modify_commit<T,D:Fn(T),N:Fn()>(q:&mut VecDeque<(PPtr<T>,usize)>,
    Tracked(owner):Tracked<PointsTo<T>>,revision:&mut u64,closed:&mut bool,
    seen:u64,input:T,discard:D,notify:N)
    ->(out:(Result<Option<T>,T>,Tracked<PointsTo<T>>))
    requires held(old(q),owner),*old(revision)==u64::MAX ==> *old(closed),
        seen<=*old(revision),discard.requires((input,)),notify.requires(()),
    ensures held(final(q),out.1@),*final(revision)==u64::MAX ==> *final(closed),
        seen<=*final(revision),out.0.is_err()==*old(closed),
        if *old(closed) {
            &&& out.0==Err::<Option<T>,T>(input) && out.1@==owner && *final(closed)
            &&& final(q)@==old(q)@ && *final(revision)==*old(revision)
        } else if seen!=*old(revision) {
            &&& out.0==Ok::<Option<T>,T>(None)
            &&& out.1@==owner && final(q)@==old(q)@
            &&& *final(revision)==*old(revision) && !*final(closed)
            &&& discard.ensures((input,),())
            &&& u64::MAX-*final(revision)<u64::MAX-seen
        } else {
            &&& out.0==Ok::<Option<T>,T>(Some(owner.value())) && out.1@.value()==input
            &&& *final(revision)==seen+1 && notify.ensures((),())
        },
{
    let (decision,live)=replace_owned(q,Tracked(owner),revision,closed,Some(seen),input);
    match decision {
        Decision::Rejected(value)=>(Err(value),live),
        Decision::Conflict(value)=>{
            discard(value);
            (Ok(None),live)
        },
        Decision::Published(previous)=>{
            notify();
            (Ok(Some(previous)),live)
        },
    }
}
}

verus! {
// One competing send_replace between snapshot and commit. Closing on
// u64::MAX takes priority over a stale-version retry. Both branches
// preserve the competitor's value and the displaced reference.
fn stale_attempt<T,D:Fn(T),N:Fn() + Copy>(q:&mut VecDeque<(PPtr<T>,usize)>,
    Tracked(owner):Tracked<PointsTo<T>>,revision:&mut u64,closed:&mut bool,
    competitor:T,input:T,discard:D,notify:N)
    ->(out:(T,Option<T>,Tracked<PointsTo<T>>))
    requires held(old(q),owner),!(*old(closed)),*old(revision)<u64::MAX,
        discard.requires((input,)),notify.requires(()),
    ensures held(final(q),out.2@),out.2@.value()==competitor,out.0==owner.value(),
        *final(revision)==*old(revision)+1,*final(closed)==(*final(revision)==u64::MAX),
        notify.ensures((),()),
        if *final(closed) {out.1==Some(input)} else {
            out.1.is_none() && discard.ensures((input,),())
        },
{
    let seen=*revision;
    let (decision,live)=replace_owned(q,Tracked(owner),revision,closed,None,competitor);
    let displaced=match decision {
        Decision::Published(old_value)=>old_value,
        Decision::Rejected(other)=>{assert(false);other},
        Decision::Conflict(other)=>{assert(false);other},
    };
    notify();
    let (result,current)=modify_commit(q,live,revision,closed,seen,input,discard,notify);
    let rejected=match result {
        Err(stale)=>Some(stale),
        Ok(old_value)=>{assert(old_value.is_none());None},
    };
    (displaced,rejected,current)
}
}

verus! {
// Replay any finite prefix with one competing publication per attempt.
// The matching displacement sequence rules out duplicated references.
// Additional intervening commits can only shorten the serial budget.
#[verifier::rlimit(20)]
fn conflict_prefix<T,D:Fn(T) + Copy,N:Fn() + Copy>(
    q:&mut VecDeque<(PPtr<T>,usize)>,Tracked(owner):Tracked<PointsTo<T>>,
    revision:&mut u64,closed:&mut bool,inputs:&mut VecDeque<(T,T)>,discard:D,notify:N)
    ->(out:(Vec<T>,Option<T>,Tracked<PointsTo<T>>))
    requires held(old(q),owner),!*old(closed),*old(revision)<u64::MAX,
        forall|candidate:T| #[trigger] discard.requires((candidate,)),notify.requires(()),
    ensures held(final(q),out.2@),*final(revision)==*old(revision)+out.0@.len(),
        *final(closed)==(*final(revision)==u64::MAX),out.1.is_some()==*final(closed),
        final(inputs)@==old(inputs)@.skip(out.0@.len() as int),
        final(inputs)@.len()+out.0@.len()==old(inputs)@.len(),
        *final(closed) || final(inputs)@.len()==0,
        out.2@.value()==if out.0@.len()==0 {owner.value()} else {old(inputs)@[out.0@.len()-1].0},
        out.1.is_some() ==> out.1==Some(old(inputs)@[out.0@.len()-1].1),
        forall|i:int| #![trigger out.0@[i]] 0<=i<out.0@.len() ==>
            out.0@[i]==if i==0 {owner.value()} else {old(inputs)@[i-1].0},
{
    let ghost start=owner.value();
    let ghost schedule=inputs@;
    let ghost base=*revision;
    let tracked mut current=owner;
    let mut displaced=Vec::new();
    let mut rejected=None;
    while !*closed && inputs.len()>0
        invariant held(q,current),*revision==base+displaced@.len(),
            *closed==(*revision==u64::MAX),rejected.is_some()==*closed,
            inputs@==schedule.skip(displaced@.len() as int),
            inputs@.len()+displaced@.len()==schedule.len(),
            current.value()==if displaced@.len()==0 {start} else {schedule[displaced@.len()-1].0},
            rejected.is_some() ==> rejected==Some(schedule[displaced@.len()-1].1),
            forall|i:int| #![trigger displaced@[i]] 0<=i<displaced@.len() ==>
                displaced@[i]==if i==0 {start} else {schedule[i-1].0},
            forall|candidate:T| #[trigger] discard.requires((candidate,)),notify.requires(()),
        decreases u64::MAX-*revision,
    {
        let ghost n=displaced@.len();
        let (new_value,candidate)=inputs.pop_front().unwrap();
        assert((new_value,candidate)==schedule[n as int]);
        let (old_value,left,Tracked(next))=stale_attempt(q,Tracked(current),revision,closed,
            new_value,candidate,discard,notify);
        proof {current=next;}
        displaced.push(old_value);
        rejected=left;
        assert(inputs@ =~= schedule.skip(displaced@.len() as int));
    }
    (displaced,rejected,Tracked(current))
}
}
