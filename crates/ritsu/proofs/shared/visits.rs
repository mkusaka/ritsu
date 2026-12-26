include!("../../src/primitives/visit_steps.rs");

verus! {
type Outcome<F>=Option<(F,bool)>;

spec fn retained<F>(log:Seq<Outcome<F>>)->Option<F>
    decreases log.len(),
{
    if log.len()==0 {None}
    else {
        let prior=retained(log.drop_last());
        match log.last() {
            Some((f,false)) if prior.is_none()=>Some(f),
            _=>prior,
        }
    }
}

spec fn secondary<F>(first:Option<F>,result:Outcome<F>)->Option<F> {
    match result {
        Some((f,guarded)) if guarded || first.is_some()=>Some(f),
        _=>None,
    }
}

#[verifier::prophetic]
spec fn disposed<F,D:Fn(F)>(dispose:D,log:Seq<Outcome<F>>)->bool {
    forall|i:int| #![trigger log[i]] 0<=i<log.len() ==>
        if let Some(f)=secondary(retained(log.take(i)),log[i]) {dispose.ensures((f,),())} else {true}
}

#[verifier::prophetic]
spec fn traversed<T,F,R:Fn(T)->Outcome<F>>(run:R,items:Seq<T>,log:Seq<Outcome<F>>)->bool {
    &&& log.len()<=items.len()
    &&& forall|i:int| #![trigger log[i]] 0<=i<log.len() ==> run.ensures((items[i],),log[i])
}
}

macro_rules! checked_visit {
    (#[inline]
     fn visit_all<T,F>($items:ident:impl IntoIterator<Item=T>,
        mut $run:ident:impl FnMut(T)->Option<(F,bool)>,mut $dispose:ident:impl FnMut(F))->Option<F> {
        let mut $first:ident=None;
        for $item:ident in $iter:ident {
            let $outcome:ident=$call:expr;
            if let Some(($payload:ident,$guarded:ident))=$fault:ident {
                if let Some($later:ident)=$keep:ident($($args:tt)*) {
                    $discard:expr;
                }
            }
        }
        $result:ident
    })=>{
        verus! {
            fn visit_all<T,F,R:Fn(T)->Outcome<F>,D:Fn(F)>($items:Vec<T>,$run:R,$dispose:D)
                ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
                requires forall|item:T| #[trigger] $run.requires((item,)),
                    forall|f:F| #[trigger] $dispose.requires((f,)),
                ensures traversed($run,$items@,out.1@),out.1@.len()==$items@.len(),
                    out.0==retained(out.1@),disposed($dispose,out.1@),
            {
                let mut $first=None;
                let ghost mut log=Seq::<Outcome<F>>::empty();
                for $item in it: $iter
                    invariant
                        forall|v:T| #[trigger] $run.requires((v,)),
                        forall|f:F| #[trigger] $dispose.requires((f,)),
                        log.len()==it.index(),it.seq()==$items@,
                        traversed($run,$items@,log),$first==retained(log),disposed($dispose,log),
                {
                    let $outcome=$call;
                    let ghost mut released=None;
                    if let Some(($payload,$guarded))=$fault {
                        if let Some($later)=$keep($($args)*) {
                            $discard;
                            proof {released=Some($later);}
                        }
                    }
                    proof {
                        let old_log=log;
                        log=log.push($outcome);
                        assert(log.drop_last() =~= old_log);
                        assert(log.last()==$outcome);
                        assert(released==secondary(retained(old_log),$outcome));
                        assert forall|i:int| #![trigger log[i]] 0<=i<log.len() implies
                            if let Some(f)=secondary(retained(log.take(i)),log[i]) {
                                $dispose.ensures((f,),())
                            } else {true} by {
                            if i<old_log.len() {
                                assert(log.take(i) =~= old_log.take(i));
                                assert(log[i]==old_log[i]);
                            } else {assert(log.take(i) =~= old_log);}
                        }
                    }
                }
                ($result,Ghost(log))
            }
        }
    }
}
visit_steps!(checked_visit);

verus! {
spec fn eligible<F>(fault:Outcome<F>)->bool {
    fault.is_some() && !fault.unwrap().1
}
spec fn first_failure<F>(log:Seq<Outcome<F>>,saved:Option<F>)->bool {
    if let Some(f)=saved {
        exists|i:int| #![trigger log[i]] 0<=i<log.len() && log[i]==Some((f,false))
            && forall|j:int| #![trigger log[j]] 0<=j<i ==> !eligible(log[j])
    } else {
        forall|j:int| #![trigger log[j]] 0<=j<log.len() ==> !eligible(log[j])
    }
}

proof fn earliest<F>(log:Seq<Outcome<F>>)
    ensures first_failure(log,retained(log)),
    decreases log.len(),
{
    if log.len()>0 {
        let before=log.drop_last();
        earliest(before);
        let last=log.len()-1;
        if retained(before).is_some() {
            let f=retained(before).unwrap();
            let i=choose|i:int| #![trigger before[i]] 0<=i<before.len() && before[i]==Some((f,false))
                && forall|j:int| #![trigger before[j]] 0<=j<i ==> !eligible(before[j]);
            assert(log[i]==before[i]);
            assert forall|j:int| #![trigger log[j]] 0<=j<i implies !eligible(log[j]) by {
                assert(before[j]==log[j]);
            }
        } else {
            assert forall|j:int| #![trigger log[j]] 0<=j<last implies !eligible(log[j]) by {
                assert(before[j]==log[j]);
            }
            if eligible(log.last()) {
                assert(log[last]==Some((log.last().unwrap().0,false)));
            }
        }
    }
}
}
