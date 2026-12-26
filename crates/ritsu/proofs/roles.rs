include!("delivery.rs");
include!("../src/channel/retry_role.rs");
macro_rules! checked_role {
    (struct RetryRole<const SEND:bool> {ticket:Option<u128>,}
     fn new_role<const SEND:bool>() -> RetryRole<SEND> $init:block
     fn route<'a,Q,const SEND:bool>($r:ident:&'a mut Q,$w:ident:&'a mut Q)-> &'a mut Q $side:block) => {
        verus! {
            struct RetryRole<const SEND:bool> {ticket:Option<u128>}
            fn new_role<const SEND:bool>()->(out:RetryRole<SEND>)
                ensures out.ticket.is_none(),
            $init
            fn route<'a,Q,const SEND:bool>($r:&'a mut Q,$w:&'a mut Q)->(out:&'a mut Q)
                ensures if SEND {
                    *out==*old($w) && *final(out)==*final($w) && *final($r)==*old($r)
                } else {
                    *out==*old($r) && *final(out)==*final($r) && *final($w)==*old($w)
                },
            $side
        }
    };
}
retry_role!(checked_role);

verus! {
// The identity names one future lifetime, independent of its address.
// Maps are local to a channel and direction. A detached callback retains
// the ticket association until the suspended poll resumes or is dropped.
type Owners=Map<u128,nat>;
spec fn assigned(m:Owners,f:nat,t:Option<u128>)->bool {
    &&& t.is_some() ==> m.contains_key(t.unwrap()) && m[t.unwrap()]==f
    &&& forall|k:u128| #[trigger] m.contains_key(k) && m[k]==f ==> t==Some(k)
}
proof fn owner_at(m:Owners,f:nat,t:Option<u128>,k:u128)
    requires assigned(m,f,t),
    ensures (m.contains_key(k) && m[k]==f) == (t==Some(k)),
{
    if m.contains_key(k) && m[k]==f {
        assert(t==Some(k));
    }
}
spec fn update(m:Owners,f:nat,old:Option<u128>,new:Option<u128>)->Owners {
    let rest=match old {Some(k)=>m.remove(k),None=>m};
    match new {Some(k)=>rest.insert(k,f),None=>rest}
}
spec fn advances(m:Owners,f:nat,old:Option<u128>,new:Option<u128>)->bool {
    let after=update(m,f,old,new);
    &&& after.dom()==revised(m.dom(),old,new)
    &&& assigned(after,f,new)
    &&& forall|peer:nat,t:Option<u128>| peer!=f && #[trigger] assigned(m,peer,t)
        ==> assigned(after,peer,t)
}

proof fn advance(m:Owners,f:nat,old:Option<u128>,new:Option<u128>,next:u128)
    requires assigned(m,f,old),new.is_none() || new==old || new==Some(next),!m.contains_key(next),
    ensures advances(m,f,old,new),
{
    let after=update(m,f,old,new);
    assert(after.dom() =~= revised(m.dom(),old,new));
    assert forall|k:u128| #![trigger after.dom().contains(k)] ((after.dom().contains(k) && after[k]==f) == (new==Some(k))) by {
        owner_at(m,f,old,k);
    }
    assert forall|peer:nat,t:Option<u128>|peer!=f && #[trigger] assigned(m,peer,t)
        implies assigned(after,peer,t) by {
        assert forall|k:u128| #![trigger after.dom().contains(k)] ((after.dom().contains(k) && after[k]==peer) == (t==Some(k))) by {
            owner_at(m,peer,t,k);
            owner_at(m,f,old,k);
        }
    }
}

fn begin<const SEND:bool>(Ghost(m):Ghost<Owners>,Ghost(f):Ghost<nat>)->(out:RetryRole<SEND>)
    requires forall|k:u128| #[trigger] m.dom().contains(k) ==> m[k]!=f,
    ensures assigned(m,f,out.ticket),
{
    new_role::<SEND>()
}

