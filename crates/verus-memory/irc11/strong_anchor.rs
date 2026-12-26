// The successful no-lock path consumes the same physical credit as
// release and leaves both the anchor and a live external owner.
include!("strong_create.rs");
include!("../proofs/support/weak_steps.rs");

verus! {
fn fast_cas<T>(header:&Allocation<T>,previous:usize,next:usize,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(origin):Ghost<ThreadView>)
    ->(out:Result<usize,usize>)
    requires previous>2,next+1==previous,old(vs)@.contains(origin),
        old(s).count.loc()==header.owners.loc(),old(s).n>=2,dense(old(s).count,old(s).base,old(s).last,old(s).n),
        forall|v:ThreadView|#[trigger] old(s).seen.contains(v) ==>
            old(s).count.hist().get(old(s).last).unwrap().1.contains(v),
    ensures final(vs)@.contains(origin),final(s).credit==old(s).credit,final(s).free==old(s).free,
        final(s).count.loc()==header.owners.loc(),dense(final(s).count,final(s).base,final(s).last,final(s).n),
        forall|v:ThreadView|#[trigger] final(s).seen.contains(v) ==>
            final(s).count.hist().get(final(s).last).unwrap().1.contains(v),
        final(s).last==old(s).last+if out.is_ok() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        out.is_ok() ==> final(s).n+1==old(s).n && final(s).n>=2 &&
            final(s).seen.contains(origin) && old(s).seen.subset_of(final(s).seen),
        out.is_err() ==> *final(s)==*old(s),
{
    let ghost start=vs@;
    let tracked rel=ReleaseViewSeen::new();

    let (result,Tracked(acq),Ghost(op))=owner_cas!(release header.owners,previous,next,[
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut s.count))]);
    if result.is_ok() {
        proof {
            let c=Cut{before:old(s).count,after:s.count,start,end:vs@,release:rel@,
                acquire:acq@,previous,next,op};
            contiguous(c,s.base,s.last,s.n,release_order());
            imported(c);
            ThreadView::contains_trans(vs@,start,origin);
            assert forall|v:ThreadView| #[trigger] s.seen.contains(v) implies vs@.contains(v) by {
                ThreadView::contains_trans(vs@,op.load_message_view,v);
            }
            assert forall|v:ThreadView| #[trigger] s.seen.insert(start).insert(origin).contains(v)
                implies op.store_message_view.contains(v) by {
                ThreadView::contains_trans(op.store_message_view,vs@,v);
            }
            s.seen=s.seen.insert(start).insert(origin);
            s.n=next;
            s.last=s.last+1;
        }
    } else {
        proof {ThreadView::contains_trans(vs@,start,origin);}
    }
    result

}

fn try_shared_release<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(h):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<(),Tracked<Share<T>>>)
    requires linked(p,old(s)),owns(old(s),&h),old(s).n>=2,
    ensures linked(p,final(s)),final(s).credit.id()==old(s).credit.id(),
        final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
        final(vs)@.contains(old(vs)@),
        final(s).last==old(s).last+if out.is_ok() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        match out {
            Ok(())=>final(s).n+1==old(s).n && final(s).n>=2 &&
                final(s).seen.contains(old(vs)@) && old(s).seen.subset_of(final(s).seen),
            Err(token)=>token@==h && *final(s)==*old(s),
        },
{
    proof {h.agree(&s.credit);}
    let header=ptr_ref(p as *const Allocation<T>,Tracked(h.borrow()));
    let previous=snapshot(header,Tracked(&*s),Tracked(&mut *vs));
    let origin=Ghost(old(vs)@);
    let header_view=Tracked(&mut *vs);
    let pool=Tracked(&mut *s);
    let result=release_handle!(verus_exec_expr!(Tracked(h)),previous,next,fast_cas(header,previous,next,pool,header_view,origin),
        spent=>verus_exec_expr!({
            let Tracked(credit)=spent;
            proof {s.credit.combine(credit);}
        }));
    if result.is_ok() {
        assert(s.n+1==old(s).n);
        assert(s.credit.frac()==old(s).credit.frac()+unit());
        assert(old(s).credit.frac()+(old(s).n as real)*unit()==1 as real);
        let ghost before=old(s).n as real;
        let ghost after=s.n as real;
        let ghost u=unit();
        assert(before*u==after*u+u) by(nonlinear_arith) requires before==after+1 as real;
        assert(s.credit.frac()+(s.n as real)*unit()==1 as real);
        assert(s.count.loc()==s.credit.resource().value().owners.loc());
        assert(linked(p,&*s));
    } else {
        assert(*s==*old(s));
    }
    result
}
}
