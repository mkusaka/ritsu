// A caller chooses eligible attempts, which can be attached to different
// state cuts. Only their observed timestamps need a common ceiling.
verus! {
spec fn capped<V>(xs:spec_fn(nat)->retry::Attempt<V>,eligible:spec_fn(nat)->bool,limit:nat)->bool {
    forall|i:nat| #[trigger] eligible(i) ==> retry::missed(xs(i)) && xs(i).op.load_timestamp<=limit
}
proof fn last_failure<V>(xs:spec_fn(nat)->retry::Attempt<V>,eligible:spec_fn(nat)->bool,limit:nat,i:nat)
    ->(end:nat)
    requires capped(xs,eligible,limit),eligible(i),
    ensures i<=end<=i+limit-xs(i).op.load_timestamp,eligible(end),
        !eligible(end+1) || !retry::refresh(xs(end),xs(end+1)),
        xs(end).end.contains(xs(i).start),
    decreases limit-xs(i).op.load_timestamp,
{
    if eligible(i+1) && retry::refresh(xs(i),xs(i+1)) {
        retry::fresh(xs(i),xs(i+1));
        let end=last_failure(xs,eligible,limit,i+1);
        ThreadView::contains_trans(xs(end).end,xs(i+1).start,xs(i).end);
        ThreadView::contains_trans(xs(end).end,xs(i).end,xs(i).start);
        end
    } else {i}
}
}
