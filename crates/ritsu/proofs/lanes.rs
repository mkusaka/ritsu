// Admission reuses the same seven-byte routing as the ready scheduler.
// All lanes share one array of payload slots, including a short tail.
include!("../../verus-memory/proofs/box_queue.rs");
mod route {include!("ticket_route.rs");}
include!("../src/runtime/lane_steps.rs");
macro_rules! checked_lane {
    (fn lane_mask($r:ident:usize)->u8 $b:block) => {
        verus! {
            spec fn limit(n:usize)->int {if n<7 {n as int} else {7int}}
            fn lane_mask($r:usize)->(out:u8)
                ensures out < 128, (out==0) == ($r==0),
                    forall|j:u8| #![auto] j<7 ==> ((out & (1u8<<j))!=0 <==> j<limit($r)),
            {
                proof {
                    let n=limit($r) as usize;
                    let base=1u8<<n;
                    assert(0u8<base && base<=128u8 && (base==1u8 <==> n==0usize)) by(bit_vector)
                        requires base==1u8<<n,n<=7usize;
                    let mask=(base-1) as u8;
                    assert forall|j:u8| #![auto] j<7 implies ((mask & (1u8<<j))!=0 <==> j<n) by {
                        assert((mask & (1u8<<j))!=0u8 <==> (j as usize)<n) by(bit_vector)
                            requires n<=7usize,j<7u8,base==1u8<<n,base>0u8,mask==(base-1u8) as u8;
                    }
                }
                $b
            }
        }
    }
}
lane_steps!(checked_lane);
verus! {
// A bit belongs to the configured capacity, irrespective of other
// reservations. Releasing the lease recovers that lane and byte.
fn locate_lease(capacity:usize, lane:usize, bits:u8)->(out:(usize,u8))
    requires lane as int * 7 < capacity,
        0 < bits < 128,
        forall|i:u8| #![auto] i<7 && (bits & (1u8<<i))!=0 ==> lane as int*7 + i < capacity,
    ensures out.0 < capacity, out.1 < 7, out.0 == lane as int*7 + out.1,
{
    let (id,remaining)=reserve_mask(bits).unwrap();
    proof {
        selection(bits);
        assert(bits & (1u8<<id)!=0u8) by(bit_vector)
            requires remaining | (1u8<<id)==bits,id<7u8;
    }
    let position=route::restore(lane,id);
    let (owner,byte)=route::locate(position);
    assert(owner==lane && byte==id);
    (position,byte)
}

fn first_lease(capacity:usize,lane:usize)->(out:usize)
    requires lane as int * 7 < capacity,
    ensures out < capacity, lane as int*7<=out<lane as int*7+7,
{
    let mask=lane_mask(capacity-lane*7);
    let (position,_)=locate_lease(capacity,lane,mask);
    position
}
}
