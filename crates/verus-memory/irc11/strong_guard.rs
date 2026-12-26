// A weak-memory witness for the anchor mutex contract, separate from
// the standard library lock implementation. A free gate owns the
// protected cell. Only an acquiring winner can move its permission.
include!("strong_upgrade.rs");
verus! {
tracked struct Gate<T> {
    tracked points:AtomicPointsTo<usize>,
    tracked stored:Option<Permit<T>>,
    ghost snapshot:Permit<T>,
    ghost base:nat,
    ghost last:nat,
}
spec fn guarded<T>(a:&AtomicUsize,s:&Gate<T>)->bool {
    &&& a.loc()==s.points.loc()
    &&& dense(s.points,s.base,s.last,if s.stored.is_some() {1usize} else {2usize})
    &&& s.stored.is_some() ==> s.stored==Some(s.snapshot)
}
spec fn published<T>(s:&Gate<T>)->ThreadView {
    s.points.hist().get(s.last).unwrap().1
}

fn gate<T>(Tracked(cell):Tracked<Permit<T>>,Tracked(vs):Tracked<ViewSeen>)
    ->(out:(AtomicUsize,Tracked<Gate<T>>,Tracked<ViewSeen>))
    ensures guarded(&out.0,&out.1@),out.1@.stored==Some(cell),published(&out.1@)==out.2@@,
        out.2@@.contains(vs@),
{
    let (a,Tracked(points),view,Ghost(t))=AtomicUsize::new_incl(1,Tracked(vs));
    let tracked g=Gate{points,stored:Some(cell),snapshot:cell,base:t,last:t};
    (a,Tracked(g),view)
}

fn acquire<T>(a:&AtomicUsize,Tracked(s):Tracked<&mut Gate<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Option<Tracked<Permit<T>>>)
    requires guarded(a,old(s)),
    ensures guarded(a,final(s)),final(s).stored.is_none(),final(s).snapshot==old(s).snapshot,
        final(s).last==old(s).last+1,published(final(s)).contains(published(old(s))),
        final(vs)@.contains(old(vs)@),final(vs)@.contains(published(old(s))),
        match out {
            Some(entry)=>old(s).stored==Some(entry@),
            None=>old(s).stored.is_none(),
        },
{
    let tracked rel=ReleaseViewSeen::new();
    let (old_tag,Tracked(acq),Ghost(op))=a.swap(2,Ordering::Acquire,
        Tracked(&mut *vs),Tracked(rel),Tracked(&mut s.points));
    proof {
        let c=Cut{before:old(s).points,after:s.points,start:old(vs)@,end:vs@,release:rel@,
            acquire:acq@,previous:old_tag,next:2,op};
        contiguous(c,s.base,s.last,if s.stored.is_some(){1usize}else{2usize},Ordering::Acquire);
        ThreadView::contains_strict_contains(c.end,op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,op.intermediate_thread_view,c.start);
        ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
        ThreadView::contains_trans(c.end,op.store_message_view,op.load_message_view);
        s.last=s.last+1;
    }
    if old_tag==2 {return None;}
    let tracked mut grant=None;
    proof {vstd::modes::tracked_swap(&mut grant,&mut s.stored);}
    Some(Tracked(grant.tracked_unwrap()))
}

fn unlock<T>(a:&AtomicUsize,Tracked(s):Tracked<&mut Gate<T>>,Tracked(cell):Tracked<Permit<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)
    requires guarded(a,old(s)),old(s).stored.is_none(),old(s).snapshot.id()==cell.id(),
    ensures guarded(a,final(s)),final(s).stored==Some(cell),published(final(s)).contains(final(vs)@),
        final(s).last==old(s).last+1,
        final(vs)@.contains(old(vs)@),
{
    let tracked rel=ReleaseViewSeen::new();
    let (old_tag,Tracked(acq),Ghost(op))=a.swap(1,Ordering::Release,
        Tracked(&mut *vs),Tracked(rel),Tracked(&mut s.points));
    proof {
        let c=Cut{before:old(s).points,after:s.points,start:old(vs)@,end:vs@,release:rel@,
            acquire:acq@,previous:old_tag,next:1,op};
        contiguous(c,s.base,s.last,2,Ordering::Release);
        ThreadView::contains_strict_contains(c.end,op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,op.intermediate_thread_view,c.start);
        s.last=s.last+1;
        s.snapshot=cell;
        s.stored=Some(cell);
    }
}
}
