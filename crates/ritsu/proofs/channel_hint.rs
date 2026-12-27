// All hint observations are arbitrary. Each poll eventually executes a
// real locked recheck, regardless of stale loads and lost hint updates.
include!("subscription.rs");
include!("../src/hint_steps.rs");
macro_rules! checked_hint {
    (fn probe_limit($m:ident:u16)->u16 $limit:block
     fn probe_again($l:ident:u16,$s:ident:bool,$o:ident:bool)->u16 $again:block
     fn miss_count($x:ident:u16)->u16 $miss:block) => {
        verus! {
            fn probe_limit($m:u16)->(out:u16)
                ensures 1<=out<=128, $m>=32 ==> out==1,
            $limit
            fn probe_again($l:u16,$s:bool,$o:bool)->(out:u16)
                ensures $l>0 ==> out<$l, $s!=$o ==> out==0,
            $again
            fn miss_count($x:u16)->(out:u16)
                ensures out<16384, $x<16383 ==> out==$x+1,
            $miss
        }
    }
}
hint_steps!(checked_hint);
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
    samples:&Vec<bool>, actually_ready:bool) -> (out:(bool,Option<W>))
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), actually_ready || *old(next)<u128::MAX,
        old(ticket).is_none(), samples.len()>=128,
    ensures out.0==actually_ready, btree_map_wf(final(q)),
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
        invariant i+left<=128, samples.len()>=128,
        decreases left,
    {
        left=probe_again(left,sending,samples[i]);
        i+=1;
    }
    poll_retry(q,next,ticket,value,actually_ready)
}
}
