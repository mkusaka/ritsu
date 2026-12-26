// A closed offer returns the exact unstarted future for the next worker
// or the caller. This path never publishes a cancellation result.
include!("worker_rollback.rs");
#[allow(unused_macros)]
mod recovery {
use vstd::prelude::*;
include!("../../ritsu/src/runtime/reply/inline_steps.rs");

macro_rules! check_reclaim {
    (fn never_started<W>($w:ident:&Option<Option<W>>)->bool $check:block
     fn reclaim_body<T>($fresh:ident:bool,$body:ident:&mut Option<T>)->Option<T> $take:block) => {
        verus! {
            pub(super) fn never_started<W>($w:&Option<Option<W>>)->(out:bool)
                ensures out==(*$w==Some(None)),
            $check
            pub(super) fn reclaim_body<T>($fresh:bool,$body:&mut Option<T>)->(out:Option<T>)
                ensures if $fresh {out==*old($body) && final($body).is_none()}
                    else {out.is_none() && *final($body)==*old($body)},
            $take
        }
    };
}
reclaim_steps!(check_reclaim);
}
use recovery::{never_started,reclaim_body};
verus! {
struct Unstarted<F> {
    worker:Option<Option<u8>>,
    body:Option<F>,
    reservation:Option<Credit>,
}

// The credit can become visible to another producer only after the
// unpinned body has been taken and the runner can no longer poll it.
fn return_recovered<F>(task:&Unstarted<F>,credit:Credit,lane:&LaneReceipt,
        Ghost(lease):Ghost<LeaseTrace>)->(bit:u8)
    requires task.reservation.is_none(),task.body.is_none(),task.worker==Some(None),
        holds(lease),matches_lane(*lane,lease),
        credit.worker==lane.worker,credit.position==lane.lane as int*7+lease.index,
    ensures bit==1u8<<lease.index,lane.previous&bit==0,
        lane.previous|bit==lease.mask[lease.release].next,
{
    let (_,bit)=lane_release(credit.position,lane.previous,Ghost(lease),Ghost(lane.lane));
    bit
}
}

verus! {
fn refused_offer<T,H>(cell:&PCell<Option<Unstarted<T>>>,Tracked(token):Tracked<&mut PointsTo<Option<Unstarted<T>>>>,
        value:T,handle:H,lane:&LaneReceipt,word:[u8;8],id:u8,local:bool,
        Ghost(p):Ghost<pick::Board>,Ghost(x):Ghost<Refusal>,Ghost(stage):Ghost<Stage>)
        ->(out:(T,H,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        rollback_cut(x,stage,vstd::bytes::spec_u64_from_le_bytes(word@)),
        pick::initialized(word,p,id),pick::sealed(word),id==x.lease.index,matches_lane(*lane,x.lease),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==value,out.1==handle,out.2==1u8<<id,lane.previous&out.2==0,
        lane.previous|out.2==x.lease.mask[x.lease.release].next,
        !ticket(id)(vstd::bytes::spec_u64_from_le_bytes(word@)),
        x.lease.mask[x.lease.release].end.contains(x.full.start),
        x.lease.mask[x.lease.release].end.contains(x.empty.end),
{
    let position=lane_claim(lane.seen,lane.lane,Ghost(x.lease));
    let packet=Unstarted{reservation:Some(Credit{worker:lane.worker,position}),
        worker:Some(None),body:Some(value)};
    let mut returned=reclaim(cell,Tracked(&mut *token),packet,word,id,local,
        Ghost(p),Ghost(x),Ghost(stage)).unwrap();
    let credit=returned.reservation.take().unwrap();
    let fresh=never_started(&returned.worker);
    assert(fresh);
    if cfg!(release_before_move_control) {
        let bit=return_recovered(&returned,credit,lane,Ghost(x.lease));
        return (returned.body.take().unwrap(),handle,bit);
    }
    let future=reclaim_body(fresh,&mut returned.body);
    let bit=return_recovered(&returned,credit,lane,Ghost(x.lease));
    (future.unwrap(),handle,bit)
}
}
