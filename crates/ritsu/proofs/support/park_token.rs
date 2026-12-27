// scripts/drive-proof.py projects the unsuccessful steal tail here.
// The effect of an arbitrary returning callback on the token is unknown.
// The contract of Thread::unpark is assumed, including token coalescing.
verus! {
fn callback(token:&mut bool,left:bool)
    ensures *final(token)==left,
{
    *token=left;
}

fn restore(token:&mut bool)
    ensures *final(token),
{
    *token=true;
}

fn failed_lease(mut token:bool,left:bool)->(returned_token:bool)
    ensures returned_token,
{
    // FAILED_LEASE
    token
}

fn before_park(before:bool,outcomes:&[bool])->(token:bool)
    ensures token==(before || outcomes@.len()>0),
{
    let mut available=before;
    let mut i=0usize;
    while i<outcomes.len()
        invariant i<=outcomes@.len(),available==(before || i>0),
        decreases outcomes@.len()-i,
    {
        available=failed_lease(available,outcomes[i]);
        i+=1;
    }
    available
}

// A successful transfer can return after shutdown. Stop owns the
// uninstalled entry at destruction, never the next executor tick.
fn checked_transfer<T>(scan:bool,job:Option<T>,closed:bool)->(out:Result<Option<T>,Option<T>>)
    ensures out==if scan && job.is_some() && closed {Err(job)} else {Ok(job)},
{
    // TRANSFER_GUARD
    Ok(job)
}

// Ticket dispatch always receives Some(&pool). Stop leaves the
// worker immediately. The remaining cases are no admission or Admit.
fn ticket_park(more:bool,admitted:bool,tick:bool,saturated:bool,open_after:bool)
        ->(out:(bool,bool))
    ensures admitted ==> out.1,
        admitted ==> !out.0,
        tick ==> !out.0,
        tick && saturated && open_after ==> out.1,
        out.0 == (!admitted && !tick),
{
    let pool=Some(0u8);
    let mut rescan=if admitted { /*MORE*/ } else {false};
    // TICKET_PARK
    (false,rescan)
}

// A driver callback that observed shutdown on return cannot reach tick.
// Turns without a driver batch continue to use the ordinary loop gate.
fn atomic_after_pass(served:bool,closed:bool)->(tick_allowed:bool)
    ensures tick_allowed==!(served && closed),
{
    // ATOMIC_CALLBACK // atomic cut
    true
}

fn locked_after_pass(served:bool,closed:bool)->(tick_allowed:bool)
    ensures tick_allowed==!(served && closed),
{
    // LOCKED_CALLBACK
    true
}

const SERVICE_LIMIT:u8=/*LIMIT*/;

// A turn is due when the clock says so, at any time. That can only
// shorten the count between two services.
// Without a socket or timer there is nothing to serve and the count stays.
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
// countdown as a busy turn. A socket or timer is registered throughout. Bound the suffix since the last service at
// each prefix, allowing an arbitrary initial phase.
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
