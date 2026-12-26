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
fn cycle<T>(q:&Inline<T>,value:T,local:bool,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<T,Miss<T>>)
    requires coherent(q,old(s)),clear(old(s)),
    ensures coherent(q,final(s)),
        match out {
            Ok(x)=>x==value && cost(final(s))==0,
            Err(Miss::Admit(a))=>!(a is Staged),
            Err(Miss::Send(_,o))=>!(o is Posted),
            Err(Miss::Receive(d))=>d is Retained || d is Lost,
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
