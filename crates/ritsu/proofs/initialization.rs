// Reuse the concrete mutex cuts, queue and cancellation rights.
include!("mutex.rs");
include!("../src/sync/init_steps.rs");
macro_rules! checked_init {
    ($state:item fn init_step($p:ident:bool,$t:ident:bool)->Init $init:block
     fn redirect($s:ident:bool,$id:ident:u128,$e:ident:u128)->bool $forward:block) => {
        verus! {
            $state
            fn init_step($p:bool,$t:bool)->(out:Init)
                ensures (out==Init::Read)==$p, (out==Init::Run)==(!$p && $t),
                    (out==Init::Acquire)==(!$p && !$t),
            $init
            fn redirect($s:bool,$id:u128,$e:u128)->(out:bool)
                ensures out==($s && $e<=$id),
            $forward
        }
    }
}
init_steps!(checked_init);

verus! {
// OnceLock publication is represented by an immutable occupied slot.
// The held mutex guard covers the entire initialization attempt.
fn recheck<T>(published:Option<T>)->(action:Init)
    ensures (action==Init::Run)==published.is_none(),
        (action==Init::Read)==published.is_some(),
{
    let mut queue=BTreeMap::<u128,u8>::new();
    let mut next=0u128;
    let mut slot=Some(());
    let mut reserved=false;
    let mut ticket=None;
    let action=init_step(false,false);
    assert(action==Init::Acquire);
    let owns=take_unreserved(&mut slot,reserved).is_some();
    let run=init_step(false,owns);
    assert(run==Init::Run);
    assert(fresh(queue@,next));
    let blocked=poll_lock(&mut slot,&mut reserved,&mut queue,&mut next,&mut ticket,1);
    assert(blocked.0.is_none() && ticket==Some(0u128));
    slot=Some(());
    assert(queue@.contains_key(0u128));
    assert(!Map::<u128,u8>::empty().contains_key(0u128));
    let selected=select_lock(&mut queue,&mut reserved);
    assert(selected.is_some());
    assert(selected.unwrap().0==0u128);
    assert(queue@ =~= Map::<u128,u8>::empty());
    assert(fresh(queue@,next));
    let granted=poll_lock(&mut slot,&mut reserved,&mut queue,&mut next,&mut ticket,2);
    assert(granted.0.is_some() && slot.is_none() && ticket.is_none());
    init_step(published.is_some(),granted.0.is_some())
}

// If a broadcast already detached the waiter's round, a later
// cancellation cannot wake a new arrival. Otherwise only a selected
// single-wake right may transfer to the next pending predecessor.
fn abandon_condition<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,end:u128)
    -> (out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)), old(ticket).is_some(),
        forall|i:u128| #[trigger] old(q)@.contains_key(i) ==> i>=end,
    ensures btree_map_wf(final(q)), final(ticket).is_none(),
        old(ticket).unwrap()<end ==> final(q)@==old(q)@ && out==(None::<W>,None::<(u128,W)>),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        out.1.is_some() ==> out.0.is_none() && old(ticket).unwrap()>=end
            && old(q)@.contains_key(out.1.unwrap().0) && final(q)@==old(q)@.remove(out.1.unwrap().0),
{
    let id=ticket.unwrap();
    let (old_observer,selected)=abandon(q,ticket);
    if selected { assert(q@ =~= old(q)@); }
    let wake=if redirect(selected,id,end) {extract(q)} else {None};
    (old_observer,wake)
}

fn closed_round<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,first:W,later:W)
    -> (out:(W,W))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), *old(next)<u128::MAX-1,
    ensures out==(first,later),
{
    let mut ticket=Some(book(q,next,first));
    let end=*next;
    let mut batch=detach(q);
    assert(fresh(q@,*next));
    let id=book(q,next,later);
    let old=withdraw(&mut batch,ticket.unwrap()).unwrap();
    let (retired,forwarded)=abandon_condition(q,&mut ticket,end);
    assert(retired.is_none() && forwarded.is_none());
    let new=withdraw(q,id).unwrap();
    (old,new)
}
}
