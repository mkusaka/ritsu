// Allow arbitrary successful fast releases and external clones during
// the locked interval. The caller supplies the current physical pool
// after the last such write and the view from the local slow debit.
include!("strong_detach.rs");
verus! {
fn interleaved<T,R,F:FnOnce(T)->R>(slot:&mut Option<*mut Allocation<T>>,Tracked(s):Tracked<Pool<T>>,
    Tracked(anchor):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(c):Ghost<Seq<Cut>>,finish:F)
    ->(out:Result<R,Tracked<(Pool<T>,Share<T>)>>)
    requires old(slot).is_some(),linked(old(slot).unwrap(),&s),owns(&s,&anchor),
        window(c,0,c.len()-1),s.count==c.last().after,s.n==c.last().next,
        old(vs)@.contains(c[0].end),finish.requires((s.credit.resource().value().value,)),
    ensures final(vs)@.contains(old(vs)@),
        match out {
            Ok(v)=>s.n==1 && c.len()==1 && c[0].previous==2 && final(slot).is_none() &&
                finish.ensures((s.credit.resource().value().value,),v) &&
                final(vs)@.contains(c[0].start) &&
                forall|u:ThreadView| #[trigger] s.seen.contains(u) ==> final(vs)@.contains(u),
            Err(pair)=>*final(slot)==*old(slot) && pair@.0==s && pair@.1==anchor &&
                s.n>=2 && c[0].previous>=3,
        },
{
    proof {anchor.agree(&s.credit);}
    let p=slot.unwrap();
    let (remaining,_,Ghost(ld))=owner_count!(wrap_owner(p),[verus_exec_expr!(Tracked(&anchor))],
        [verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.count))]);
    proof {
        anchor_detachment(c,0,c.len()-1,old(vs)@,vs@,remaining,ld.timestamp,ld.message_view);
        if c.len()>1 {
            assert(c.last().previous>=2);
            assert(c.last().next>=2);
        }
        assert((remaining==1)==(s.n==1));
    }
    let ghost acquired=vs@;
    match detach_last(slot,remaining) {
        None=>{assert(s.n>=2); Err(Tracked((s,anchor)))},
        Some(raw)=>{
            assert(slot.is_none());
            let result=release(raw,Tracked(s),Tracked(anchor),Tracked(&mut *vs),finish);
            proof {
                ThreadView::contains_trans(vs@,acquired,old(vs)@);
                ThreadView::contains_trans(vs@,acquired,c[0].start);
            }
            Ok(result.unwrap())
        }
    }
}
}
