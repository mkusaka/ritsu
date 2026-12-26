// Exclusive access consumes every physical slot right in the array.
// The resulting values are in Rust array order, not FIFO order.
include!("inline_offer.rs");
verus! {
spec fn prefix<T>(cells:Seq<Slot<T>>,p:Seats<T>)->bool {
    forall|i:u8|i<cells.len() ==> #[trigger] attached(cells,p,i)
}
proof fn shrink<T>(cells:Seq<Slot<T>>,p:Seats<T>,id:u8)
    requires prefix(cells,p),cells.len()==id+1,
    ensures prefix(cells.drop_last(),p.remove(id)),attached(cells,p,id),
{
    assert forall|i:u8|i<cells.drop_last().len() implies #[trigger] attached(cells.drop_last(),p.remove(id),i) by {
        assert(attached(cells,p,i));
    }
}

fn into_values<T>(slots:Vec<Slot<T>>,Tracked(seats):Tracked<Seats<T>>)->(out:Vec<Option<T>>)
    requires slots.len()==7,prefix(slots@,seats),
    ensures out.len()==7,forall|i:u8|i<7 ==> #[trigger] out@[i as int]==*seats[i].data.value(),
{
    let mut values=Vec::<Option<T>>::new();
    while values.len()<7
        invariant values.len()<=7,forall|i:int|0<=i<values.len() ==> #[trigger] values@[i].is_none(),
        decreases 7-values.len(),
    {
        values.push(None);
    }
    let mut cells=slots;
    let tracked mut p=seats;
    while cells.len()>0
        invariant cells.len()<=7,prefix(cells@,p),values.len()==7,
            forall|i:u8|i<cells.len() ==> #[trigger] p[i]==seats[i],
            forall|i:u8|i<cells.len() ==> #[trigger] values@[i as int].is_none(),
            forall|i:u8|cells.len()<=i<7 ==> #[trigger] values@[i as int]==*seats[i].data.value(),
        decreases cells.len(),
    {
        let ghost before=cells@;
        let ghost previous=p;
        let cell=cells.pop().unwrap();
        let id=cells.len() as u8;
        proof {shrink(before,previous,id);}
        assert(previous[id]==seats[id]);
        let tracked token=p.tracked_remove(id);
        let (_,value,_)=finish(cell,Tracked(token));
        assert(values[id as int].is_none());
        values[id as usize]=value;
        assert forall|k:u8|k<cells.len() implies #[trigger] p[k]==seats[k] by {
            assert(previous[k]==seats[k]);
        }
    }
    values
}
}
