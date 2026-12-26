include!("inline_event.rs");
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
// A pending monitor does not own the failed batch. Its registration
// remains independent of any earlier or later monitor's cancellation.
fn enroll_monitor<W>(head:&mut Head<Option<W>>,q:&mut Tail<Option<W>>,next:&mut u128)
    ->(ticket:u128)
    requires btree_map_wf(old(q)),fifo(*old(head),old(q)@),
        fresh(members(*old(head),old(q)@),*old(next)),*old(next)<u128::MAX,
    ensures btree_map_wf(final(q)),fifo(*final(head),final(q)@),
        ticket==*old(next),*final(next)==ticket+1,
        fresh(members(*final(head),final(q)@),*final(next)),
        members(*final(head),final(q)@)==members(*old(head),old(q)@).insert(ticket,None),
        members(*final(head),final(q)@).dom().filter(|j:u128|j<ticket)==members(*old(head),old(q)@).dom(),
{
    let key=subscribe_event(head,q,next,None);
    assert(members(*head,q@).dom().filter(|j:u128|j<key) =~= members(*old(head),old(q)@).dom());
    key
}

fn independent_drop<W>(head:&mut Head<W>,q:&mut Tail<W>,other:u128,target:u128)
    ->(removed:Option<W>)
    requires btree_map_wf(old(q)),fifo(*old(head),old(q)@),other!=target,
    ensures btree_map_wf(final(q)),fifo(*final(head),final(q)@),
        members(*final(head),final(q)@)==members(*old(head),old(q)@).remove(other),
        members(*old(head),old(q)@).contains_key(target) ==> {
            &&& members(*final(head),final(q)@).contains_key(target)
            &&& members(*final(head),final(q)@)[target]==members(*old(head),old(q)@)[target]
        },
        members(*final(head),final(q)@).dom().filter(|j:u128|j<target)
            ==members(*old(head),old(q)@).dom().filter(|j:u128|j<target).remove(other),
        removed.is_some() ==> removed.unwrap()==members(*old(head),old(q)@)[other],
        removed.is_some()==members(*old(head),old(q)@).contains_key(other),
{
    let result=cancel_event(head,q,other);
    assert(members(*head,q@).dom().filter(|j:u128|j<target)
        =~= members(*old(head),old(q)@).dom().filter(|j:u128|j<target).remove(other));
    result
}

// A zero before enrollment or recheck avoids waiting. A terminal detach
// after recheck either precedes the poll or owns its waker. A second
// waiter cancels before or after detach. Reclaim both observers once.
fn retirement_wait<T>(cut:u8,late:bool,first:T,second:T)->(out:(T,T))
    requires cut<=3,
    ensures out==(first,second),
{
    let (discard,Tracked(p))=PPtr::new(first);
    let (waker,Tracked(r))=PPtr::new(second);
    let mut head=None;
    let mut q=BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut next=0u128;
    assert(fresh(members(head,q@),next));
    let mut other=enroll_monitor(&mut head,&mut q,&mut next);
    let update=refresh_event(&mut head,&mut q,&mut other,Some(discard));
    assert(update.is_ok());
    let mut ticket=enroll_monitor(&mut head,&mut q,&mut next);
    let mut prior=None;
    if !late {
        prior=independent_drop(&mut head,&mut q,other,ticket).unwrap();
    }
    let mut batch=(None,BTreeMap::<u128,Option<PPtr<T>>>::new());
    if cut==1 {batch=detach_event(&mut head,&mut q);}
    let observer=match pending_report(if cut<=1{0usize}else{1usize},ticket) {
        None=>{
            assert(cut<=1);
            let _=cancel_event(&mut head,&mut q,ticket);
            waker
        },
        Some(id)=>{
            assert(cut>1 && id==ticket);
            if cut==2 {batch=detach_event(&mut head,&mut q);}
            let result=refresh_event(&mut head,&mut q,&mut ticket,Some(waker));
            if cut==2 {
                assert(result.is_err());
                match result { Err(w)=>w.unwrap(),Ok(w)=>{assert(false);w.unwrap()} }
            }else{
                assert(result.is_ok());
                batch=detach_event(&mut head,&mut q);
                // The detached map owns the exact registered observer.
                let (mut h,mut t)=batch;
                let held=cancel_event(&mut h,&mut t,id).unwrap().unwrap();
                batch=(h,t);
                held
            }
        }
    };
    if late {
        let live=independent_drop(&mut head,&mut q,other,ticket);
        if cut==0 {
            prior=live.unwrap();
        } else {
            assert(live.is_none());
            let (mut h,mut t)=batch;
            prior=cancel_event(&mut h,&mut t,other).unwrap();
        }
    }
    (prior.unwrap().into_inner(Tracked(p)),observer.into_inner(Tracked(r)))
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
