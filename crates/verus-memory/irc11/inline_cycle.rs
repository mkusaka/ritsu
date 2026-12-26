// The same value moves through reservation, PCell initialization,
// FIFO publication, owner claim, extraction and bit recycling.
// Failed attempts stay explicit and retain the queue and its rights.
include!("inline_echo.rs");
verus! {
spec fn clear<T>(s:&State<T>)->bool {
    forall|k:u8|k<7 ==> #[trigger] s.table.ledger.auth@[k]==Phase::Free
}
proof fn cleared<T>(q:&Inline<T>,s:&State<T>)
    requires coherent(q,s),cost(s)==0,
    ensures clear(s),owned(s),
        forall|k:u8|k<7 ==> (#[trigger] s.table.seats[k].data.value()).is_none(),
{
    let m=s.table.ledger.auth@;
    assert forall|k:u8|k<7 implies #[trigger] m[k]==Phase::Free by {
        assert(k==0 || k==1 || k==2 || k==3 || k==4 || k==5 || k==6);
        assert(units(m[k])==0);
    }
    assert forall|k:u8|k<7 implies (#[trigger] s.table.seats[k].data.value()).is_none() by {
        assert(matches(q.slots@,&s.table,k));
    }
}

enum Miss<T> {
    Admit(Admission<T>),
    Send(u8,Offer<T>),
    Receive(Dispatch<T>),
}
spec fn retained<T>(s:&State<T>,k:u8,r:&Lease,v:ThreadView,value:T)->bool {
    held(&s.table.ledger,r,k,Phase::Claimed) && v.contains(s.table.seats[k].view)
        && v.contains(floor(s,k)) && *s.table.seats[k].data.value()==Some(value)
}
spec fn outstanding<T>(m:Miss<T>)->nat {
    match m {
        Miss::Admit(Admission::Retained(..))=>4,
        Miss::Send(_,Offer::Retry(..)) | Miss::Receive(Dispatch::Lost(_))=>3,
        Miss::Send(_,Offer::Retained(_)) | Miss::Receive(Dispatch::Retained(..))=>2,
        _=>0,
    }
}
spec fn accounted<T>(s:&State<T>,v:ThreadView,m:Miss<T>,value:T)->bool {
    cost(s)==outstanding(m) && match m {
        Miss::Admit(Admission::Unavailable(x)) | Miss::Admit(Admission::Lost(x,_))=>x==value,
        Miss::Admit(Admission::Retained(x,k,r))=>x==value && held(&s.table.ledger,&r@,k,Phase::Reserved)
            && v.contains(s.table.seats[k].view),
        Miss::Send(k,Offer::Retry(_,r))=>staged(s,k,&r@,v,value),
        Miss::Send(_,Offer::Returned(x))=>x==value,
        Miss::Send(k,Offer::Retained(r))=>retained(s,k,&r@,v,value),
        Miss::Receive(Dispatch::Lost(_))=>exists|k:u8|k<7 && #[trigger] s.table.ledger.auth@[k]==Phase::Published
            && *s.table.seats[k].data.value()==Some(value),
        Miss::Receive(Dispatch::Retained(k,r))=>retained(s,k,&r@,v,value),
        _=>false,
    }
}
fn cycle<T>(q:&Inline<T>,value:T,local:bool,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<T,Miss<T>>)
    requires coherent(q,old(s)),clear(old(s)),
    ensures coherent(q,final(s)),
        match out {
            Ok(x)=>x==value && cost(final(s))==0,
            Err(m)=>accounted(final(s),final(vs)@,m,value),
        },
{
    proof {
        let m=old(s).table.ledger.auth@;
        assert(m[0]==Phase::Free && m[1]==Phase::Free && m[2]==Phase::Free && m[3]==Phase::Free);
        assert(m[4]==Phase::Free && m[5]==Phase::Free && m[6]==Phase::Free);
        assert(cost(old(s))==0);
    }
    let (_,_,admission)=stage(q,value,Tracked(&mut *s),Tracked(&mut *vs));
    let (id,Tracked(t))=match admission {
        Admission::Staged(i,r)=>(i,r),
        other=>return Err(Miss::Admit(other)),
    };
    proof {
        t.agree(&s.table.ledger.auth);
        assert forall|k:u8|k<7 implies #[trigger] s.table.ledger.auth@[k]!=Phase::Published by {
            if k!=id {assert(s.table.seats[k]==old(s).table.seats[k]);}
        }
    }
    match echo(q,id,local,Tracked(&mut *s),Tracked(t),Tracked(&mut *vs),Ghost(value)) {
        Ok(Dispatch::Taken(_,x))=>Ok(x),
        Ok(other)=>Err(Miss::Receive(other)),
        Err(other)=>Err(Miss::Send(id,other)),
    }
}
}
