include!("listener.rs");
include!("../src/report_steps.rs");
macro_rules! checked_report {
    (fn pending_report<T>($n:ident:usize,$t:ident:T)->Option<T> $body:block) => {
        verus! {
            fn pending_report<T>($n:usize,$t:T)->(out:Option<T>)
                ensures out==if $n==0 {None} else {Some($t)},
            $body
        }
    };
}
report_steps!(checked_report);

verus! {
// Start with a nonterminal snapshot. The sole terminal write occurs
// before enrollment, before recheck, before poll, or after first poll.
// Delayed detachment of an already visible zero is harmless.
fn retirement_wait<W>(cut:u8,waker:W)->(out:W)
    requires cut<=3,
    ensures out==waker,
{
    let mut q=BTreeMap::<u128,Option<W>>::new();
    let mut next=0u128;
    assert(fresh(q@,next));
    let mut ticket=book(&mut q,&mut next,None);
    if cut==1 {let _=detach(&mut q);}
    match pending_report(if cut<=1{0usize}else{1usize},ticket) {
        None=>{
            assert(cut<=1);
            assert(fresh(q@,next));
            let _=cancel(&mut q,ticket,next);
            assert(q@ =~= Map::<u128,Option<W>>::empty());
            waker
        },
        Some(id)=>{
            assert(cut>1 && id==ticket);
            if cut==2 {let _=detach(&mut q);}
            let result=poll_listener(&mut q,&mut ticket,Some(waker));
            if cut==2 {
                assert(result.is_err());
                match result { Err(w)=>w.unwrap(),Ok(w)=>{assert(false);w.unwrap()} }
            }else{
                assert(result.is_ok());
                let mut batch=detach(&mut q);
                let (_,held)=extract(&mut batch).unwrap();
                held.unwrap()
            }
        }
    }
}
}

verus! {
spec fn remaining<T>(v:Seq<Option<T>>,end:nat)->nat
    recommends end<=v.len()
    decreases end,
{
    if end==0 {0} else {
        remaining(v,(end-1) as nat)+if v[end-1].is_some() {1nat} else {0nat}
    }
}
proof fn no_hidden<T>(v:Seq<Option<T>>,end:nat)
    requires end<=v.len(),
    ensures remaining(v,end)==0 <==> forall|j:int|0<=j<end ==> (#[trigger] v[j]).is_none(),
    decreases end,
{
    if end>0 {
        no_hidden(v,(end-1) as nat);
        assert(remaining(v,end)==0 ==> forall|j:int|0<=j<end ==> (#[trigger] v[j]).is_none());
    }
}
}
macro_rules! checked_count {
    (fn outstanding<T>($b:ident:&[Option<T>])->usize {
        let mut $i:ident=0usize;
        let mut $n:ident=0usize;
        while $j:ident < $v:ident.len() $body:block
        $ret:ident
    }) => {
        verus! {
            fn outstanding<T>($b:&[Option<T>])->(out:usize)
                ensures out==remaining($b@,$b@.len()),
                    out==0 <==> forall|k:int|0<=k<$b@.len() ==> (#[trigger] $b@[k]).is_none(),
            {
                let mut $i=0usize;
                let mut $n=0usize;
                while $j < $v.len()
                    invariant $n<=$i<=$b@.len(), $n==remaining($b@,$i as nat),
                    decreases $b.len()-$i,
                $body
                proof { no_hidden($b@,$b@.len()); }
                $ret
            }
        }
    };
}
count_steps!(checked_count);

macro_rules! checked_partition {
    (fn partition($b:ident:usize,$c:ident:usize,$p:ident:usize,$d:ident:usize)->Option<(usize,usize,usize)> $body:block) => {
        verus! {
            fn partition($b:usize,$c:usize,$p:usize,$d:usize)->(out:Option<(usize,usize,usize)>)
                ensures
                    out.is_some() <==> ($p==0 && $c<=$b && $d<=$c),
                    out.is_some() ==> {
                        let (tail,cq,drain)=out.unwrap();
                        &&& tail+cq+drain==$b
                        &&& cq+drain==$c
                        &&& drain==$d
                    },
            $body
        }
    };
}
partition_steps!(checked_partition);
