// Exclusive recovery of an interrupted cycle. Successful recovery
// consumes every cell. The leased swap eliminates any residual
// private interruption, including during the rollback path.
include!("inline_reclaim.rs");
verus! {
proof fn unstage<T>(q:&Inline<T>,id:u8,tracked s:&mut State<T>,tracked t:&mut Lease,v:ThreadView,value:T)
    requires coherent(q,old(s)),staged(old(s),id,old(t),v,value),cost(old(s))==3,
    ensures coherent(q,final(s)),retained(final(s),id,final(t),v,value),cost(final(s))==2,
{
    abort_private(q,id,s,t);
}
spec fn valid_pending<T>(p:Pending<T>,value:T)->bool {
    coherent(&p.0,&p.1@) && accounted(&p.1@,p.2@@,p.3,value)
}

fn finish_lease<T>(q:Inline<T>,id:u8,Tracked(s):Tracked<State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<ViewSeen>,Ghost(value):Ghost<T>)
    ->(out:Result<T,Pending<T>>)
    requires coherent(&q,&s),cost(&s)==2,retained(&s,id,&t,vs@,value),
    ensures out.is_ok(),match out {
        Ok(x)=>x==value,
        Err(p)=>valid_pending(p,value) && cost(&p.1@)==2,
    },
{
    let tracked mut s=s;
    let tracked mut vs=vs;
    match recover_claim(&q,id,Tracked(&mut s),Tracked(t),Tracked(&mut vs),Ghost(value)) {
        Ok(x)=>{
            proof {cleared(&q,&s);}
            let _=dispose(q,Tracked(s));
            Ok(x)
        },
        Err(t)=>Err((q,Tracked(s),Tracked(vs),Miss::Send(id,Offer::Retained(t)))),
    }
}
fn repair_reserved<T>(q:Inline<T>,id:u8,x:T,Tracked(s):Tracked<State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<ViewSeen>)
    ->(out:Result<T,Pending<T>>)
    requires coherent(&q,&s),cost(&s)==4,held(&s.table.ledger,&t,id,Phase::Reserved),
        vs@.contains(s.table.seats[id].view),
    ensures out.is_ok(),match out {
        Ok(y)=>y==x,
        Err(p)=>valid_pending(p,x) && (cost(&p.1@)==2 || cost(&p.1@)==4),
    },
{
    let tracked mut s=s;
    let tracked mut vs=vs;
    let tracked mut t=t;
    let ghost before=vs@;
    let r=payload(&q,id,Some(x),Tracked(&mut s),Tracked(&mut t),Tracked(&mut vs));
    if let Err(original)=r {
        proof {ThreadView::contains_trans(vs@,before,s.table.seats[id].view);}
        let m=Miss::Admit(Admission::Retained(original.unwrap(),id,Tracked(t)));
        return Err((q,Tracked(s),Tracked(vs),m));
    }
    proof {
        ThreadView::contains_refl(vs@);
        unstage(&q,id,&mut s,&mut t,vs@,x);
    }
    finish_lease(q,id,Tracked(s),Tracked(t),Tracked(vs),Ghost(x))
}
fn repair<T>(pending:Pending<T>,Ghost(value):Ghost<T>)->(out:Result<T,Pending<T>>)
    requires valid_pending(pending,value),
    ensures out.is_ok(),match out {
        Ok(x)=>x==value,
        Err(p)=>valid_pending(p,value) && cost(&p.1@)<=cost(&pending.1@)
            && (cost(&p.1@)==2 || cost(&p.1@)==4),
    },
{
    let (q,Tracked(mut s),Tracked(vs),miss)=pending;
    match miss {
        Miss::Admit(Admission::Unavailable(x)) | Miss::Admit(Admission::Lost(x,_))
            | Miss::Send(_,Offer::Returned(x))=>{
                proof {cleared(&q,&s);}
                let _=dispose(q,Tracked(s));
                Ok(x)
            },
        Miss::Receive(Dispatch::Lost(_))=>Ok(reclaim_posted(q,Tracked(s),Ghost(value))),
        Miss::Send(k,Offer::Retained(t)) | Miss::Receive(Dispatch::Retained(k,t))=>
            finish_lease(q,k,Tracked(s),t,Tracked(vs),Ghost(value)),
        Miss::Send(k,Offer::Retry(_,token))=>{
            let Tracked(mut t)=token;
            proof {unstage(&q,k,&mut s,&mut t,vs@,value);}
            finish_lease(q,k,Tracked(s),Tracked(t),Tracked(vs),Ghost(value))
        },
        Miss::Admit(Admission::Retained(x,k,t))=>repair_reserved(q,k,x,Tracked(s),t,Tracked(vs)),
        _=>unreachable!(),
    }
}
}
