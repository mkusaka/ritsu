// scripts/drive-proof.py inserts the production bodies.
#![allow(dead_code)]
use vstd::prelude::*;
fn main() {}
verus! {
// A successful transfer can return after shutdown. Stop owns the
// uninstalled entry at destruction, never the next executor tick.
fn checked_transfer<T>(scan:bool,job:Option<T>,closed:bool)->(out:Result<Option<T>,Option<T>>)
    ensures out==if scan && job.is_some() && closed {Err(job)} else {Ok(job)},
{
    // TRANSFER_GUARD
    Ok(job)
}

// A worker that admitted a job wakes itself again if more may follow.
// With stealing it always scans once more before it sleeps.
fn after_admission(more:bool,pool:Option<u8>)->(rescan:bool)
    ensures rescan==(more || pool.is_some()),
{
    /*MORE*/
}

const SERVICE_LIMIT:u8=/*LIMIT*/;

// A turn is due when the clock says so, at any time. That can only
// shorten the count between two services.
// Without a registration there is nothing to serve and the count stays.
fn service_turn(left:&mut u8,due:bool,vacant:bool)->(served:bool)
    requires 1<=*old(left)<=SERVICE_LIMIT,
    ensures served==(!vacant && (*old(left)==1 || due)),
        1<=*final(left)<=SERVICE_LIMIT,
        served ==> *final(left)==SERVICE_LIMIT,
        vacant ==> *final(left)==*old(left),
        !vacant && !served ==> *final(left)+1==*old(left),
{
    // COUNTDOWN
}

// A returning park either served the reactor directly or took the same
// countdown as a busy turn. A socket is registered throughout. Bound the
// suffix since the last service at each prefix, from any initial phase.
fn service_trace(mut phase:u8,immediate:&[bool],due:&[bool])->(serviced:bool)
    requires 1<=phase<=SERVICE_LIMIT,due@.len()==immediate@.len(),
    ensures immediate.len()>=SERVICE_LIMIT ==> serviced,
{
    let mut any=false;
    let mut age=0u8;
    let mut i=0usize;
    while i<immediate.len()
        invariant i<=immediate.len(),due@.len()==immediate@.len(),1<=phase<=SERVICE_LIMIT,
            phase+age<=SERVICE_LIMIT,!any ==> age==i,
        decreases immediate.len()-i,
    {
        if immediate[i] {
            any=true;
            phase=SERVICE_LIMIT;
            age=0;
        } else {
            let served=service_turn(&mut phase,due[i],false);
            if served {any=true;age=0;} else {age+=1;}
        }
        i+=1;
    }
    any
}
}
