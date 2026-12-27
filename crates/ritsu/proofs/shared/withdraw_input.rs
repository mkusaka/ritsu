mod withdrawal {
    include!("../../src/channel/withdrawal.rs");
}
use withdrawal::Action as Planned;

verus! {
enum Withdrawal<W,T> { Retire(W), Wake(W), Discard(Option<T>) }

// The shared cancellation cut returns the registration or a successor,
// never both. The final visit owns the private value on every path.
fn record_action<W,T>(action:Planned<W>,value:&mut Option<T>)->(out:Withdrawal<W,T>)
    ensures match action {
        Planned::Retire(w)=>out==Withdrawal::Retire(w) && *final(value)==*old(value),
        Planned::Wake(w)=>out==Withdrawal::Wake(w) && *final(value)==*old(value),
        Planned::Discard=>out==Withdrawal::Discard(*old(value)) && final(value).is_none(),
    },
{
    match action {
        Planned::Retire(w)=>Withdrawal::Retire(w),
        Planned::Wake(w)=>Withdrawal::Wake(w),
        Planned::Discard=>Withdrawal::Discard(value.take()),
    }
}

fn withdraw_input<W,T,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    retired:Option<W>,next:Option<W>,value:&mut Option<T>,run:R,dispose:D,
) -> (out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires retired.is_none() || next.is_none(),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(value).is_none(),first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==if retired.is_some() || next.is_some() {2int} else {1int},
        retired.is_some() ==> run.ensures((Withdrawal::Retire(retired.unwrap()),),out.1@[0]),
        next.is_some() ==> run.ensures((Withdrawal::Wake(next.unwrap()),),out.1@[0]),
        run.ensures((Withdrawal::Discard(*old(value)),),out.1@.last()),
{
    let mut actions=Vec::new();
    let (first,second,last)=withdrawal::plan(retired,next);
    if let Some(action)=first {actions.push(record_action(action,value));}
    if let Some(action)=second {actions.push(record_action(action,value));}
    actions.push(record_action(last,value));
    let (first,log)=visit_all(actions,run,dispose);
    proof {
        earliest(log@);
        assert(run.ensures((actions@[0],),log@[0]));
        let last=log@.len()-1;
        assert(run.ensures((actions@[last],),log@[last]));
    }
    (first,log)
}
}
