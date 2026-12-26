// Construct a fresh inline queue and run the single-owner client.
// Preserve all resources on an interrupted path, or consume the two
// atomics and seven cells after extracting exactly the supplied value.
include!("inline_cycle.rs");
verus! {
type Pending<T>=(Inline<T>,Tracked<State<T>>,Tracked<ViewSeen>,Miss<T>);
fn queue_roundtrip<T>(value:T,local:bool)->(out:Result<(T,Vec<Option<T>>),Pending<T>>)
    ensures match out {
        Ok((x,cells))=>x==value && cells.len()==7 &&
            forall|k:int|0<=k<7 ==> #[trigger] cells@[k].is_none(),
        Err((q,s,v,m))=>coherent(&q,&s@) && accounted(&s@,v@@,m,value),
    },
{
    let (q,Tracked(mut s),Tracked(mut vs))=create::<T>();
    let x=match cycle(&q,value,local,Tracked(&mut s),Tracked(&mut vs)) {
        Ok(x)=>x,
        Err(m)=>return Err((q,Tracked(s),Tracked(vs),m)),
    };
    proof {cleared(&q,&s);}
    let (_,_,cells)=dispose(q,Tracked(s));
    assert forall|k:int|0<=k<7 implies #[trigger] cells@[k].is_none() by {
        let id=k as u8;
        assert(cells@[id as int]==*s.table.seats[id].data.value());
    }
    Ok((x,cells))
}
}
