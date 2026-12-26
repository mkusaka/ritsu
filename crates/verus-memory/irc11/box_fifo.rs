// One actual AcqRel CAS carries every published slot's placement view.
// Losing attempts cannot mint a claim or consume a private lease.
include!("box_issue.rs");
macro_rules! fifo_orders {
    ($load:ident,$win:ident,$loss:ident) => {
        verus! {
            const OBSERVE:Ordering=Ordering::$load;
            const WIN:Ordering=Ordering::$win;
            const LOSS:Ordering=Ordering::$loss;
        }
    }
}
ticket_orderings!(fifo_orders);

verus! {
spec fn advances(p:AtomicPointsTo<u64>,q:AtomicPointsTo<u64>,base:nat,last:nat,b:[u8;8])->bool {
    frontier(q,base,last,spec_u64_from_le_bytes(b@)) && prior(p,q,last)
}

spec fn available<T>(b:&Board<T>,v:ThreadView)->bool {
    forall|id:u8| id<7 && #[trigger] b.cells.dom().contains(id)
        && b.ledger.auth@[id]==Phase::Published ==> v.contains(b.cells[id].last.end)
}

proof fn carry_tickets<T>(a:&Board<T>,b:&Board<T>,id:u8,c:Rmw<u64>)
    requires id<7,sound(&a.ledger),sound(&b.ledger),isolated(a,b,id),valid(c),available(a,c.op.load_message_view),c.order==commit(),
        b.ledger.auth@[id]==Phase::Published ==> c.start.contains(b.cells[id].last.end),
    ensures available(b,c.op.store_message_view),
        a.cells.dom().contains(id) && a.ledger.auth@[id]==Phase::Published ==>
            c.end.contains(a.cells[id].last.end),
{
    ThreadView::contains_strict_contains(c.op.store_message_view,c.op.load_message_view);
    ThreadView::contains_trans(c.end,c.op.store_message_view,c.op.load_message_view);
    if a.cells.dom().contains(id) && a.ledger.auth@[id]==Phase::Published {
        ThreadView::contains_trans(c.end,c.op.load_message_view,a.cells[id].last.end);
    }
    assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
        && b.ledger.auth@[k]==Phase::Published implies c.op.store_message_view.contains(b.cells[k].last.end) by {
        if k!=id {
            assert(stays(a,b,k));
            assert(a.cells.dom().contains(k));
            ThreadView::contains_trans(c.op.store_message_view,c.op.load_message_view,a.cells[k].last.end);
        } else {
            let mid=c.op.intermediate_thread_view;
            ThreadView::contains_strict_contains(c.end,mid);
            ThreadView::contains_trans(c.end,mid,c.start);
            ThreadView::contains_trans(c.op.store_message_view,c.end,c.start);
            ThreadView::contains_trans(c.op.store_message_view,c.start,b.cells[id].last.end);
        }
    }
}

fn attempt(a:&PAtomicWeakU64,current:u64,next:u64,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(actual):Ghost<u64>)->(out:Result<Ghost<Rmw<u64>>,u64>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,actual),
    ensures a.loc()==final(p).loc(),match out {
        Ok(c)=>valid(c@) && current==actual && c@.previous==current && c@.next==next &&
            c@.order==commit() && c@.start==old(vs)@ && c@.end==final(vs)@ &&
            c@.before==*old(p) && c@.after==*final(p) && c@.op.load_timestamp==last &&
            frontier(*final(p),base,last+1,next),
        Err(lost)=>lost!=current && *final(p)==*old(p),
    },
{
    let tracked rel=ReleaseViewSeen::new();
    let (cas,Tracked(acq),Ghost(op))=a.compare_exchange(current,next,WIN,LOSS,
        Tracked(&mut *vs),Tracked(rel),Tracked(&mut *p));
    if let Err(lost)=cas {return Err(lost);}
    let ghost c=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous:current,next,op,order:WIN};
    proof {extend(c,base,last,actual);}
    Ok(Ghost(c))
}

fn submit<T>(a:&PAtomicWeakU64,before:[u8;8],id:u8,local:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(bits):Ghost<u8>,Ghost(head):Ghost<u64>)->(out:Result<[u8;8],(u64,Tracked<Lease>)>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,head),packed::writable(before),
        a.loc()==old(b).layout.fifo,ready(old(b)),head==spec_u64_from_le_bytes(before@) ==> packed::repr(bits,before,old(b).ledger.auth@),
        available(old(b),old(p).hist().get(last).unwrap().1),before[7]<8,
        old(b).cells.dom().contains(id),held(&old(b).ledger,&lease,id,Phase::Initialized),
        old(vs)@.contains(old(b).cells[id].last.end),
    ensures a.loc()==final(p).loc(),ready(final(b)),final(b).layout==old(b).layout,
        final(b).cells==old(b).cells,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        match out {
            Ok(after)=> {
                &&& head==spec_u64_from_le_bytes(before@) && advances(*old(p),*final(p),base,last+1,after)
                &&& available(final(b),final(p).hist().get(last+1).unwrap().1)
                &&& packed::repr(bits,after,final(b).ledger.auth@)
                &&& ticket(id)(spec_u64_from_le_bytes(after@)) && isolated(old(b),final(b),id)
                &&& final(b).ledger.auth@[id]==Phase::Published
            },
            Err((actual,r))=>actual!=spec_u64_from_le_bytes(before@)
                && r@==lease && *final(p)==*old(p) && *final(b)==*old(b),
        },
{
    proof {lease.agree(&b.ledger.auth);}
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let next=packed::propose(before,id,local);
    let trial=attempt(a,current,next,Tracked(&mut *p),Tracked(&mut *vs),Ghost(base),Ghost(last),Ghost(head));
    let Ghost(c)=match trial {
        Ok(event)=>event,
        Err(actual)=>return Err((actual,Tracked(lease))),
    };
    let (after,_,_)=packed::publish(before,id,local,Ghost(bits),Ghost(b.ledger.auth@));
    proof {
        extend(c,base,last,current);
        prior_cuts(c);
        announce(b,lease,id,c);
        carry_tickets(old(b),b,id,c);
    }
    Ok(after)
}
}
