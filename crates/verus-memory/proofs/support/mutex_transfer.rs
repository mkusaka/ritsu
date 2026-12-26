// A sequence of completed critical sections for one mutex. Entry
// acquires the immediately preceding unlock, and local execution
// extends the entry view. No fairness or acquisition order is assumed.
verus! {
struct Section {
    entry:ThreadView,
    exit:ThreadView,
}

spec fn serial(h:Seq<Section>)->bool {
    &&& forall|i:int|0<=i<h.len() ==> #[trigger] h[i].exit.contains(h[i].entry)
    &&& forall|i:int|0<i<h.len() ==> #[trigger] h[i].entry.contains(h[i-1].exit)
}

proof fn unlock_chain(h:Seq<Section>,i:int,j:int)
    requires serial(h),0<=i<=j<h.len(),
    ensures h[j].exit.contains(h[i].entry),
    decreases j-i,
{
    if i<j {
        unlock_chain(h,i,j-1);
        ThreadView::contains_trans(h[j].entry,h[j-1].exit,h[i].entry);
        ThreadView::contains_trans(h[j].exit,h[j].entry,h[i].entry);
    }
}

proof fn acquired_after(h:Seq<Section>,i:int,sender:ThreadView,receiver:ThreadView)
    requires serial(h),0<=i<h.len(),h[i].entry.contains(sender),
        receiver.contains(h.last().exit),
    ensures receiver.contains(sender),
{
    unlock_chain(h,i,h.len()-1);
    ThreadView::contains_trans(h.last().exit,h[i].entry,sender);
    ThreadView::contains_trans(receiver,h.last().exit,sender);
}
}
