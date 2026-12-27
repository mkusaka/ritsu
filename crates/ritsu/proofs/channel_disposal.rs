include!("fifo_rights.rs");
include!("support/failure.rs");
include!("shared/visits.rs");

verus! {

// Detach both observer maps and consume exactly the tracked FIFO values.
// Each destructor runs behind run_batch's catch boundary. External
// unwinding and the result of each callback are inputs to the visit loop.
fn final_receiver<T,W,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,run:R,dispose:D,
) -> (out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<F>,Ghost<Seq<Outcome<F>>>))
    requires safe(old(q),old(r)),
        forall|item:T| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures
        safe(final(q),final(r)),final(q).closed,
        final(r).fifo.len()==0,final(r).private==old(r).private,
        detached_maps(old(q).readers@,old(q).writers@,out.0),
        out.0.is_some()==!old(q).closed,
        out.2@.len()==old(r).fifo.len(),
        traversed(run,view_values(old(r).fifo),out.2@),
        first_failure(out.2@,out.1),disposed(dispose,out.2@),
{
    let (observers,detached)=seal(q,Tracked(&mut *r),true);
    let values=detached.unwrap();
    let (reported,Ghost(log))=visit_all(values,run,dispose);
    proof {earliest(log);}
    (observers,reported,Ghost(log))
}
}
