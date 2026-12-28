use vstd::prelude::*;
include!("../src/channel/pipe_steps.rs");

verus! {
spec fn at(cap:int,head:int,i:int)->int {
    if i>=cap-head {i-(cap-head)} else {head+i}
}
}

verus! {
// The old unread bytes never alias the appended contiguous prefix.
// Pointwise copy through the physical slice realizes FIFO concatenation.
fn append(cap:usize,head:usize,used:usize,src:&[u8],Ghost(before):Ghost<Seq<u8>>)
    requires before.len()==cap, head<cap,used<cap,src@.len()>0,
{
    let mut h=head;
    let mut u=used;
    let step=prefix(cap,&mut h,&mut u,true,false,src.len(),false);
    if let Step::Prefix(start,n)=step {
        let ghost after=before.take(start as int)+src@.take(n as int)+before.skip(start+n);
        assert(after.len()==cap);
        assert forall|i:int| 0<=i<u implies #[trigger] after[at(cap as int,h as int,i)]
            ==if i<used {before[at(cap as int,head as int,i)]} else {src@[i-used]} by {
            let j=at(cap as int,h as int,i);
            assert(0<=j<cap);
            if i<used {
                assert(j<start || j>=start+n);
            } else {
                assert(j==start+i-used);
            }
        }
    } else {
        assert(false);
    }
}

// Every consumed byte appears in source order and the unread suffix
// is preserved even when the physical head wraps to zero.
fn drain(cap:usize,head:usize,used:usize,request:usize,closed:bool)
    requires head<cap,0<used<=cap,request>0,
{
    let mut h=head;
    let mut u=used;
    let step=prefix(cap,&mut h,&mut u,false,closed,request,false);
    if let Step::Prefix(start,n)=step {
        assert forall|i:int| 0<=i<n implies #[trigger] at(cap as int,head as int,i)==start+i by {}
        assert forall|i:int| 0<=i<u implies #[trigger] at(cap as int,h as int,i)
            ==at(cap as int,head as int,i+n) by {}
    } else {
        assert(false);
    }
}
}
fn main(){}
