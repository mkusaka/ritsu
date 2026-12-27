include!("subscription.rs");
include!("../src/sync/group_steps.rs");
macro_rules! group_client {
    (fn leave_group($id:ident:&mut Option<u128>)->Option<u128> $leave:block
     fn arrives_last($q:ident:usize,$t:ident:usize,$r:ident:bool)->bool $last:block
     fn add_work($a:ident:&mut usize)->bool $add:block
     fn finish_work($f:ident:&mut usize)->bool $finish:block
     fn work_ready($m:ident:usize,$s:ident:bool)->bool $ready:block) => {
        verus! {
            fn leave_group($id:&mut Option<u128>)->(out:Option<u128>)
                ensures out==*old($id),final($id).is_none(),
            $leave
            fn arrives_last($q:usize,$t:usize,$r:bool)->(out:bool)
                requires $t>0,
                ensures out==(!$r && $q+1==$t),
            $last
            fn add_work($a:&mut usize)->(out:bool)
                ensures out==(*old($a)<usize::MAX),
                    *final($a)==*old($a)+(if out {1int} else {0int}),
            $add
            fn finish_work($f:&mut usize)->(out:bool)
                ensures out==(*old($f)==1),
                    *final($f)+(if *old($f)>0 {1int} else {0int})==*old($f),
            $finish
            fn work_ready($m:usize,$s:bool)->(out:bool)
                ensures out==($s || $m==0),
            $ready
        }
    }
}
group_steps!(group_client);

verus! {
// Each participant has one key. A last arrival is never inserted.
// Missing live keys belong to earlier completed rounds, even if the
// current queue is one arrival away from its own completion.
fn barrier<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    target:usize,observer:W)->(out:(bool,Option<BTreeMap<u128,W>>,Option<W>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),*old(next)<u128::MAX,
        old(q)@.dom().len()<target,
        old(ticket).is_some() ==> old(ticket).unwrap()<*old(next),
    ensures btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        final(q)@.dom().len()<target, out.0==final(ticket).is_none(),
        out.1.is_some()==(old(ticket).is_none() && old(q)@.dom().len()+1==target),
        if out.1.is_some() {
            final(q)@==Map::<u128,W>::empty() && out.1.unwrap()@==old(q)@
            && *final(next)==*old(next) && out.2==Some(observer)
        } else if old(ticket).is_some() {
            final(q)@.dom()==old(q)@.dom() && *final(next)==*old(next)
            && out.0==!old(q)@.contains_key(old(ticket).unwrap())
        } else {
            !out.0 && *final(ticket)==Some(*old(next)) && *final(next)==*old(next)+1
            && final(q)@==old(q)@.insert(*old(next),observer)
        },
{
    let registered=ticket.is_some();
    let count=q.len();
    assert(key_obeys_cmp_spec::<u128>());
    assert(count==q@.dom().len());
    if arrives_last(count,target,registered) {
        let batch=detach(q);
        assert(q@.dom() =~= Set::<u128>::empty());
        assert(fresh(q@,*next));
        (true,Some(batch),Some(observer))
    } else {
        let (ready,returned)=poll_retry(q,next,ticket,observer,registered);
        if !registered {
            assert(q@.dom() =~= old(q)@.dom().insert(*old(next)));
            assert(!old(q)@.contains_key(*old(next)));
        }
        (ready,None,returned)
    }
}

// Waiting tickets are all detached on the transition to zero, before
// another worker can be added. Only the first zero completes a given
// ticket, including when the next generation has already started.
fn complete<W>(q:&mut BTreeMap<u128,W>,remaining:&mut usize)
    -> (out:Option<BTreeMap<u128,W>>)
    requires btree_map_wf(old(q)), *old(remaining)==0 ==> old(q)@.is_empty(),
    ensures btree_map_wf(final(q)),*final(remaining)==0 ==> final(q)@.is_empty(),
        *final(remaining)+(if *old(remaining)>0 {1int}else{0int})==*old(remaining),
        out.is_some()==(*old(remaining)==1),
        if out.is_some() {out.unwrap()@==old(q)@ && final(q)@.is_empty()}
        else {final(q)@==old(q)@},
{
    if finish_work(remaining) { Some(detach(q)) } else { None }
}

fn wait_for_work<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, ticket:&mut Option<u128>,
    remaining:usize, observer:W)->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),*old(next)<u128::MAX,
        remaining==0 ==> old(q)@.is_empty(),
    ensures btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        out.0==final(ticket).is_none(),
        out.0==(remaining==0 || (old(ticket).is_some() && !old(q)@.contains_key(old(ticket).unwrap()))),
        out.0 ==> final(q)@==old(q)@ && out.1==Some(observer),
        !out.0 ==> final(q)@.contains_key(final(ticket).unwrap()),
{
    let recheck=work_ready(remaining,ticket.is_some());
    poll_retry(q,next,ticket,observer,recheck)
}
}

verus! {
// The local ticket can be disarmed before acquiring the queue lock.
// The queue observed then may already represent another generation.
fn withdraw_group<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>)->(out:Option<W>)
    requires btree_map_wf(old(q)),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),
        match *old(ticket) {
            None=>out.is_none() && final(q)@==old(q)@,
            Some(id)=>final(q)@==old(q)@.remove(id)
                && out==if old(q)@.contains_key(id){Some(old(q)@[id])}else{None},
        },
{
    if let Some(id)=leave_group(ticket) {
        withdraw(q,id)
    } else {
        None
    }
}

// The last participant or worker can publish before cancellation enters
// the lock. Even after a new enrollment, only one owner has the observer.
fn cancellation_race<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,id:u128,
    later:W,published:bool)->(out:(Option<W>,Option<BTreeMap<u128,W>>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),old(q)@.contains_key(id),
        id<*old(next),*old(next)<u128::MAX,
    ensures btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        *final(next)==*old(next)+1,
        if published {
            out.0.is_none() && out.1.is_some() && out.1.unwrap()@==old(q)@
            && final(q)@==Map::<u128,W>::empty().insert(*old(next),later)
        } else {
            out.0==Some(old(q)@[id]) && out.1.is_none()
            && final(q)@==old(q)@.remove(id).insert(*old(next),later)
        },
{
    let mut ticket=Some(id);
    let batch=if published {
        let detached=detach(q);
        assert(q@ =~= Map::<u128,W>::empty());
        assert(fresh(q@,*next));
        Some(detached)
    } else { None };
    book(q,next,later);
    let retired=withdraw_group(q,&mut ticket);
    if published {
        assert(q@ =~= Map::<u128,W>::empty().insert(*old(next),later));
    } else {
        assert(q@ =~= old(q)@.remove(id).insert(*old(next),later));
    }
    let again=withdraw_group(q,&mut ticket);
    assert(again.is_none());
    (retired,batch)
}
}
