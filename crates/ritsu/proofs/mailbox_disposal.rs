include!("mailbox.rs");
include!("support/failure.rs");
include!("shared/visits.rs");

verus! {

// Project the standard array iterator into the visit loop's vector model.
// Iterator order is an explicit adapter requirement at this call boundary.
fn discard_and_visit<T,F,R:Fn(Option<T>)->Outcome<F>,D:Fn(F),
        A:Fn([Option<T>;7])->Vec<Option<T>>>(
    slots:&mut [Option<T>;7],Ghost(b):Ghost<[u8;8]>,project:A,run:R,dispose:D,
)->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires valid(b),closed(b),aligned(contents(b),old(slots)@),
        project.requires((*old(slots),)),
        forall|s:Vec<Option<T>>| #[trigger] project.ensures((*old(slots),),s) ==> s@==old(slots)@,
        forall|item:Option<T>| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures full(final(slots)@)==0,
        forall|i:int| 0<=i<7 ==> #[trigger] final(slots)@[i].is_none(),
        out.1@.len()==7,traversed(run,old(slots)@,out.1@),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        forall|i:int| #![trigger contents(b)[i]] 0<=i<contents(b).len() ==>
            run.ensures((Some(payloads(contents(b),old(slots)@)[i]),),out.1@[contents(b)[i] as int]),
{
    let detached=discard(slots,Ghost(b));
    let items=project(detached);
    assert(items@==old(slots)@);
    let (first,log)=visit_all(items,run,dispose);
    proof {
        earliest(log@);
        assert forall|i:int| #![trigger contents(b)[i]] 0<=i<contents(b).len() implies
            run.ensures((Some(payloads(contents(b),old(slots)@)[i]),),log@[contents(b)[i] as int]) by {
            let k=contents(b)[i] as int;
            assert(0<=k<7 && old(slots)@[k].is_some());
            assert(run.ensures((items@[k],),log@[k]));
        }
    }
    (first,log)
}

// A cancelled listener and value occupy separate, consecutive scopes.
fn cancel_wait<F,R:Fn(bool)->Outcome<F>,D:Fn(F)>(run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires forall|flag:bool| #[trigger] run.requires((flag,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures out.1@.len()==2,
        run.ensures((true,),out.1@[0]),run.ensures((false,),out.1@[1]),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
{
    let mut actions=Vec::new();
    actions.push(true);
    actions.push(false);
    let (first,log)=visit_all(actions,run,dispose);
    proof {
        earliest(log@);
        assert(run.ensures((actions@[0],),log@[0]));
        assert(run.ensures((actions@[1],),log@[1]));
    }
    (first,log)
}
}
