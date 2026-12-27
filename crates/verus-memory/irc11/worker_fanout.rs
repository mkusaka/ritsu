// A surviving embedded waker may be cloned after the job, worker and
// join are gone. Every clone carries an actual map point. Keep one
// handle for the subsequent race with a weak upgrade.
verus! {
fn clone_fanout(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,root:Tracked<Handle>,
        Tracked(view):Tracked<&mut ViewSeen>,copies:usize)->(out:Tracked<Handle>)
    requires old(s).valid(cell),old(s).size()==1,old(s).auth.id()==root@.id(),
        copies<usize::MAX,
    ensures final(s).valid(cell),final(s).size()==1,final(s).auth.id()==old(s).auth.id(),
        out@.id()==root@.id(),copies>0 ==> out@.key()!=root@.key(),
        final(s).fresh==old(s).fresh+copies,
{
    let ghost root_id=root@.id();
    let ghost root_key=root@.key();
    let mut wakes=Vec::<Tracked<Handle>>::new();
    let tracked rel=ReleaseViewSeen::new();
    while wakes.len()<copies
        invariant
            root_id==root@.id(),root_key==root@.key(),
            s.valid(cell),s.auth.id()==root_id,s.size()==wakes.len()+1,
            s.fresh==old(s).fresh+wakes.len(),wakes.len()<=copies<usize::MAX,
            forall|i:int|0<=i<wakes.len() ==> #[trigger] wakes@[i]@.id()==root_id
                && wakes@[i]@.key()!=root_key,
        decreases copies-wakes.len(),
    {
        let new=clone_ref(cell,Tracked(&mut *s),Tracked(root.borrow()),Tracked(&mut *view),Tracked(rel));
        wakes.push(new);
    }
    if copies==0 {return root;}
    let early=drop_ref(cell,Tracked(&mut *s),root,Tracked(&mut *view),Tracked(rel));
    assert(early.is_none());
    while wakes.len()>1
        invariant
            s.valid(cell),s.auth.id()==root_id,s.size()==wakes.len(),wakes.len()>0,
            s.fresh==old(s).fresh+copies,
            forall|i:int|0<=i<wakes.len() ==> #[trigger] wakes@[i]@.id()==root_id
                && wakes@[i]@.key()!=root_key,
        decreases wakes.len(),
    {
        let wake=wakes.pop().unwrap();
        if !cfg!(abandon_clone_control) {
            let done=drop_ref(cell,Tracked(&mut *s),wake,Tracked(&mut *view),Tracked(rel));
            assert(done.is_none());
        }
        assert(s.size()==wakes.len());
    }
    assert(wakes.len()==1);
    assert(wakes@[0]@.id()==root_id);
    assert(wakes@[0]@.key()!=root_key);
    let survivor=wakes.pop().unwrap();
    assert(survivor@.key()!=root_key);
    survivor
}
}
