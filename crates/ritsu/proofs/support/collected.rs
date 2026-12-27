// Both callers supply the production collection_steps! from cleanup_steps.rs.
macro_rules! checked_collection {
    (fn take_collected<T>($a:ident:&mut Vec<T>)->Vec<T> $take:block
     fn retire_collected<T>($items:ident:Vec<T>,$dispose:ident:impl Fn(T)) {
         for $v:ident in $iter:ident {
             $call:expr;
         }
     }) => {
        verus! {
            fn take_collected<T>($a:&mut Vec<T>)->(out:Vec<T>)
                ensures out@==old($a)@,final($a)@.len()==0,
            $take

            fn retire_collected<T,D:Fn(T)>($items:Vec<T>,$dispose:D)->(out:Ghost<Seq<T>>)
                requires forall|v:T| #[trigger] $dispose.requires((v,)),
                ensures out@==$items@,
                    forall|i:int| #![trigger out@[i]] 0<=i<out@.len() ==> $dispose.ensures((out@[i],),()),
            {
                let ghost mut log=Seq::<T>::empty();
                for $v in it: $iter
                    invariant
                        it.seq()==$items@,log.len()==it.index(),
                        forall|v:T| #[trigger] $dispose.requires((v,)),
                        forall|i:int| #![trigger log[i]] 0<=i<log.len() ==>
                            log[i]==$items@[i] && $dispose.ensures((log[i],),()),
                {
                    $call;
                    proof {
                        let old=log;
                        log=log.push($v);
                        assert forall|i:int| #![trigger log[i]] 0<=i<log.len() implies
                            log[i]==$items@[i] && $dispose.ensures((log[i],),()) by {
                            if i<old.len() {assert(old[i]==log[i]);}
                        }
                    }
                }
                assert(log =~= $items@);
                Ghost(log)
            }
        }
    }
}
collection_steps!(checked_collection);

verus! {
// Drop runs in either case, even after the successful handoff.
// Each completed result goes to exactly one of caller and disposal.
fn leave_group<T,D:Fn(T)>(mut items:Vec<T>,complete:bool,dispose:D)
    ->(out:(Option<Vec<T>>,Ghost<Seq<T>>))
    requires forall|v:T| #[trigger] dispose.requires((v,)),
    ensures if complete {out.0.is_some() && out.0.unwrap()@==items@ && out.1@.len()==0}
        else {out.0.is_none() && out.1@==items@},
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==> dispose.ensures((out.1@[i],),()),
{
    let result=if complete {Some(take_collected(&mut items))}else{None};
    let log=retire_collected(take_collected(&mut items),dispose);
    (result,log)
}
}
