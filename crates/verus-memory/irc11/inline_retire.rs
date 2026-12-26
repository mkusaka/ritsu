// Carry an actual terminal state, not a copy of the ghost history,
// into exclusive destruction. A stable suffix may still contain
// redundant mask operations. All protected data are fixed by then.
include!("inline_progress.rs");
verus! {
spec fn fixed<T>(s:spec_fn(nat)->State<T>,i:nat)->bool {
    forall|j:nat|j>=i ==> #[trigger] stationary(&s(i),&s(j))
}
proof fn stabilized<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>)->(end:nat)
    requires suffix(q,s),
    ensures fixed(s,end),
{
    let end=stable_table(q,s,0);
    forward(q,s,0,end);
    assert forall|j:nat|j>=end implies #[trigger] stationary(&s(end),&s(j)) by {
        forward(q,s,end,j);
        assert(s(j).table==s(end).table);
    }
    end
}
fn retire<T>(q:Inline<T>,Tracked(last):Tracked<State<T>>,Ghost(s):Ghost<spec_fn(nat)->State<T>>,
    Ghost(i):Ghost<nat>)->(out:(u8,u64,Vec<Option<T>>))
    requires suffix(&q,s),forall|j:nat| #[trigger] serves_private(s,j),
        fixed(s,i),last==s(i),
    ensures out.0==last.bits,out.1==spec_u64_from_le_bytes(last.bytes@),out.2.len()==7,
        forall|k:u8|k<7 ==> #[trigger] out.2@[k as int]==*last.table.seats[k].data.value(),
        forall|k:u64|k<((out.1>>56u64)&7u64) ==> #[trigger] covered_lane(out.2@,out.1,k),
        forall|k:u8|k<7 && (#[trigger] out.2@[k as int]).is_some()
            ==> exists|j:u64| #[trigger] paired(out.2@,out.1,j,k),
{
    proof {
        let end=recover(&q,s);
        let j=if end<i {i} else {end};
        assert(stationary(&s(i),&s(j)));
        assert(s(j).table==s(end).table);
        assert(owned(&last));
        assert(coherent(&q,&s(i)));
    }
    dispose(q,Tracked(last))
}
}
