// Use the same RMW visibility chain as the packed queues. This model
// concerns the admission gate only, never a kernel buffer access.
include!("retry.rs");
include!("../../ritsu/src/uring_transition.rs");
macro_rules! ordering_spec {
    ($load:ident,$success:ident,$failure:ident) => {
        verus! {
            spec fn initial_order()->Ordering {Ordering::$load}
            spec fn winning_order()->Ordering {Ordering::$success}
            spec fn lost_order()->Ordering {
                if cfg!(gate_relaxed_control){Ordering::Relaxed}else{Ordering::$failure}
            }
        }
    };
}
gate_orders!(ordering_spec);
macro_rules! phase_spec {
    ($act:item fn transition($v:ident:u8,$a:ident:Action)->Option<u8> $body:block) => {
        verus! {
            $act
            spec fn target($v:u8,$a:Action)->Option<u8> $body
            fn transition($v:u8,$a:Action)->(out:Option<u8>)
                ensures out==target($v,$a),out.is_some() ==> $v<out.unwrap()<=4,
            $body
        }
    };
    (fn retry_phase($p:ident:&mut u8,$r:ident:Result<u8,u8>)->bool $body:block) => {
        verus! {
            fn retry_phase($p:&mut u8,$r:Result<u8,u8>)->(ok:bool)
                ensures ok==$r.is_ok(), *final($p)==match $r {Ok(_)=>*old($p),Err(actual)=>actual},
            $body
        }
    };
}
gate_transition!(phase_spec);
gate_retry!(phase_spec);

verus! {
proof fn terminal_visibility(cuts:Seq<Rmw<u8>>,first:int,last:int,a:Action,b:Action)
    requires chain(cuts,first,last),last==first+1,cuts[first].previous==0,
        target(0,a)==Some(cuts[first].next),
        target(cuts[last].previous,b)==Some(cuts[last].next),
        cuts[first].order==winning_order(),cuts[last].order==winning_order(),
    ensures cuts[last].end.contains(cuts[first].start),
        cuts[first].next==1 || cuts[first].next==2,
        cuts[last].next==3 || cuts[last].next==4,
        forall|action:Action| #[trigger] target(cuts[last].next,action).is_none(),
{
    reveal(linked);
    link(cuts[first],cuts[last]);
    visible(cuts,first,last);
}

// The failed comparison must report the value observed in modification
// order. Treat that correspondence as a premise, not as a property of
// the pinned external compare_exchange wrapper.
proof fn loser_observes_winner(w:Rmw<u8>,actual:u8,view:ThreadView,end:ThreadView,
    acq:ThreadView,op:UpdateData,after:AtomicPointsTo<u8>)
    requires valid(w),w.order==winning_order(),op.load_timestamp==w.op.load_timestamp+1,
        update_fail(w.after,after,view,end,acq,actual,lost_order(),op),
    ensures actual==w.next,after==w.after,end.contains(w.start),
{
    if lost_order()==Ordering::Acquire {
        retry::observed(w,actual,view,end,acq,op,after);
    }
}
}

verus! {
proof fn gate_acquires_initial_observation()
    ensures initial_order()==Ordering::Acquire,
{}

// A contention witness is a successful intervening action at this gate.
// After losing once, the observer either has no legal transition or
// can only try a terminal transition. No legal third retry exists.
fn contention(before:u8,action:Action,other:Action)->(out:(u8,bool))
    requires target(before,action).is_some(),target(before,other).is_some(),
    ensures out.0==target(before,other).unwrap(),before<out.0,
        out.1==target(out.0,action).is_some(),
        out.1 ==> out.0==1 || out.0==2,
        out.1 ==> forall|a:Action| #[trigger] target(out.0,a).is_some() ==>
            target(out.0,a).unwrap()>=3,
{
    let mut phase=before;
    let actual=transition(before,other).unwrap();
    let won=retry_phase(&mut phase,Err(actual));
    assert(!won);
    (phase,transition(phase,action).is_some())
}
}
