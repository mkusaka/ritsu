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
}
