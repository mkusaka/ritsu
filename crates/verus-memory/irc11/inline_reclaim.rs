// A lost owner comparison leaves the single posted value in the
// queue. Exclusive teardown can recover it without another CAS.
include!("inline_single.rs");
verus! {
fn reclaim_posted<T>(q:Inline<T>,Tracked(s):Tracked<State<T>>,Ghost(value):Ghost<T>)->(out:T)
    requires coherent(&q,&s),sole_ticket(&s,value),
    ensures out==value,
{
    let ghost id;
    proof {id=pooled_ticket(&q,&s,value);}
    let (_,_,mut cells)=dispose(q,Tracked(s));
    proof {
        assert(cells@[id as int]==Some(value));
        assert forall|k:int|0<=k<cells.len() && k!=id implies (#[trigger] cells@[k]).is_none() by {
            let i=k as u8;
            assert(cells@[i as int]==*s.table.seats[i].data.value());
        }
    }
    while cells.len()>0
        invariant id<cells.len(),cells@[id as int]==Some(value),
            forall|k:int|0<=k<cells.len() && k!=id ==> (#[trigger] cells@[k]).is_none(),
        decreases cells.len(),
    {
        let ghost before=cells@;
        let next=cells.pop().unwrap();
        assert(next==before[before.len()-1]);
        if let Some(x)=next {return x;}
    }
    unreachable!()
}
}
