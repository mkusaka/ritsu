// Critical section after the fast path returns its physical share.
// The acquire count load must follow our own successful release RMW.
include!("strong_anchor.rs");
macro_rules! count_order {
    ($retain:ident,$release:ident,$observe:ident,$read:ident) => {
        verus! {const COUNT_READ:Ordering=Ordering::$read;}
    };
}
strong_orders!(count_order);

verus! {
fn locked_count<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&Pool<T>>,
    Tracked(anchor):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:usize)
    requires linked(p,s),owns(s,anchor),s.count.get_timestamp(old(vs)@).is_some(),
        s.last<=s.count.get_timestamp(old(vs)@).unwrap(),
    ensures out==s.n,final(vs)@.contains(old(vs)@),
{
    proof {anchor.agree(&s.credit);}
    let (remaining,_,Ghost(ld))=owner_count!(wrap_owner(p),[verus_exec_expr!(Tracked(anchor))],
        [verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(&s.count))]);
    assert(s.count.hist().contains_timestamp(ld.timestamp));
    assert(ld.timestamp==s.last);
    remaining
}

// The physical pool and anchor credit return to the caller whenever
// an owner remains. Only a detached slot may invoke the callback.
fn slow<T,R,F:FnOnce(T)->R>(slot:&mut Option<*mut Allocation<T>>,Tracked(s):Tracked<Pool<T>>,
    Tracked(active):Tracked<Share<T>>,Tracked(anchor):Tracked<Share<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,finish:F)
    ->(out:Result<R,Tracked<(Pool<T>,Share<T>)>>)
    requires old(slot).is_some(),linked(old(slot).unwrap(),&s),owns(&s,&active),
        owns(&s,&anchor),s.n>=2,finish.requires((s.credit.resource().value().value,)),
    ensures final(vs)@.contains(old(vs)@),
        forall|v:ThreadView| #[trigger] s.seen.contains(v) ==> final(vs)@.contains(v),
        match out {
            Ok(v)=>s.n==2 && final(slot).is_none() &&
                finish.ensures((s.credit.resource().value().value,),v),
            Err(pair)=>*final(slot)==*old(slot) && linked(final(slot).unwrap(),&pair@.0) &&
                owns(&pair@.0,&pair@.1) && pair@.0.n+1==s.n && pair@.0.n>=2 &&
                pair@.0.credit.resource()==s.credit.resource() && pair@.0.free==s.free &&
                pair@.0.seen.contains(old(vs)@),
        },
{
    let p=slot.unwrap();
    let Tracked(rest)=release(p,Tracked(s),Tracked(active),Tracked(&mut *vs),|_unused:T| ()).unwrap_err();
    let ghost released=vs@;
    let count=locked_count(p,Tracked(&rest),Tracked(&anchor),Tracked(&mut *vs));
    let ghost acquired=vs@;
    let last=detach_last(slot,count);
    proof {
        ThreadView::contains_trans(acquired,released,old(vs)@);
        assert forall|v:ThreadView| #[trigger] s.seen.contains(v) implies acquired.contains(v) by {
            ThreadView::contains_trans(acquired,released,v);
        }
    }
    match last {
        None=>Err(Tracked((rest,anchor))),
        Some(raw)=>{
            assert(slot.is_none());
            let result=release(raw,Tracked(rest),Tracked(anchor),Tracked(&mut *vs),finish);
            proof {
                ThreadView::contains_trans(vs@,acquired,old(vs)@);
                assert forall|v:ThreadView| #[trigger] s.seen.contains(v) implies vs@.contains(v) by {
                    ThreadView::contains_trans(vs@,acquired,v);
                }
            }
            Ok(result.unwrap())
        }
    }
}
}
