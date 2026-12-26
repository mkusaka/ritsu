
// A weak registration remembers its strong map's identity. Holding a
// stale numerical count, or a weak from a different allocation, never
// authorizes minting an unrelated handle.
verus! {
tracked struct WeakGrant {
    ghost strong:vstd::resource::Loc,
    tracked token:Handle,
}

// Consider one weak-CAS attempt. On failure, rely only on the unchanged
// modification history, never on the failure's returned count.
fn acquire_ref(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<Handle>>)
    requires old(s).valid(cell),seen<usize::MAX,
    ensures final(s).valid(cell),final(s).auth.id()==old(s).auth.id(),
        match out {
            None=>final(s).auth@==old(s).auth@ && final(s).pt==old(s).pt,
            Some(grant)=>seen==old(s).size() && seen>0 && grant@.id()==old(s).auth.id()
                && !old(s).auth@.dom().contains(grant@.key())
                && final(s).auth@==old(s).auth@.insert(grant@.key(),())
                && final(s).size()==old(s).size()+1,
        },
{
    if seen==0 && !cfg!(upgrade_zero_control) {return None;}
    let ghost start=view@;
    let ghost prior=s.pt;
    let (result,acq,op)=cell.compare_exchange_weak(seen,seen+1,Ordering::Acquire,Ordering::Relaxed,
        Tracked(view),Tracked(rel),Tracked(&mut s.pt));
    if result.is_err() {return None;}
    let ghost c=Rmw{before:prior,after:s.pt,previous:seen,next:(seen+1) as usize,
        start,end:view@,release:rel@,acquire:acq@@,op:op@,order:Ordering::Acquire};
    let ghost key=s.fresh;
    proof {
        extend(c,s.base,s.base+s.cuts.len(),s.size() as usize);
        assert(seen>0);
        assert(s.size()==seen);
        record(s.cuts,c,s.base);
        s.cuts=s.cuts.push(c);
        assert(!s.auth@.dom().contains(key));
    }
    let tracked fresh=s.auth.insert(key,());
    proof {
        s.fresh=key+1;
        assert(s.auth@.dom() =~= old(s).auth@.dom().insert(key));
        assert forall|k:nat| #[trigger] s.auth@.dom().contains(k) implies k<s.fresh by {
            if k!=key {assert(old(s).auth@.dom().contains(k));}
        }
    }
    Some(Tracked(fresh))
}

fn downgrade_once(weak:&PAtomicWeakUsize,Tracked(s):Tracked<&Owners>,Tracked(owner):Tracked<&Handle>,
        Tracked(w):Tracked<&mut Owners>,Tracked(implicit):Tracked<&Handle>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<WeakGrant>>)
    requires owner.id()==s.auth.id(),old(w).valid(weak),old(w).auth.id()==implicit.id(),
        seen<usize::MAX,
    ensures final(w).valid(weak),final(w).auth.id()==old(w).auth.id(),
        match out {
            Some(g)=>final(w).size()==old(w).size()+1 && g@.strong==s.auth.id()
                && g@.token.id()==final(w).auth.id() && g@.token.key()!=implicit.key(),
            None=>final(w).auth@==old(w).auth@ && final(w).pt==old(w).pt,
        },
{
    proof {implicit.agree(&w.auth);owner.agree(&s.auth);}
    match acquire_ref(weak,Tracked(w),Tracked(view),Tracked(rel),seen) {
        Some(grant)=>{let Tracked(token)=grant;Some(Tracked(WeakGrant{strong:s.auth.id(),token}))},
        None=>None,
    }
}

fn upgrade_once(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(h):Tracked<&WeakGrant>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<Handle>>)
    requires old(s).valid(cell),old(s).auth.id()==h.strong,seen<usize::MAX,
    ensures final(s).valid(cell),final(s).auth.id()==old(s).auth.id(),
        match out {
            None=>final(s).auth@==old(s).auth@ && final(s).pt==old(s).pt,
            Some(grant)=>seen==old(s).size() && seen>0 && grant@.id()==h.strong
                && !old(s).auth@.dom().contains(grant@.key())
                && final(s).size()==old(s).size()+1,
        },
{
    acquire_ref(cell,Tracked(s),Tracked(view),Tracked(rel),seen)
}

// A surviving weak observer may have sampled one before losing the
// race. Retrying with the old positive number cannot restore a right.
fn after_last(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(last):Tracked<Handle>,
        Tracked(weak):Tracked<&WeakGrant>,Tracked(owner):Tracked<&mut ViewSeen>,
        Tracked(observer):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>)
    requires old(s).valid(cell),old(s).size()==1,old(s).auth.id()==last.id(),last.id()==weak.strong,
    ensures final(s).valid(cell),final(s).size()==0,final(s).auth.id()==old(s).auth.id(),
{
    let done=drop_ref(cell,Tracked(s),Tracked(last),Tracked(owner),Tracked(rel));
    assert(done.is_some());
    let retry=upgrade_once(cell,Tracked(s),Tracked(weak),Tracked(observer),Tracked(rel),1);
    assert(retry.is_none());
}
}
