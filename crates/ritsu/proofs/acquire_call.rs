include!("credit_handles.rs");

verus! {
// The active call carries the registration. On delivery the pool moves
// into Staged, even if retiring the observer subsequently unwinds.
struct AcquireCall<P> { pool:P,ticket:Option<u128>,right:Tracked<Option<Waiting<P>>> }
fn acquire_cut<P,W>(m:&mut Pool<P,W>,call:AcquireCall<P>,wake:Option<W>)
    ->(out:Result<Option<Staged<P>>,AcquireCall<P>>)
    requires old(m).inv(),pending_handle(&old(m).live@,call.right@,call.ticket,call.pool),
        wake.is_some() && call.ticket.is_none() ==> old(m).free>0 || old(m).next<u128::MAX,
    ensures final(m).inv(),same_pool(old(m),final(m)),
        match out {
            Err(next)=>wake.is_some() && next.ticket.is_some() && next.pool==call.pool
                && pending_handle(&final(m).live@,next.right@,next.ticket,next.pool)
                && (call.ticket.is_some() ==> call.ticket==next.ticket),
            Ok(result)=>result.is_some()==wake.is_some()
                && (result.is_some() ==> final(m).staged(&result.unwrap()) && result.unwrap().pool==Some(call.pool))
                && final(m).live@@.dom()==advance(old(m).live@@.dom(),call.ticket,None),
        },
{
    let AcquireCall{pool,mut ticket,right:Tracked(right)}=call;
    if let Some(w)=wake {
        let mut source=Some(pool);
        let (stage,right,_)=m.poll(&mut source,&mut ticket,Tracked(right),w);
        if stage.is_some() {Ok(stage)} else {Err(AcquireCall{pool:source.unwrap(),ticket,right})}
    } else {
        if let Some(k)=ticket {
            let tracked token=right.tracked_unwrap();
            m.withdraw_waiter(pool,k,Tracked(token));
        }
        Ok(None)
    }
}
}
