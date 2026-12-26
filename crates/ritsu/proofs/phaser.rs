use vstd::prelude::*;
include!("../src/sync/phaser_steps.rs");

macro_rules! checked {
    (fn enroll($e:ident:u64,$n:ident:&mut usize)->bool $register:block
     fn phase_step($p:ident:&mut u64,$m:ident:&mut usize,$a:ident:&mut usize,$s:ident:&mut Option<u64>,$l:ident:bool)->bool $step:block) => {
        verus! {
            fn enroll($e:u64,$n:&mut usize)->(ok:bool)
                ensures ok==($e<u64::MAX && *old($n)<usize::MAX),
                    *final($n)==*old($n)+if ok {1int} else {0int},
            $register

            fn phase_step($p:&mut u64,$m:&mut usize,$a:&mut usize,$s:&mut Option<u64>,$l:bool)->(advanced:bool)
                requires *old($a)<*old($m),
                    *old($s)==Some(*old($p)) ==> *old($a)>0,
                    *old($p)==u64::MAX ==> *old($a)==0 && *old($s)!=Some(u64::MAX),
                ensures
                    *final($p)==*old($p)+if advanced {1int} else {0int},
                    *final($m)==*old($m)-if $l {1int} else {0int},
                    *final($m)>0 ==> *final($a)<*final($m),
                    *final($m)==0 || *final($p)==u64::MAX ==> *final($a)==0,
                    *final($s)==(if $l {None} else if old($s).is_none() && *old($p)!=u64::MAX {
                        Some(*old($p))
                    } else {*old($s)}),
                    {
                        let count=if $l && *old($s)==Some(*old($p)) {*old($a)-1}
                            else if !$l && old($s).is_none() && *old($p)<u64::MAX {*old($a)+1}
                            else {*old($a) as int};
                        advanced==(*old($p)<u64::MAX && count==*final($m))
                            && *final($a)==if advanced {0int} else {count}
                    },
            $step
        }
    }
}
phaser_steps!(checked);

verus! {
// Relate mutable counters to unique registered identities, including a
// retry that has already arrived or carries a stale phase receipt.
fn refine(phase:u64,parties:usize,arrived:usize,seat:Option<u64>,leave:bool,
          Ghost(active):Ghost<Set<int>>,Ghost(done):Ghost<Set<int>>,Ghost(id):Ghost<int>)
    requires phase<u64::MAX,done.subset_of(active),
        active.contains(id),parties==active.len(),arrived==done.len(),arrived<parties,
        done.contains(id)==(seat==Some(phase)),
{
    let mut p=phase;
    let mut m=parties;
    let mut a=arrived;
    let mut s=seat;
    assert(done.contains(id) ==> done.len()>0);
    let advanced=phase_step(&mut p,&mut m,&mut a,&mut s,leave);
    let ghost members=if leave {active.remove(id)} else {active};
    let ghost joined=if leave {done.remove(id)} else if seat.is_none() {done.insert(id)} else {done};
    assert(m==members.len());
    assert(joined.subset_of(members));
    assert(advanced==(joined.len()==members.len()));
    if advanced {
        assert(a==0 && p==phase+1);
        assert(joined==members) by {
            if joined!=members {
                assert(exists|i:int|members.contains(i) && !joined.contains(i)) by {
                    if !(exists|i:int|members.contains(i) && !joined.contains(i)) {assert(members =~= joined);}
                }
                let other=choose|i:int|members.contains(i) && !joined.contains(i);
                assert(joined.subset_of(members.remove(other)));
                vstd::set_lib::lemma_len_subset(joined,members.remove(other));
            }
        }
    } else {
        assert(a==joined.len() && p==phase);
    }
}
}
fn main(){}
