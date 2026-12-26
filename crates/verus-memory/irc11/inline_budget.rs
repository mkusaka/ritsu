// The private swap makes one repair sufficient even if a word CAS
// fails. No fairness assumption or unbounded retry loop is required.
include!("inline_repair.rs");
verus! {
fn bounded<T>(value:T,local:bool)->(out:T)
    ensures out==value,
{
    let pending=match queue_roundtrip(value,local) {
        Ok((x,_))=>return x,
        Err(p)=>p,
    };
    let repaired=repair(pending,Ghost(value));
    assert(repaired.is_ok());
    match repaired {Ok(x)=>x,Err(_)=>unreachable!()}
}
}
