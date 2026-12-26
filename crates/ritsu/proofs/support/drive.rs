// scripts/drive-proof.py inserts the real admission and clock bodies.
#![allow(dead_code)]
use vstd::prelude::*;
include!("idle_selectors.rs");
// CLOCK

verus! {
// An attempted call records a visit regardless of whether it finds a job.
fn attempt(seen:&mut bool,hit:Option<u8>)->(out:Option<u8>)
    ensures *final(seen),out==hit,
{
    *seen=true;
    hit
}

fn fallback(full_scan:bool,draining:&mut bool,published:bool,
            local_seen:&mut bool,remote_seen:&mut bool,
            local_job:Option<u8>,remote_job:Option<u8>)->(out:Option<u8>)
    requires !*old(local_seen),
    ensures
        *final(local_seen)==(full_scan || *old(draining) || published),
        *final(draining)==(*final(local_seen) && local_job.is_some()),
        *final(remote_seen)==(*old(remote_seen) || (full_scan && !*final(draining))),
        out==if *final(draining) {local_job} else if full_scan {remote_job} else {None},
{
    // FALLBACK
}

fn iteration(pool_size:usize,mut turns:u8,mut warm:bool,mut draining:bool,published:bool,
        first:Option<u8>,local_job:Option<u8>,remote_job:Option<u8>,
        frame:BusyFrame)->(out:(bool,bool,BusyFrame))
    requires pool_size>0,turns==frame.turn,turns<32,warm==frame.warm,draining==frame.draining,
    ensures ({
        let next=out.2;
        let owner=BusyFrame{draining:false,visited:out.0,..frame};
        let after=BusyFrame{draining:false,..next};
        let peer=BusyFrame{visited:out.1,..frame};
        &&& tick(owner,after) && delay(after)<delay(owner)
        &&& pool_size>1 ==> tick(peer,next) && delay(next)<delay(peer)
        &&& turns==0 ==> out.0
        &&& pool_size>1 && warm && turns==1 && draining ==> out.1
    }),
{
    let armed=false;
    let mut local_seen=false;
    let mut remote_seen=false;
    // PREFERRED
    if preferred.is_none() {
        let _=fallback(full_scan,&mut draining,published,&mut local_seen,&mut remote_seen,
            local_job,remote_job);
    }
    // TICK
    let next=BusyFrame{turn:turns,warm,draining,visited:false,..frame};
    (local_seen,remote_seen,next)
}
}
fn main() {}
