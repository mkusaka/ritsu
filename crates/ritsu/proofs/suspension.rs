include!("roles.rs");
include!("../src/channel/suspension.rs");

macro_rules! checked_suspension {
    (struct Suspended<P,const SEND:bool> { role:RetryRole<SEND>,payload:Option<P>, }
     fn suspend<P,const SEND:bool>($v:ident:P)->Suspended<P,SEND> $init:block
     fn consume_pending<P,const SEND:bool>($s:ident:&mut Suspended<P,SEND>)->P $take:block) => {
        verus! {
            struct Suspended<P,const SEND:bool> {
                role: RetryRole<SEND>,
                payload: Option<P>,
            }
            fn suspend<P,const SEND:bool>($v:P)->(out:Suspended<P,SEND>)
                ensures out.role.ticket.is_none(),out.payload==Some($v),
            $init
            fn consume_pending<P,const SEND:bool>($s:&mut Suspended<P,SEND>)->(out:P)
                requires old($s).payload.is_some(),old($s).role.ticket.is_none(),
                ensures final($s).payload.is_none(),final($s).role==old($s).role,
                    Some(out)==old($s).payload,
            $take
        }
    };
}
suspension!(checked_suspension);

verus! {
// No budget is charged on a registered repoll. Initial budget denial
// cannot move an observer or consume a payload. The first failed queue
// check may unlock before the registration cut below.
fn first_attempt<P,const SEND:bool>(state:&mut Suspended<P,SEND>,park:bool,used:usize,limit:usize,closed:bool)
    ->(out:Option<P>)
    requires old(state).payload.is_some(),old(state).role.ticket.is_none(),
    ensures out.is_some()==(!park && (closed || if SEND {used<limit}else{used>0})),
        out.is_some() ==> out==old(state).payload && final(state).payload.is_none(),
        out.is_none() ==> *final(state)==*old(state),
        final(state).role.ticket.is_none(),
{
    if park {return None;}
    if retry_ready(SEND,closed,used,limit) {Some(consume_pending(state))} else {None}
}

// Invoke the production retry cut and typed mutable route. The payload
// transfer is the linearization point for the internal operation.
fn registered<P,W,const SEND:bool>(state:&mut Suspended<P,SEND>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    wake:W,ready:bool,Ghost(m):Ghost<Owners>,Ghost(f):Ghost<nat>)
    -> (out:(Option<P>,Option<W>))
    requires old(state).payload.is_some(),assigned(m,f,old(state).role.ticket),
        btree_map_wf(old(readers)),btree_map_wf(old(writers)),*old(next)<u128::MAX ||
            ready || queued(if SEND {old(writers)@}else{old(readers)@},old(state).role.ticket),
        live_ok(if SEND {old(writers)@} else {old(readers)@},m.dom(),*old(next)),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        *old(next)<=*final(next)<=*old(next)+1,
        out.0.is_none() && !queued(if SEND {old(writers)@}else{old(readers)@},old(state).role.ticket)
            ==> final(state).role.ticket==Some(*old(next)),
        if SEND {final(readers)@==old(readers)@} else {final(writers)@==old(writers)@},
        advances(m,f,old(state).role.ticket,final(state).role.ticket),
        live_ok(if SEND {final(writers)@}else{final(readers)@},
            update(m,f,old(state).role.ticket,final(state).role.ticket).dom(),*final(next)),
        out.0.is_some()==final(state).role.ticket.is_none(),
        out.0.is_some()==(ready && !queued(if SEND {old(writers)@}else{old(readers)@},old(state).role.ticket)),
        if out.0.is_some() {out.0==old(state).payload && final(state).payload.is_none()}
        else {final(state).payload==old(state).payload &&
            queued(if SEND {final(writers)@}else{final(readers)@},final(state).role.ticket)},
{
    assert(state.role.ticket.is_some() ==> m.contains_key(state.role.ticket.unwrap()));
    assert(!m.contains_key(*next));
    let q=route::<_,SEND>(readers,writers);
    assert(fresh(q@,*next));
    let result=retry_cut!(poll_retry(q,next,&mut state.role.ticket,wake,ready),consume_pending(state));
    proof {
        advance(m,f,old(state).role.ticket,state.role.ticket,*old(next));
        let now=update(m,f,old(state).role.ticket,state.role.ticket);
        assert(q@.dom().subset_of(now.dom()));
        assert(live_ok(q@,now.dom(),*next));
    }
    result
}

// One linear message traverses a failed initial attempt, registration,
// selection and a lost race. Its next transition either commits it or
// returns it for destruction when the future is cancelled.
fn lifecycle<T>(value:T,cancelled:bool)->(out:T)
    ensures out==value,
{
    let (ptr,Tracked(right))=PPtr::new(value);
    let mut state=suspend::<_,true>(ptr);
    let mut r=BTreeMap::<u128,u8>::new();
    let mut w=BTreeMap::<u128,u8>::new();
    let mut counter=0u128;
    let ghost empty=Map::<u128,nat>::empty();
    assert(live_ok(w@,empty.dom(),counter));
    let immediate=first_attempt(&mut state,false,1,1,false);
    assert(immediate.is_none());
    let initial=registered(&mut state,&mut r,&mut w,&mut counter,1,false,Ghost(empty),Ghost(0nat));
    assert(initial.0.is_none());
    let ghost owners=update(empty,0,None,state.role.ticket);
    let old=state.role.ticket;
    let _=extract(&mut w).unwrap();
    assert(live_ok(w@,owners.dom(),counter));
    let lost=registered(&mut state,&mut r,&mut w,&mut counter,2,false,Ghost(owners),Ghost(0nat));
    assert(lost.0.is_none());
    let ghost waiting=update(owners,0,old,state.role.ticket);
    let selected=extract(&mut w).unwrap();
    assert(selected.0==state.role.ticket.unwrap());
    assert(w@ =~= Map::<u128,u8>::empty());
    assert(live_ok(w@,waiting.dom(),counter));
    let returned=if cancelled {
        assert(covers(w@,waiting.dom(),counter,0,1,false,true));
        let _=drop_subscription(&mut state.role,&mut r,&mut w,counter,0,1,false,Ghost(waiting),Ghost(0nat));
        state.payload.unwrap()
    } else {
        let result=registered(&mut state,&mut r,&mut w,&mut counter,3,true,Ghost(waiting),Ghost(0nat));
        result.0.unwrap()
    };
    returned.into_inner(Tracked(right))
}
}