fn suspend_send<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,value:&mut Option<T>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:u128,wn:&mut u128,
    role:&mut RetryRole<true>,wake:W,Ghost(rl):Ghost<Owners>,Ghost(wl):Ghost<Owners>,Ghost(f):Ghost<nat>)
    ->(out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),old(value).is_some(),
        covers(old(readers)@,rl.dom(),rn,old(fifo)@.len() as int,limit,closed,false),
        covers(old(writers)@,wl.dom(),*old(wn),old(fifo)@.len() as int,limit,closed,true),
        may_poll(old(writers)@,old(role).ticket,*old(wn),closed,old(fifo)@.len(),limit,true),assigned(wl,f,old(role).ticket),
    ensures advances(wl,f,old(role).ticket,final(role).ticket),
        covers(final(readers)@,rl.dom(),rn,final(fifo)@.len() as int,limit,closed,false),
        covers(final(writers)@,update(wl,f,old(role).ticket,final(role).ticket).dom(),*final(wn),
            final(fifo)@.len() as int,limit,closed,true),
        out.0.is_some()==final(value).is_none(),out.0.is_some()==final(role).ticket.is_none(),
        out.0.is_none() ==> queued(final(writers)@,final(role).ticket),
{
    assert(role.ticket.is_some() ==> wl.contains_key(role.ticket.unwrap()));
    assert(!wl.contains_key(*wn));
    let out=send(fifo,closed,limit,value,readers,writers,rn,wn,&mut role.ticket,wake,true,Ghost(rl.dom()),Ghost(wl.dom()));
    proof {advance(wl,f,old(role).ticket,role.ticket,*old(wn));}
    out
}

fn suspend_receive<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:&mut u128,wn:u128,
    role:&mut RetryRole<false>,wake:W,Ghost(rl):Ghost<Owners>,Ghost(wl):Ghost<Owners>,Ghost(f):Ghost<nat>)
    ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        covers(old(readers)@,rl.dom(),*old(rn),old(fifo)@.len() as int,limit,closed,false),
        covers(old(writers)@,wl.dom(),wn,old(fifo)@.len() as int,limit,closed,true),
        may_poll(old(readers)@,old(role).ticket,*old(rn),closed,old(fifo)@.len(),limit,false),assigned(rl,f,old(role).ticket),
    ensures advances(rl,f,old(role).ticket,final(role).ticket),
        covers(final(readers)@,update(rl,f,old(role).ticket,final(role).ticket).dom(),*final(rn),
            final(fifo)@.len() as int,limit,closed,false),
        covers(final(writers)@,wl.dom(),wn,final(fifo)@.len() as int,limit,closed,true),
        out.0.is_some()==final(role).ticket.is_none(),
        out.0.is_none() ==> queued(final(readers)@,final(role).ticket),
{
    assert(role.ticket.is_some() ==> rl.contains_key(role.ticket.unwrap()));
    assert(!rl.contains_key(*rn));
    let out=receive(fifo,closed,limit,readers,writers,rn,wn,&mut role.ticket,wake,Ghost(rl.dom()),Ghost(wl.dom()));
    proof {advance(rl,f,old(role).ticket,role.ticket,*old(rn));}
    out
}
}

verus! {
// Drop has no access to the opposite side, even if it has an identical
// numeric ticket. The unregistered and completed cases do no work.
fn drop_subscription<W,const SEND:bool>(
    role:&mut RetryRole<SEND>,readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,
    next:u128,used:usize,limit:usize,closed:bool,Ghost(m):Ghost<Owners>,Ghost(f):Ghost<nat>)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),assigned(m,f,old(role).ticket),
        covers(if SEND {old(writers)@} else {old(readers)@},m.dom(),next,used as int,limit,closed,SEND),
    ensures watch_change(if SEND {old(writers)@} else {old(readers)@},
            if SEND {final(writers)@} else {final(readers)@},old(role).ticket,None,out.0,out.1),
        btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        final(role).ticket.is_none(),advances(m,f,old(role).ticket,None),
        if SEND {final(readers)@==old(readers)@} else {final(writers)@==old(writers)@},
        covers(if SEND {final(writers)@} else {final(readers)@},
            update(m,f,old(role).ticket,None).dom(),next,used as int,limit,closed,SEND),
        old(role).ticket.is_none() ==> out==(None::<W>,None::<(u128,W)>),
        out.0.is_some() ==> out.1.is_none(),
{
    assert(!m.contains_key(next));
    proof {advance(m,f,role.ticket,None,next);}
    if role.ticket.is_none() {return (None,None);}
    assert(m.contains_key(role.ticket.unwrap()));
    let q=route::<_,SEND>(readers,writers);
    cancel(q,&mut role.ticket,next,used,limit,closed,SEND,Ghost(m.dom()))
}
}
