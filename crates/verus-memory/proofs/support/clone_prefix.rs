verus! {
// A finite prefix returns success, checked-count rejection, or the next
// retry word. No failed-observation trace or caller count is supplied.
// This covers ownership and reclamation, not eventual success.
fn clone_prefix<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(owner):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,budget:usize)
    ->(out:Result<Option<Tracked<Share<T>>>,usize>)
    requires linked(p,old(s)),owns(old(s),owner),
    ensures linked(p,final(s)),owns(final(s),owner),final(vs)@.contains(old(vs)@),
        final(s).credit.resource()==old(s).credit.resource(),
        final(s).free==old(s).free,final(s).seen==old(s).seen,
        final(s).last==old(s).last+if out.is_ok() && out.unwrap().is_some() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        match out {
            Ok(Some(new))=>owns(final(s),&new@) && final(s).n==old(s).n+1,
            _=>final(s).n==old(s).n && final(s).count==old(s).count,
        },
{
    proof {owner.agree(&s.credit);}
    let header=ptr_ref(p as *const Allocation<T>,Tracked(owner.borrow()));
    let mut previous=snapshot(header,Tracked(&*s),Tracked(&mut *vs));
    let mut i=0usize;
    while i<budget
        invariant i<=budget,linked(p,s),owns(s,owner),vs@.contains(old(vs)@),
            s.credit.resource()==old(s).credit.resource(),s.free==old(s).free,
            s.seen==old(s).seen,s.n==old(s).n,s.last==old(s).last,s.count==old(s).count,
        decreases budget-i,
    {
        let ghost before=vs@;
        let attempt=retain_observed(p,Tracked(&mut *s),Tracked(owner),Tracked(&mut *vs),previous);
        proof {ThreadView::contains_trans(vs@,before,old(vs)@);}
        match attempt {
            Err(word)=>previous=word,
            Ok(result)=>return Ok(result),
        }
        i+=1;
    }
    Err(previous)
}
}
