// Included inside the credit refinement so a grant and the buffer move
// form one indivisible projection at the inventory mutex boundary.
mod storage {
    include!("../../ritsu/proofs/recycle.rs");
    verus! {
        pub fn put(entries:&mut Vec<Vec<u8>>,mut bytes:Vec<u8>)
            requires old(entries).len()<usize::MAX,
            ensures final(entries)@.len()==old(entries)@.len()+1,
                final(entries)@.drop_last()==old(entries)@,
                final(entries)@.last().len()==bytes.len(),
                forall|j:int|0<=j<bytes.len() ==> #[trigger] final(entries)@.last()@[j]==0,
        {
            clear_bytes(bytes.as_mut_slice());
            recycle(entries,bytes);
            assert(entries@.drop_last() =~= old(entries)@);
        }
        pub fn take(entries:&mut Vec<Vec<u8>>)->(bytes:Vec<u8>)
            requires old(entries).len()>0,
            ensures final(entries)@==old(entries)@.drop_last(),bytes==old(entries)@.last(),
        {
            checkout(entries).unwrap()
        }
    }
}

verus! {
fn return_loan<W>(entries:&mut Vec<Vec<u8>>,bytes:Vec<u8>,q:&mut BTreeMap<u128,W>,
    free:&mut usize,next:u128,cap:usize,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,target:u128)
    ->(out:Option<(u128,W)>)
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),
        held>0,old(entries)@.len()+held==cap,live.contains(target),
    ensures balanced(final(q)@,live,next,*final(free),(held-1) as nat,cap),
        final(entries)@.len()+held==cap+1,
        final(entries)@.drop_last()==old(entries)@,
        final(entries)@.last().len()==bytes.len(),
        forall|j:int|0<=j<bytes.len() ==> #[trigger] final(entries)@.last()@[j]==0,
        old(q)@.contains_key(target) ==>
            service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    storage::put(entries,bytes);
    release(q,free,next,cap,Ghost(live),Ghost(held),target)
}

fn poll_loan<W>(entries:&mut Vec<Vec<u8>>,q:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,free:&mut usize,wake:W,Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>,cap:usize,target:u128)->(out:(Option<Vec<u8>>,Option<W>))
    requires btree_map_wf(old(q)),live.contains(target),
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(entries)@.len()+held==cap,*old(ticket)==Some(target),
    ensures out.0.is_some()==!old(q)@.contains_key(target),
        btree_map_wf(final(q)),*final(next)==*old(next),
        out.0.is_some() ==> final(ticket).is_none() && out.1==Some(wake) && final(q)@==old(q)@
            && balanced(final(q)@,live.remove(target),*final(next),*final(free),held+1,cap),
        out.0.is_some() ==> old(entries)@.len()>0 && out.0==Some(old(entries)@.last())
            && final(entries)@==old(entries)@.drop_last()
            && super::observe()(position(old(q)@.dom(),target),
                after_poll(final(q)@.dom(),target,*old(ticket),true)),
        out.0.is_none() ==> final(entries)@==old(entries)@,
        final(entries)@.len()+held+(if out.0.is_some(){1int}else{0int})==cap,
{
    let (ready,displaced)=attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap);
    proof {
        assert(live.contains(target));
        poll_step(old(q)@.dom(),q@.dom(),target,*old(ticket),*old(next),ready);
    }
    if ready {
        proof {
            vstd::set_lib::lemma_len_subset(q@.dom(),advance(live,*old(ticket),*ticket));
        }
        (Some(storage::take(entries)),displaced)
    } else {(None,displaced)}
}
}

verus! {
// A returned buffer goes to the second waiter when the first cancels
// after selection. Both notices and the unused poll observer are
// independent resources. No new ticket is needed, even at saturation.
fn redirect_loan<W>(entries:&mut Vec<Vec<u8>>,bytes:Vec<u8>,q:&mut BTreeMap<u128,W>,
    free:&mut usize,next:u128,cap:usize,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,wake:W)
    ->(out:((u128,W),(u128,W),Vec<u8>,W))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),
        held>0,old(entries)@.len()+held==cap,old(q)@.dom().len()>=2,
    ensures final(entries)@==old(entries)@,out.2.len()==bytes.len(),
        forall|i:int|0<=i<bytes.len() ==> #[trigger] out.2[i]==0,
        out.0.0<out.1.0,old(q)@.contains_pair(out.0.0,out.0.1),
        old(q)@.contains_pair(out.1.0,out.1.1),out.3==wake,
        final(q)@==old(q)@.remove(out.0.0).remove(out.1.0),*final(free)==0,
        balanced(final(q)@,live.remove(out.0.0).remove(out.1.0),next,*final(free),held,cap),
        forall|k:u128| #[trigger] final(q)@.contains_key(k) ==> out.1.0<k,
{
    storage::put(entries,bytes);
    let first=release_owned(q,free,next,cap,Ghost(live),Ghost(held)).unwrap();
    assert(q@.dom() =~= old(q)@.dom().remove(first.0));
    assert(q@.dom().len()>=1);
    let mut id=Some(first.0);
    let remaining=Ghost((held-1) as nat);
    let (retired,forward)=drop_credit(q,&mut id,free,next,cap,Ghost(live),remaining);
    assert(retired.is_none());
    let second=forward.unwrap();
    let mut selected=Some(second.0);
    let mut counter=next;
    let (buffer,unused)=poll_loan(entries,q,&mut counter,&mut selected,free,wake,
        Ghost(live.remove(first.0)),remaining,cap,second.0);
    (first,second,buffer.unwrap(),unused.unwrap())
}
}
