fn main() {}

mod observers {
include!("inline_event.rs");
verus! {
// Each selection in the detached batch advances the lower bound.
fn drain_through<W>(head:&mut Head<W>,tail:&mut Tail<W>,ticket:u128)
    -> (out:Vec<(u128,W)>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        members(*old(head),old(tail)@).contains_key(ticket),ticket<u128::MAX,
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        out@.len()>0,out@.last()==(ticket,members(*old(head),old(tail)@)[ticket]),
        forall|i:int| 0<=i<out@.len() ==> members(*old(head),old(tail)@).contains_key(out@[i].0) && members(*old(head),old(tail)@)[out@[i].0]==out@[i].1,
        forall|i:int,j:int| 0<=i<j<out@.len() ==> out@[i].0<out@[j].0,
        forall|k:u128| #[trigger] members(*old(head),old(tail)@).contains_key(k)
            && k<=ticket ==> out@.contains((k,members(*old(head),old(tail)@)[k])),
        forall|k:u128| #[trigger] members(*final(head),final(tail)@).contains_key(k)
            ==> members(*final(head),final(tail)@)[k]==members(*old(head),old(tail)@)[k],
        forall|k:u128| #[trigger] members(*final(head),final(tail)@).contains_key(k)
            <==> k>ticket && members(*old(head),old(tail)@).contains_key(k),
{
    let ghost initial=members(*head,tail@);
    let mut log=Vec::<(u128,W)>::new();
    let mut lower=0u128;
    loop
        invariant
            btree_map_wf(tail),fifo(*head,tail@),lower<=ticket,ticket<u128::MAX,
            initial==members(*old(head),old(tail)@),initial.contains_key(ticket),
            forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
                <==> k>=lower && initial.contains_key(k),
            forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
                ==> members(*head,tail@)[k]==initial[k],
            forall|k:u128| #[trigger] initial.contains_key(k) && k<lower
                ==> log@.contains((k,initial[k])),
            forall|i:int| 0<=i<log@.len() ==> log@[i].0<lower,
            forall|i:int| 0<=i<log@.len() ==> initial.contains_key(log@[i].0) && initial[log@[i].0]==log@[i].1,
            forall|i:int,j:int| 0<=i<j<log@.len() ==> log@[i].0<log@[j].0,
        decreases ticket-lower,
    {
        let ghost before=members(*head,tail@);
        assert(before.contains_key(ticket));
        let (id,w)=select_event(head,tail).unwrap();
        assert(id<=ticket);
        assert(id>=lower);
        assert forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
            <==> k>id && initial.contains_key(k) by {
            if before.contains_key(k) {assert(id<=k);}
        }
        assert(w==initial[id]);
        let ghost prev=log@;
        if !cfg!(drop_dispatch_control) || id==ticket {
            log.push((id,w));
        }
        assert forall|k:u128| #[trigger] initial.contains_key(k) && k<=id
            implies log@.contains((k,initial[k])) by {
            if k==id {
                assert(prev.len()<log@.len());
                assert(log@[prev.len() as int]==(id,w));
                assert(log@.contains((id,w)));
            } else {
                if k>=lower {assert(before.contains_key(k));}
                assert(k<lower);
                assert(prev.contains((k,initial[k])));
                let i=choose|i:int| 0<=i<prev.len() && prev[i]==(k,initial[k]);
                assert(log@[i]==(k,initial[k]));
            }
        }
        if id==ticket {return log;}
        lower=id+1;
    }
}
}
}
