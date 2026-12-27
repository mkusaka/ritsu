// All hint observations are arbitrary. Each poll eventually executes a
// real locked recheck, regardless of stale loads and lost hint updates.
include!("subscription.rs");
#[path = "../src/hint_steps.rs"]
mod hint_steps;
use hint_steps::{probe_again, probe_limit};
include!("../src/occupancy_steps.rs");
macro_rules! checked_sample {
    (fn sample_occupancy($n:ident:usize,$used:ident:usize)->Option<bool> $sample:block
     $store:item $load:item) => {
        verus! {
            fn sample_occupancy($n:usize,$used:usize)->(out:Option<bool>)
                ensures out.is_some()==($n==1),out.is_some() ==> out.unwrap()==($used>0),
            $sample
        }
    }
}
occupancy_steps!(checked_sample);

verus! {
// New arrivals enter with no existing ticket. Probe samples can vary
// arbitrarily between iterations, including stale and repeated values.
fn probe_and_register<W>(q:&mut BTreeMap<u128,W>, next:&mut u128,
    ticket:&mut Option<u128>, value:W, sending:bool, misses:u16,
    samples:&Vec<bool>, actually_ready:bool) -> (out:(bool,Option<W>,usize))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), actually_ready || *old(next)<u128::MAX,
        old(ticket).is_none(), samples.len()>=(if misses>=32 {1int} else {128int}),
    ensures out.0==actually_ready, btree_map_wf(final(q)),
        1<=out.2<=128, misses>=32 ==> out.2==1,
        out.2<128 && misses<32 ==> samples@[out.2-1]!=sending,
        if actually_ready {
            final(ticket).is_none() && final(q)@==old(q)@ && out.1==Some(value)
        } else {
            *final(ticket)==Some(*old(next)) && final(q)@==old(q)@.insert(*old(next),value)
            && out.1.is_none()
        },
{
    let mut left=probe_limit(misses);
    let mut i=0usize;
    while left>0
        invariant
            i+left<=128, i+left<=samples.len(), misses>=32 ==> i+left<=1,
            left>0 ==> i+left==(if misses>=32 {1int} else {128int}),
            left==0 ==> i>0 && (i==128 || misses>=32 || samples@[i-1]!=sending),
        decreases left,
    {
        left=probe_again(left,sending,samples[i]);
        i+=1;
    }
    let (grant,retired)=poll_retry(q,next,ticket,value,actually_ready);
    (grant,retired,i)
}
}
