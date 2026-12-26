// Shared packed-word orderings and CAS.
macro_rules! fifo_orders {
    ($load:ident,$win:ident,$loss:ident) => {
        verus! {
            const OBSERVE:Ordering=Ordering::$load;
            const WIN:Ordering=Ordering::$win;
            const LOSS:Ordering=Ordering::$loss;
        }
    }
}
ticket_orderings!(fifo_orders);

verus! {
fn attempt(a:&PAtomicWeakU64,current:u64,next:u64,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(actual):Ghost<u64>)->(out:Result<Ghost<Rmw<u64>>,u64>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,actual),
    ensures a.loc()==final(p).loc(),match out {
        Ok(c)=>valid(c@) && current==actual && c@.previous==current && c@.next==next &&
            c@.order==commit() && c@.start==old(vs)@ && c@.end==final(vs)@ &&
            c@.before==*old(p) && c@.after==*final(p) && c@.op.load_timestamp==last &&
            frontier(*final(p),base,last+1,next),
        Err(lost)=>lost!=current && *final(p)==*old(p) && final(vs)@.contains(old(vs)@),
    },
{
    let tracked rel=ReleaseViewSeen::new();
    let (cas,Tracked(acq),Ghost(op))=a.compare_exchange(current,next,WIN,LOSS,
        Tracked(&mut *vs),Tracked(rel),Tracked(&mut *p));
    if let Err(lost)=cas {return Err(lost);}
    let ghost c=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous:current,next,op,order:WIN};
    proof {extend(c,base,last,actual);}
    Ok(Ghost(c))
}

}
