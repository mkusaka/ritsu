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
}
