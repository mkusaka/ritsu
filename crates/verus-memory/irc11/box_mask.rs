// A speculative index never grants a receipt before successful CAS.
include!("box_route.rs");
include!("../proofs/support/box_mask.rs");
include!("../src/commit.rs");
verus! {
fn won(mut bits:u8,Ghost(c):Ghost<Rmw<u8>>)->(id:u8)
    requires valid(c),c.order==reserve_order(),bits==c.previous,0<bits<128,
        c.next==choose_slot(bits).1,
    ensures id<7,removed(c,bit(id)),c.previous==c.next | (1u8<<id),
{
    proof {selection(bits);}
    let ghost next=choose_slot(bits).1;
    let observed:Result<u8,u8>=Ok(bits);
    let attempt=index_attempt!(reserve reserve_mask(bits),candidate,_remaining,observed);
    let index=refresh_word!(bits,attempt).unwrap().unwrap();
    assert(bits & (1u8<<index)!=0u8) by(bit_vector)
        requires bits==next | (1u8<<index),index<7;
    index
}

fn missed(mut bits:u8,winner:u8,Ghost(a):Ghost<retry::Attempt<u8>>)->(out:u8)
    requires retry::missed(a),a.order==inspect(),bits==a.expected,winner==a.actual,0<bits<128,
    ensures out==a.actual,a.post==a.points,out!=a.expected,
{
    let observed:Result<u8,u8>=Err(winner);
    let attempt=index_attempt!(reserve reserve_mask(bits),candidate,_remaining,observed);
    let answer=refresh_word!(bits,attempt);
    assert(answer.is_none());
    bits
}
}

verus! {
// A failed reservation can observe any previous write after sealing,
// including a stale returned-credit mask or the seal itself.
proof fn closed_value(m:Seq<Rmw<u8>>,i:int,j:int,t:nat,v:u8,msg:ThreadView)
    requires chain(m,i,j),m[i].next==m[i].previous | 128u8,m[i].order==recycle_order(),
        m[i].before.hist().is_max_timestamp(m[i].op.load_timestamp),m[i].op.load_timestamp<t,
        forall|k:int|i<k<=j ==> mask_write(#[trigger] m[k]),
        m[j].after.hist().get(t)==Some((v,msg)),
    ensures v>=128,
    decreases j-i,
{
    reveal(linked);
    let c=m[j];
    let time=c.op.load_timestamp+1;
    assert(c.after.hist().contains_timestamp(t));
    history_insert_contains_timestamp_cases(c.before.hist(),time,c.next,c.op.store_message_view,t);
    if t==time {
        sealed(m,i,j);
        assert(c.after.hist().get(time)==Some((c.next,c.op.store_message_view)));
    } else {
        assert(i<j);
        assert(m[j-1].after.hist().get(t)==Some((v,msg)));
        closed_value(m,i,j-1,t,v,msg);
    }
}

fn stop(bits:u8,winner:u8,Ghost(a):Ghost<retry::Attempt<u8>>,
    Ghost(m):Ghost<Seq<Rmw<u8>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)->(out:Option<(u8,u8)>)
    requires chain(m,i,j),m[i].next==m[i].previous | 128u8,m[i].order==recycle_order(),
        m[i].before.hist().is_max_timestamp(m[i].op.load_timestamp),
        forall|k:int|i<k<=j ==> mask_write(#[trigger] m[k]),
        retry::missed(a),a.order==inspect(),bits==a.expected,winner==a.actual,0<bits<128,
        a.points==m[j].after,m[i].op.load_timestamp<a.op.load_timestamp,
    ensures out.is_none(),a.post==a.points,
{
    let fresh=missed(bits,winner,Ghost(a));
    proof {closed_value(m,i,j,a.op.load_timestamp,winner,a.op.load_message_view);}
    reserve_mask(fresh)
}
}
