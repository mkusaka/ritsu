use vstd::prelude::*;
include!("../src/channel/pipe_steps.rs");

verus! {
spec fn at(cap:int,head:int,i:int)->int {
    if i>=cap-head {i-(cap-head)} else {head+i}
}
}
macro_rules! checked_pipe {
    ($kind:item fn prefix($c:ident:usize,$h:ident:&mut usize,$u:ident:&mut usize,$w:ident:bool,$z:ident:bool,$q:ident:usize,$e:ident:bool)->Step $body:block) => {
        verus! {
            $kind
            fn prefix($c:usize,$h:&mut usize,$u:&mut usize,$w:bool,$z:bool,$q:usize,$e:bool)->(step:Step)
                requires *old($h)<$c,*old($u)<=$c,
                ensures *final($h)<$c,*final($u)<=$c,
                    match step {
                        Step::Wait=>!$z && $q>0 && *old($u)==(if $w {$c} else {0usize})
                            && *old($u)==*final($u) && *old($h)==*final($h),
                        Step::Yield=>$e && ($q==0 || $z || *old($u)!=(if $w {$c} else {0usize}))
                            && *old($u)==*final($u) && *old($h)==*final($h),
                        Step::Closed=>!$e && $z && $q>0 && ($w || *old($u)==0)
                            && *old($u)==*final($u) && *old($h)==*final($h),
                        Step::Prefix(start,n)=> !$e && n<=$q && start+n<=$c && (n==0)==($q==0)
                            && (if $w {
                                *final($u)==*old($u)+n && *final($h)==*old($h)
                                && (n>0 ==> !$z && start==at($c as int,*old($h) as int,*old($u) as int))
                            } else {
                                *final($u)+n==*old($u)
                                && (n>0 ==> start==*old($h))
                                && *final($h)==at($c as int,*old($h) as int,n as int)
                            }),
                    },
            $body
        }
    }
}
pipe_steps!(checked_pipe);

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
