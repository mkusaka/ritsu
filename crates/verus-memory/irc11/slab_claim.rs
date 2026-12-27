// The physical reference must be acquired before a new logical group
// becomes visible. Retry after logical contention keeps that reference.
include!("slab_node.rs");

verus! {
spec fn admission(g:&Groups)->bool {g.auth@.dom().contains(0nat)}

fn claim<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(vs):Tracked<&mut ViewSeen>,seen:usize,Ghost(id):Ghost<nat>)
    ->(out:Option<Tracked<Group>>)
    requires linked(p,s),owns(s,owner),live(s,old(g)),admission(old(g)),
        !old(g).auth@.dom().contains(id),
    ensures live(s,final(g)),admission(final(g)),final(g).auth.id()==old(g).auth.id(),
        final(vs)@.contains(old(vs)@),final(g).key==old(g).key,final(g).seen==old(g).seen,
        match out {
            None=>*final(g)==*old(g),
            Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 &&
                final(g).n==old(g).n+1 && old(g).n==seen &&
                final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    proof {owner.agree(&s.credit); ThreadView::contains_refl(vs@);}
    let node=&ptr_ref(p as *const Allocation<Node<T>>,Tracked(owner.borrow())).value;
    let tracked rel=ReleaseViewSeen::new();
    let view=Tracked(&mut *vs);
    let fence=Tracked(rel);
    let permission=Tracked(&mut g.count);
    let attempted=group_update!(seen,increment,next,node.count.compare_exchange(
        seen,next,CLAIM,READ,view,fence,permission));
    let (result,Tracked(acq),Ghost(op))=match attempted {
        None=>return None,
        Some(attempt)=>attempt,
    };
    if result.is_err() {return None;}
    proof {
        let c=Cut{before:old(g).count,after:g.count,start:old(vs)@,end:vs@,release:rel@,
            acquire:acq@,previous:seen,next:(seen+1) as usize,op};
        assert(g.auth@.dom().len()>0);
        contiguous(c,g.base,g.last,g.n,retain_order());
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
        assert forall|v:ThreadView| #[trigger] g.seen.contains(v) implies op.store_message_view.contains(v) by {
            ThreadView::contains_trans(op.store_message_view,op.load_message_view,v);
        }
        g.last=g.last+1;
        g.n=c.next;
    }
    let tracked fresh=g.auth.insert(id,g.key);
    proof {assert(g.auth@.dom() =~= old(g).auth@.dom().insert(id));}
    Some(Tracked(fresh))
}
}

verus! {
fn acquire<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<&mut Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>)
    ->(out:Option<(Tracked<Share<Node<T>>>,Option<Tracked<Group>>)>)
    requires linked(p,old(s)),owns(old(s),entry),live(old(s),old(g)),
        admission(old(g)),!old(g).auth@.dom().contains(id),old(g).n<=old(s).n,
    ensures linked(p,final(s)),owns(final(s),entry),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        live(final(s),final(g)),admission(final(g)),final(g).n<=final(s).n,
        retired ==> out.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(vs)@.contains(old(vs)@),
        match out {
            None=>*final(g)==*old(g) && final(s).n==old(s).n,
            Some(pair)=>owns(final(s),&pair.0@) && final(s).n==old(s).n+1 &&
                match pair.1 {
                    None=>*final(g)==*old(g) && final(g).n<final(s).n,
                    Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 &&
                        final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
                },
        },
{
    proof {ThreadView::contains_refl(vs@);entry.agree(&s.credit);}
    group_claim!(
        @steps retired,
        header=verus_exec_expr!(ptr_ref(p as *const Allocation<Node<T>>,Tracked(entry.borrow()))),
        fresh=verus_exec_expr!({
            let seen=snapshot(header,Tracked(&*s),Tracked(&mut *vs));
            let ghost observed=vs@;
            let copy=retain(p,Tracked(&mut *s),Tracked(entry),Tracked(&mut *vs),seen);
            proof {ThreadView::contains_trans(vs@,observed,old(vs)@);}
            match copy {None=>return None,Some(v)=>v}
        }),
        result=verus_exec_expr!({
            let ghost retained_view=vs@;
            let (logical,_,Ghost(ld))=header.value.count.load(READ,Tracked(&mut *vs),Tracked(&g.count));
            proof {
                assert(g.count.hist().contains_timestamp(ld.timestamp));
                assert(g.auth@.dom().len()>0);
                assert(logical>0);
                ThreadView::contains_trans(vs@,retained_view,old(vs)@);
            }
            let ghost loaded=vs@;
            let attempt=claim(p,Tracked(&*s),Tracked(fresh.borrow()),Tracked(&mut *g),Tracked(&mut *vs),logical,Ghost(id));
            proof {
                ThreadView::contains_trans(vs@,loaded,old(vs)@);
                assert(g.n<=s.n);
            }
            attempt
        }),
        (fresh,result),
    )
}
}
