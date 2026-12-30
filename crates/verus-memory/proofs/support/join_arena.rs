// The queue and arena steps are projected. Member is a model over verus-async Slot,
// not a projection of the moving task handle or its wake and cancellation rights.

// A serialized child and its actual Arena identity. The receipt stays
// live across a pending probe. The queue owns at most one copy of the key.
verus! {
fn next_poll(queue:&mut VecDeque<Key>,waiter:&mut Option<u8>,registered:&mut bool,waker:u8)
    ->(out:(Option<Key>,Option<u8>))
    ensures *final(registered)==out.0.is_none(),
        if old(queue)@.len()==0 {
            &&& out==(None::<Key>,*old(waiter))
            &&& *final(waiter)==Some(waker) && final(queue)@==old(queue)@
        } else {
            &&& out==(Some(old(queue)@[0]),Some(waker))
            &&& *final(waiter)==*old(waiter)
            &&& final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int)
        },
{
    NATIVE_NEXT_POLL
}

fn withdraw_parent(registered:bool,waiter:&mut Option<u8>)->(out:Option<u8>)
    ensures if registered {out==*old(waiter) && final(waiter).is_none()}
        else {out.is_none() && *final(waiter)==*old(waiter)},
{
    NATIVE_NEXT_DROP
    None
}

fn push_key(queue:&mut VecDeque<Key>,observer:&mut Option<u8>,key:Key)->(out:Option<u8>)
    ensures final(queue)@==old(queue)@.push(key),final(observer).is_none(),out==*old(observer),
{
    NATIVE_READY_PUSH
    None
}

type Member<H,T>=(Option<H>,Slot<T,Key>);

spec fn peers<H,T>(a:&Arena<Member<H,T>>,b:&Arena<Member<H,T>>,changed:usize)->bool {
    &&& a.id==b.id && a.slots.len()<=b.slots.len()
    &&& forall|i:int| 0<=i<a.slots.len() && i!=changed ==> #[trigger] b.slots@[i]==a.slots@[i]
}

#[verifier::spinoff_prover]
fn submit<H,T,E>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,
    waiter:&mut Option<u8>,submission:Result<H,E>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Result<(Key,Option<u8>),E>)
    requires consistent(old(tasks),chain,active),
        submission.is_ok() && old(tasks).free.is_none() ==> old(tasks).slots.len()<usize::MAX,
    ensures queue_ok(old(tasks),old(queue)@) ==> queue_ok(final(tasks),final(queue)@),
        match submission {
        Err(error)=>out==Err(error) && *final(tasks)==*old(tasks) &&
            final(queue)@==old(queue)@ && *final(waiter)==*old(waiter),
        Ok(owner)=>match out {
            Err(_)=>false,
            Ok((key,notified))=>{
            &&& peers(old(tasks),final(tasks),key.index)
            &&& final(tasks).slots.len()<=old(tasks).slots.len()+1
            &&& old(tasks).free.is_none() ==> key.generation==0
            &&& old(tasks).free.is_some() ==> old(tasks).free==Some(key.index)
            &&& notified==*old(waiter) && final(waiter).is_none()
            &&& final(queue)@==old(queue)@.push(key)
            &&& key.arena==old(tasks).id && final(tasks).id==old(tasks).id
            &&& super::valid_key(final(tasks),key) && !active.contains(key.index)
            &&& final(tasks).slots@[key.index as int].value==Some((Some(owner),Slot::<T,Key>::Waiting(None)))
            &&& consistent(final(tasks),tail(chain),active.insert(key.index))
            &&& final(tasks).len==old(tasks).len+1
            &&& forall|i:usize,g:u64| #[trigger] expired(old(tasks).slots@,chain,i,g) ==>
                expired(final(tasks).slots@,tail(chain),i,g)
            },
        },
    },
{
    NATIVE_ADMIT_BODY
}


#[verifier::spinoff_prover]
fn poll_member<H,T>(task:&mut Member<H,T>,key:Key)->(out:Option<(H,T)>)
    requires old(task).0.is_some(),
        match old(task).1 {Slot::Waiting(v)=>v.is_none(),Slot::Finished(_)=>true,_=>false},
    ensures match old(task).1 {
        Slot::Waiting(_)=>out.is_none() && final(task).0==old(task).0 &&
            final(task).1==Slot::<T,Key>::Waiting(Some(key)),
        Slot::Finished(value)=>out==Some((old(task).0.unwrap(),value)) &&
            final(task).0.is_none() && final(task).1==Slot::<T,Key>::Taken,
        Slot::Taken=>false,
    },
{
    let Some(_handle)=task.0.as_ref() else {
            assert(false); return None;
        };
        let ghost mut guarded=true; let pair=&mut task.1;
        let observer = match &*pair {Slot::Waiting(_)=>Some(key),_=>None};
        let (previous, unused) = observe(pair, observer);
        proof {guarded=false;}
        assert(!guarded); let handle=release_receipt(&mut task.0,&previous);
        assert(unused.is_none());
        match previous {
            Slot::Waiting(_) => None,
            Slot::Finished(value) => Some((handle.unwrap(),value)),
            Slot::Taken => {assert(false);None},
        }
}

#[verifier::spinoff_prover]
fn complete<H,T>(tasks:&mut Arena<Member<H,T>>,owner:H,value:T,early:bool,cancel_first:bool,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,H,T,Ghost<Seq<usize>>))
    requires consistent(old(tasks),chain,active),
        old(tasks).free.is_none() ==> old(tasks).slots.len()<usize::MAX,
    ensures out.1==owner,out.2==value,out.0.arena==old(tasks).id,
        consistent(final(tasks),out.3@,active),final(tasks).len==old(tasks).len,
        final(tasks).id==old(tasks).id,
        expired(final(tasks).slots@,out.3@,out.0.index,out.0.generation),
        out.0.generation<u64::MAX ==> final(tasks).free==Some(out.0.index),
        forall|i:usize,g:u64| #[trigger] expired(old(tasks).slots@,chain,i,g) ==>
            expired(final(tasks).slots@,out.3@,i,g),
{
    let mut queue=VecDeque::<Key>::new();
    let mut waiter=None::<u8>;
    let (key,woken)=submit(tasks,&mut queue,&mut waiter,Ok::<H,()>(owner),
        Ghost(chain),Ghost(active)).unwrap();
    assert(woken.is_none());
    let ghost original=tasks.slots@;
    let ghost live=active.insert(key.index);
    let ghost free=tail(chain);
    let first=take_ready(&mut queue).unwrap();
    assert(first==key && queue@.len()==0);
    let task=tasks.get_mut(first).unwrap();
    let (held,answer)=if early {
        let observer=finish(&mut task.1,value);
        assert(observer==Ok::<Option<Key>,T>(None));
        poll_member(task,first).unwrap()
    } else {
        let wait=poll_member(task,first);
        assert(wait.is_none() && task.0==Some(owner));
        // End the first mutable task borrow before the parent waits.
        let mut registered=false;
        let (miss,_)=next_poll(&mut queue,&mut waiter,&mut registered,1u8);
        assert(miss.is_none() && waiter==Some(1u8));
        if cancel_first {
            let displaced=withdraw_parent(registered,&mut waiter);
            assert(displaced==Some(1u8));
        }
        let target=tasks.get_mut(key).unwrap();
        let callback=match finish(&mut target.1,value) {
            Ok(Some(callback))=>callback,
            _=>{assert(false);key},
        };
        assert(callback==key);
        let notified=push_key(&mut queue,&mut waiter,callback);
        if cancel_first {
            assert(notified.is_none());
        } else {
            assert(notified==Some(1u8));
            let displaced=withdraw_parent(registered,&mut waiter);
            assert(displaced.is_none());
        }
        let again=take_ready(&mut queue).unwrap();
        assert(again==key);
        let resumed=tasks.get_mut(again).unwrap();
        poll_member(resumed,again).unwrap()
    };
    assert(queue@.len()==0 && waiter.is_none());
    proof {value_frame(original,tasks.slots@,tasks.free,free,live,key.index);}
    let empty=tasks.remove_live(key,Ghost(free),Ghost(live)).unwrap();
    assert(empty.0.is_none() && empty.1==Slot::<T,Key>::Taken);
    let old_lookup=tasks.get(key);
    assert(old_lookup.is_none());
    let ghost after=recycle(free,key.index,key.generation);
    proof {
        assert(live.remove(key.index) =~= active);
        assert(consistent(tasks,after,active));
        if key.generation<u64::MAX {assert(after.len()>0 && after[0]==key.index);}
        assert forall|i:usize,g:u64| #[trigger] expired(old(tasks).slots@,chain,i,g) implies
            expired(tasks.slots@,after,i,g) by {
            assert(expired(original,free,i,g));
        }
    }
    (key,held,answer,Ghost(after))
}
}

verus! {
// Reuse the slot when its generation permits it. Old abort lookups
// (both shared and mutable) must leave the successor receipt intact.
#[verifier::spinoff_prover]
fn after_join<H,T>(tasks:&mut Arena<Member<H,T>>,first:H,next:H,value:T,
    early:bool,cancel_first:bool,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,H,T,Result<Key,H>,Ghost<Seq<usize>>))
    requires consistent(old(tasks),chain,active),
        old(tasks).free.is_none() ==> old(tasks).slots.len()<usize::MAX,
    ensures out.1==first,out.2==value,final(tasks).id==old(tasks).id,
        expired(final(tasks).slots@,out.4@,out.0.index,out.0.generation),
        match out.3 {
            Ok(key)=> {
                &&& key!=out.0 && super::valid_key(final(tasks),key)
                &&& final(tasks).slots@[key.index as int].value.unwrap().0==Some(next)
                &&& consistent(final(tasks),out.4@,active.insert(key.index))
                &&& final(tasks).len==old(tasks).len+1
                &&& out.0.generation<u64::MAX ==> key.index==out.0.index && key.generation>out.0.generation
            },
            Err(owner)=>owner==next && out.0.generation==u64::MAX &&
                final(tasks).free.is_none() && final(tasks).slots.len()==usize::MAX &&
                consistent(final(tasks),out.4@,active),
        },
{
    let (old_key,prior,answer,Ghost(after))=complete(tasks,first,value,early,cancel_first,
        Ghost(chain),Ghost(active));
    if tasks.free.is_none() && tasks.slots.len()==usize::MAX {
        return (old_key,prior,answer,Err(next),Ghost(after));
    }
    let current=tasks.insert_live((Some(next),Slot::Waiting(None)),Ghost(after),Ghost(active));
    let ghost rest=tail(after);
    let direct=tasks.get(old_key);
    assert(direct.is_none());
    let compact=tasks.get_mut(old_key);
    assert(compact.is_none());
    let fresh=tasks.get(current).unwrap();
    assert(fresh.0==Some(next));
    (old_key,prior,answer,Ok(current),Ghost(rest))
}
}

verus! {
// Each queued key owns a unique probe right. A registered child
// cannot have another probe until its observer is consumed.
spec fn probeable<H,T>(tasks:&Arena<Member<H,T>>,key:Key)->bool {
    let member=tasks.slots@[key.index as int].value.unwrap();
    &&& super::valid_key(tasks,key)
    &&& member.0.is_some()
    &&& match member.1 {
        Slot::Waiting(observer)=>observer.is_none(),
        Slot::Finished(_)=>true,
        Slot::Taken=>false,
    }
}

spec fn queue_ok<H,T>(tasks:&Arena<Member<H,T>>,keys:Seq<Key>)->bool {
    &&& forall|i:int,j:int| #![trigger keys[i],keys[j]] 0<=i<j<keys.len() ==>
        keys[i].index!=keys[j].index
    &&& forall|i:int| #![trigger keys[i]] 0<=i<keys.len() ==> probeable(tasks,keys[i])
}

proof fn preserve_others<H,T>(a:&Arena<Member<H,T>>,b:&Arena<Member<H,T>>,keys:Seq<Key>,index:usize)
    requires queue_ok(a,keys),a.id==b.id,a.slots.len()<=b.slots.len(),
        forall|i:int| #![trigger keys[i]] 0<=i<keys.len() ==> keys[i].index!=index,
        forall|i:int| 0<=i<a.slots.len() && i!=index ==> #[trigger] b.slots@[i]==a.slots@[i],
    ensures queue_ok(b,keys),
{
    assert forall|j:int| #![trigger keys[j]] 0<=j<keys.len() implies probeable(b,keys[j]) by {
        let k=keys[j];
        assert(probeable(a,k));
        assert(b.slots@[k.index as int]==a.slots@[k.index as int]);
    }
}

proof fn add_probe<H,T>(tasks:&Arena<Member<H,T>>,keys:Seq<Key>,key:Key)
    requires queue_ok(tasks,keys),probeable(tasks,key),
        forall|i:int| #![trigger keys[i]] 0<=i<keys.len() ==> keys[i].index!=key.index,
    ensures queue_ok(tasks,keys.push(key)),
{
    let next=keys.push(key);
    assert forall|j:int| #![trigger next[j]] 0<=j<next.len() implies probeable(tasks,next[j]) by {
        if j<keys.len() {assert(next[j]==keys[j]);} else {assert(next[j]==key);}
    }
    assert forall|i:int,j:int| #![trigger next[i],next[j]]
        0<=i<j<next.len() implies next[i].index!=next[j].index by {
        assert(next[i]==keys[i]);
        if j<keys.len() {assert(next[j]==keys[j]);} else {assert(next[j]==key);}
    }
}

proof fn unique_front<H,T>(tasks:&Arena<Member<H,T>>,keys:Seq<Key>)
    requires queue_ok(tasks,keys),keys.len()>0,
    ensures probeable(tasks,keys[0]),
        queue_ok(tasks,keys.subrange(1,keys.len() as int)),
        forall|i:int| #![trigger keys[i]] 0<i<keys.len() ==> keys[i].index!=keys[0].index,
{
    let rest=keys.subrange(1,keys.len() as int);
    assert forall|i:int| #![trigger rest[i]] 0<=i<rest.len() implies probeable(tasks,rest[i]) by {
        assert(rest[i]==keys[i+1]);
    }
    assert forall|i:int,j:int| #![trigger rest[i],rest[j]]
        0<=i<j<rest.len() implies rest[i].index!=rest[j].index by {
        assert(rest[i]==keys[i+1] && rest[j]==keys[j+1]);
    }
}

#[verifier::spinoff_prover]
fn consume_front<H,T>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,recheck:bool,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,Option<(H,T)>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        old(queue)@.len()>0,
    ensures out.0==old(queue)@[0],peers(old(tasks),final(tasks),out.0.index),
        final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int),
        queue_ok(final(tasks),final(queue)@),
        match out.1 {
            None=>{
                &&& old(tasks).slots@[out.0.index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None)
                &&& consistent(final(tasks),chain,active)
                &&& super::valid_key(final(tasks),out.0)
                &&& final(tasks).slots@[out.0.index as int].value.unwrap().1==Slot::<T,Key>::Waiting(Some(out.0))
                &&& final(tasks).slots@[out.0.index as int].value.unwrap().0==
                    old(tasks).slots@[out.0.index as int].value.unwrap().0
            },
            Some((owner,result))=>{
                let after=recycle(chain,out.0.index,out.0.generation);
                &&& consistent(final(tasks),after,active.remove(out.0.index))
                &&& expired(final(tasks).slots@,after,out.0.index,out.0.generation)
                &&& old(tasks).slots@[out.0.index as int].value==Some((Some(owner),Slot::<T,Key>::Finished(result)))
            },
        },
{
    proof {unique_front(tasks,queue@);}
    NATIVE_JOIN_PROBE
    proof {preserve_others(old(tasks),tasks,queue@,key.index);}
    (key,None)
}
}

verus! {
// The child may already own a queued probe. Only a pending member
// with a stored observer is permitted to append another one.
#[verifier::spinoff_prover]
fn worker_complete<H,T,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),T>>,queue:&mut VecDeque<Key>,
    waiter:&mut Option<u8>,key:Key,value:T,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Option<B>,Option<u8>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        super::valid_key(old(tasks),key),
        old(tasks).slots@[key.index as int].value.unwrap().0.is_some(),
        match old(tasks).slots@[key.index as int].value.unwrap().1 {
            Slot::Waiting(observer)=>if old(queue)@.contains(key) {
                observer.is_none()
            } else {observer==Some(key)},
            _=>false,
        },
    ensures consistent(final(tasks),chain,active),queue_ok(final(tasks),final(queue)@),
        super::valid_key(final(tasks),key),final(queue)@.contains(key),
        peers(old(tasks),final(tasks),key.index),
        final(tasks).slots@[key.index as int].value.unwrap().1==Slot::<T,Key>::Finished(value),
        final(tasks).slots@[key.index as int].value.unwrap().0==
            Some((old(tasks).slots@[key.index as int].value.unwrap().0.unwrap().0,None)),
        out.0==match old(tasks).slots@[key.index as int].value.unwrap().0.unwrap().1 {
            Some(w)=>w,None=>None,
        },
        if old(queue)@.contains(key) {
            final(queue)@==old(queue)@ && *final(waiter)==*old(waiter) && out.1.is_none()
        } else {
            final(queue)@==old(queue)@.push(key) && final(waiter).is_none() && out.1==*old(waiter)
        },
{
    let task=tasks.get_mut(key).unwrap();
    let owner=task.0.as_mut().unwrap();
    let (retired,notification)=settle_worker(&mut owner.1,&mut task.1,value);
    proof {
        assert(active.contains(key.index));
        value_frame(old(tasks).slots@,tasks.slots@,tasks.free,chain,active,key.index);
        assert(probeable(tasks,key));
        assert forall|i:int| #![trigger old(queue)@[i]] 0<=i<old(queue)@.len() implies
            probeable(tasks,old(queue)@[i]) by {
            let other=old(queue)@[i];
            assert(probeable(old(tasks),other));
            if other.index==key.index {
                assert(other==key);
            } else {
                assert(tasks.slots@[other.index as int]==old(tasks).slots@[other.index as int]);
            }
        }
        assert(queue_ok(tasks,old(queue)@));
    }
    let wake=match notification {
        Ok(Some(callback)) => {

            assert(callback==key && !old(queue)@.contains(key));
            proof {
                assert forall|i:int| #![trigger old(queue)@[i]] 0<=i<old(queue)@.len()
                    implies old(queue)@[i].index!=key.index by {
                    let other=old(queue)@[i];
                    assert(probeable(old(tasks),other));
                    if other.index==key.index {assert(other==key);assert(false);}
                }
                add_probe(tasks,old(queue)@,key);
            }
            let notified=push_key(queue,waiter,callback);
            assert(queue@.len()==old(queue)@.len()+1);
            assert(queue@[queue@.len()-1]==key);
            notified

        }
        Ok(None) => None,
        Err(_)=>{assert(false);None},
    };
    (retired,wake)
}
}

verus! {
// Obtain both queue entries from accepted children. The first poll
// installs a callback and leaves the other child's probe in place.
#[verifier::spinoff_prover]
fn enroll_pair<H,T>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,
    first:H,second:H)->(out:(Key,Key))
    requires consistent(old(tasks),Seq::empty(),Set::empty()),
        old(tasks).slots.len()==0,old(queue)@.len()==0,
    ensures ({
        let (left,right)=out;
        &&& left.index!=right.index && left.generation==0
        &&& consistent(final(tasks),Seq::empty(),Set::empty().insert(left.index).insert(right.index))
        &&& queue_ok(final(tasks),final(queue)@) && final(queue)@==seq![right]
        &&& super::valid_key(final(tasks),left) && super::valid_key(final(tasks),right)
        &&& final(tasks).slots@[left.index as int].value==
            Some((Some(first),Slot::<T,Key>::Waiting(Some(left))))
        &&& final(tasks).slots@[right.index as int].value==
            Some((Some(second),Slot::<T,Key>::Waiting(None)))
    }),
{
    let ghost empty=Seq::<usize>::empty();
    let ghost no_live=Set::<usize>::empty();
    assert(tail(empty) =~= empty);
    let mut waiter=None::<u8>;
    assert(queue_ok(tasks,queue@));
    let (left,_)=submit(tasks,queue,&mut waiter,Ok::<H,()>(first),
        Ghost(empty),Ghost(no_live)).unwrap();
    let ghost one=no_live.insert(left.index);
    let ghost held=tasks.slots@[left.index as int];
    let (right,_)=submit(tasks,queue,&mut waiter,Ok::<H,()>(second),
        Ghost(empty),Ghost(one)).unwrap();
    assert(tasks.slots@[left.index as int]==held);
    assert(queue@ =~= seq![left,right]);
    let ghost queued=tasks.slots@[right.index as int];
    let (key,pending)=consume_front(tasks,queue,false,Ghost(empty),Ghost(one.insert(right.index)));
    assert(key==left && pending.is_none());
    assert(tasks.slots@[right.index as int]==queued);
    assert(queue@ =~= seq![right]);
    (left,right)
}
}

verus! {
// The worker reports cancellation for the registered child. A peer
// succeeds while its original ready key is still in the deque.
#[verifier::spinoff_prover]
fn cancel_pair<H,T,E,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),Result<T,E>>>,queue:&mut VecDeque<Key>,
    first:H,second:H,cancel:E,value:T,registered:Option<B>,other:Option<B>)->(out:(Key,Key))
    requires consistent(old(tasks),Seq::empty(),Set::empty()),
        old(tasks).slots.len()==0,old(queue)@.len()==0,
    ensures ({
        let (left,right)=out;
        &&& left.index!=right.index && left.generation==0
        &&& consistent(final(tasks),Seq::empty(),Set::empty().insert(left.index).insert(right.index))
        &&& queue_ok(final(tasks),final(queue)@) && final(queue)@==seq![right,left]
        &&& super::valid_key(final(tasks),left) && super::valid_key(final(tasks),right)
        &&& final(tasks).slots@[left.index as int].value==
            Some((Some((first,None)),Slot::<Result<T,E>,Key>::Finished(Err(cancel))))
        &&& final(tasks).slots@[right.index as int].value==
            Some((Some((second,None)),Slot::<Result<T,E>,Key>::Finished(Ok(value))))
    }),
{
    let (left,right)=enroll_pair(tasks,queue,(first,Some(registered)),(second,Some(other)));
    let ghost empty=Seq::<usize>::empty();
    let ghost live=Set::<usize>::empty().insert(left.index).insert(right.index);
    let mut waiter=None::<u8>;
    let target=tasks.get(left).unwrap();
    assert(target.0==Some((first,Some(registered))));
    assert(target.1==Slot::<Result<T,E>,Key>::Waiting(Some(left)));
    assert(!queue@.contains(left));
    let ghost peer=tasks.slots@[right.index as int];
    let ghost old_pending=tasks.slots@;
    let child=tasks.get_mut(left).unwrap();
    let wake=request_worker(&mut child.0.as_mut().unwrap().1);
    assert(wake==registered);
    proof {
        value_frame(old_pending,tasks.slots@,tasks.free,empty,live,left.index);
        assert(tasks.slots@[right.index as int]==peer);
        assert(probeable(tasks,right));
        assert(queue_ok(tasks,queue@));
    }
    let (old_signal,notice)=worker_complete(tasks,queue,&mut waiter,left,Err(cancel),Ghost(empty),Ghost(live));
    assert(old_signal.is_none() && notice.is_none());
    assert(tasks.slots@[right.index as int]==peer);
    assert(queue@ =~= seq![right,left]);
    assert(queue@[0]==right && queue@.contains(right));
    let ghost cancelled=tasks.slots@[left.index as int];
    let (retired,duplicate)=worker_complete(tasks,queue,&mut waiter,right,Ok(value),Ghost(empty),Ghost(live));
    assert(retired==other && duplicate.is_none());
    assert(tasks.slots@[left.index as int]==cancelled);
    (left,right)
}
}

verus! {
// Execute both projected join iterations. Neither key may still name
// an abort target after both owners have been returned.
#[verifier::spinoff_prover]
fn drain_pair<H,T,E,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),Result<T,E>>>,queue:&mut VecDeque<Key>,
    first:H,second:H,cancel:E,value:T,registered:Option<B>,other:Option<B>)
    ->(out:((Key,H,Result<T,E>),(Key,H,Result<T,E>),Ghost<Seq<usize>>))
    requires consistent(old(tasks),Seq::empty(),Set::empty()),
        old(tasks).slots.len()==0,old(queue)@.len()==0,
    ensures out.0.0.index!=out.1.0.index,out.1.0.generation==0,
        final(tasks).free==Some(out.1.0.index),
        expired(final(tasks).slots@,out.2@,out.1.0.index,out.1.0.generation),
        out.0.1==second,out.0.2==Ok(value),out.1.1==first,out.1.2==Err(cancel),
        !super::valid_key(final(tasks),out.0.0),!super::valid_key(final(tasks),out.1.0),
        consistent(final(tasks),out.2@,Set::empty()),final(tasks).len==0,
        final(queue)@.len()==0,
{
    let (left,right)=cancel_pair(tasks,queue,first,second,cancel,value,registered,other);
    let ghost empty=Seq::<usize>::empty();
    let ghost live=Set::<usize>::empty().insert(left.index).insert(right.index);
    let ghost cancelled=tasks.slots@[left.index as int];
    let (a,ready)=consume_front(tasks,queue,false,Ghost(empty),Ghost(live));
    assert(a==right && ready.is_some());
    let ((peer,unused),success)=ready.unwrap();
    assert(unused.is_none());
    assert(success==Ok(value));
    assert(tasks.slots@[left.index as int]==cancelled);
    assert(queue@ =~= seq![left]);
    let ghost rest=live.remove(right.index);
    let ghost free=recycle(empty,right.index,right.generation);
    let (b,error)=consume_front(tasks,queue,false,Ghost(free),Ghost(rest));
    assert(b==left && error.is_some());
    let ((held,disarmed),failure)=error.unwrap();
    assert(disarmed.is_none());
    assert(failure==Err(cancel));
    let ghost after=recycle(free,left.index,left.generation);
    proof {
        assert(rest.remove(left.index) =~= Set::<usize>::empty());
        assert(consistent(tasks,after,Set::empty()));
        assert(after.len()>0 && after[0]==left.index);
        assert(!super::valid_key(tasks,right));
        assert(!super::valid_key(tasks,left));
    }
    let stale=tasks.get(right);
    assert(stale.is_none());
    let retired=tasks.get(left);
    assert(retired.is_none());
    ((a,peer,success),(b,held,failure),Ghost(after))
}
}

verus! {
fn request_worker<B>(worker:&mut Option<Option<B>>)->(out:Option<B>)
    ensures final(worker).is_none(),
        out==match *old(worker) {Some(w)=>w,None=>None},
{
    let waiter = disarm(worker); assert(worker.is_none());
        if let Some(waker) = waiter {
            return Some(waker);
        }
    None
}

fn settle_worker<B,T>(worker:&mut Option<Option<B>>,result:&mut Slot<T,Key>,value:T)
    ->(out:(Option<B>,Result<Option<Key>,T>))
    ensures final(worker).is_none(),
        out.0==match *old(worker) {Some(w)=>w,None=>None},
        finished(*old(result),value,*final(result),out.1),
{
    let ghost mut paired=true;

    let (retired, outcome) = resolve_pair(worker, result, value);
    proof {paired=false;}

    assert(!paired);
    (retired,outcome)
}
}

use physical_control::{Control,retire_observer};

verus! {
// Pass actual SC ownership witnesses through admission, observation,
// cancellation and both removals. The finalizers consume these exact
// receipts, so the peer cannot be substituted for the selected child.
#[verifier::spinoff_prover]
fn reclaim_pair<T,E>(
    tasks:&mut Arena<Member<(Control,Option<Option<u64>>),Result<T,E>>>,
    queue:&mut VecDeque<Key>,first:u64,second:u64,cancel:E,value:T,
    direct:usize,compact:usize,upgraded:bool,
)->(out:(u64,u64,Ghost<Seq<usize>>))
    requires consistent(old(tasks),Seq::empty(),Set::empty()),
        old(tasks).slots.len()==0,old(queue)@.len()==0,
        first!=second,direct<usize::MAX,compact<usize::MAX,
        direct>0 || compact>0,
    ensures out.0==second,out.1==first,
        consistent(final(tasks),out.2@,Set::empty()),
        final(queue)@.len()==0 && final(tasks).len==0,
{
    let target=Control::allocate(first,direct);
    let peer=Control::allocate(second,0);
    let ((_,completed,success),(_,cancelled,error),Ghost(free))=
        drain_pair(tasks,queue,target,peer,cancel,value,Some(first),Some(second));
    assert(success==Ok(value) && error==Err(cancel));
    let peer_name=completed.identity(Ghost(second),0);
    let target_name=cancelled.identity(Ghost(first),direct);
    assert(peer_name!=target_name);
    let done=retire_observer(completed,peer_name,0,0,false);
    let retired=retire_observer(cancelled,target_name,direct,compact,upgraded);
    (done,retired,Ghost(free))
}
}

verus! {
// Keep an unfinished abort call and one direct weak right on the retired
// child while the same Arena index is assigned to a new receipt.
#[verifier::spinoff_prover]
fn reused_abort<T,E>(
    tasks:&mut Arena<Member<(Control,Option<Option<u64>>),Result<T,E>>>,
    queue:&mut VecDeque<Key>,first:u64,second:u64,third:u64,
    cancel:E,value:T,next:T,
)->(out:(Key,Key,Result<T,E>,Ghost<Seq<usize>>))
    requires consistent(old(tasks),Seq::empty(),Set::empty()),
        old(tasks).slots.len()==0,old(queue)@.len()==0,
        first!=second,first!=third,second!=third,
    ensures out.0.index==out.1.index,out.0.generation<out.1.generation,out.2==Ok(next),
        consistent(final(tasks),out.3@,Set::empty()),
        final(queue)@.len()==0 && final(tasks).len==0,
{
    let target=Control::allocate(first,1);
    let peer=Control::allocate(second,0);
    let ((_,completed,_),(stale,cancelled,_),Ghost(free))=
        drain_pair(tasks,queue,target,peer,cancel,value,Some(first),Some(second));
    let done=retire_observer(completed,second,0,0,false);
    let retained=physical_control::Tail::drain(cancelled,Ghost(first));
    let fresh=Control::allocate(third,0);
    let mut waiter=None::<u8>;
    let ghost empty=Set::<usize>::empty();
    assert(queue_ok(tasks,queue@));
    let (key,_)=submit(tasks,queue,&mut waiter,Ok::<_,()>((fresh,Some(Some(third)))),
        Ghost(free),Ghost(empty)).unwrap();
    let ghost rest=tail(free);
    let ghost live=empty.insert(key.index);
    assert(stale.index==key.index && stale.generation<key.generation);
    let missed=tasks.get(stale);
    assert(missed.is_none());
    let (identity,old_callback)=physical_control::request_after_reuse(retained,Ghost(first));
    assert(identity==first && old_callback.is_none());
    let member=tasks.get(key).unwrap();
    assert(member.0.unwrap().1==Some(Some(third)));
    assert(queue@ =~= seq![key]);
    assert(queue@.contains(key)) by {
        assert(queue@.len()==1 && queue@[0]==key);
        assert(exists|i:int| 0<=i<queue@.len() && #[trigger] queue@[i]==key);
    }
    let (worker,notify)=worker_complete(tasks,queue,&mut waiter,key,Ok(next),
        Ghost(rest),Ghost(live));
    assert(worker==Some(third) && notify.is_none());
    let (last,joined)=consume_front(tasks,queue,false,Ghost(rest),Ghost(live));
    assert(last==key && joined.is_some());
    let ((control,_),answer)=joined.unwrap();
    let released=retire_observer(control,third,0,0,false);
    assert(released==third && done==second);
    let ghost after=recycle(rest,key.index,key.generation);
    proof {assert(live.remove(key.index) =~= empty);}
    (stale,key,answer,Ghost(after))
}
}

use vstd::cell::pcell::{PCell,PointsTo};

verus! {
type Signal<B>=Option<Option<B>>;
type SharedMember<B,T>=Member<PCell<Signal<B>>,T>;

// The exclusive permission is held for one serialized request. It
// authorizes only the worker field, never the observed result.
fn abort_member<B,T>(member:&SharedMember<B,T>,
    Tracked(permission):Tracked<&mut PointsTo<Signal<B>>>)->(out:Option<B>)
    requires member.0.is_some(),old(permission).id()==member.0.unwrap().id(),
    ensures final(permission).id()==old(permission).id(),final(permission).value().is_none(),
        out==match *old(permission).value() {Some(signal)=>signal,None=>None},
{
    if let Some(handle) = member.0.as_ref() {

            let mut field=handle.replace(Tracked(permission),None);
            assert(permission.value().is_none());
            let result=request_worker(&mut field);
            assert(field.is_none());
            return result;

        }
    None
}
}

verus! {
type Signals<B>=Map<int,PointsTo<Signal<B>>>;

spec fn supports_member<B,T>(perms:Signals<B>,i:int,member:SharedMember<B,T>)->bool {
    &&& perms.dom().contains(i)
    &&& member.0.is_some() && perms[i].id()==member.0.unwrap().id()
}

spec fn delivered<B>(initial:Signals<B>,current:Signals<B>,wakes:Seq<Option<B>>,i:int)->bool {
    &&& current.dom().contains(i)
    &&& current[i].id()==initial[i].id() && current[i].value().is_none()
    &&& wakes[i]==match *initial[i].value() {Some(signal)=>signal,None=>None}
}

#[verifier::spinoff_prover]
fn abort_snapshot<B,T>(members:Vec<&SharedMember<B,T>>,
    Tracked(perms):Tracked<&mut Signals<B>>)->(out:Vec<Option<B>>)
    requires forall|i:int| #![trigger members@[i]] 0<=i<members.len() ==>
        supports_member(*old(perms),i,*members@[i]),
    ensures out.len()==members.len(),final(perms).dom()==old(perms).dom(),
        forall|i:int| 0<=i<out.len() ==>
            #[trigger] delivered(*old(perms),*final(perms),out@,i),
        forall|i:int| old(perms).dom().contains(i) && !(0<=i<out.len()) ==>
            #[trigger] final(perms)[i]==old(perms)[i],
{
    let mut wakes=Vec::new();
    let mut i=0usize;
    while i<members.len()
        invariant i<=members.len(),wakes.len()==i,perms.dom()==old(perms).dom(),
            forall|k:int| #![trigger members@[k]] 0<=k<members.len() ==>
                supports_member(*old(perms),k,*members@[k]),
            forall|k:int| 0<=k<i ==> #[trigger] delivered(*old(perms),*perms,wakes@,k),
            forall|k:int| old(perms).dom().contains(k) && !(0<=k<i) ==>
                #[trigger] perms[k]==old(perms)[k],
        decreases members.len()-i,
    {
        let ghost before=*perms;
        let ghost prior=wakes@;
        let task=members[i];
        assert(supports_member(*old(perms),i as int,*task));
        assert(perms[i as int]==old(perms)[i as int]);
        let tracked mut permission=perms.tracked_remove(i as int);
        let signal=abort_member(task,Tracked(&mut permission));
        proof {perms.tracked_insert(i as int,permission);}
        wakes.push(signal);
        assert(perms.dom() =~= old(perms).dom());
        assert(delivered(*old(perms),*perms,wakes@,i as int));
        assert forall|k:int| 0<=k<i+1 implies
            #[trigger] delivered(*old(perms),*perms,wakes@,k) by {
            if k<i {
                assert(delivered(*old(perms),before,prior,k));
                assert(perms[k]==before[k] && wakes@[k]==prior[k]);
            }
        }
        assert forall|k:int| old(perms).dom().contains(k) && !(0<=k<i+1) implies
            #[trigger] perms[k]==old(perms)[k] by {
            assert(before[k]==old(perms)[k]);
        }
        i+=1;
    }
    wakes
}
}

verus! {
proof fn occupied_rank<T>(slots:Seq<super::Cell<T>>,n:int,k:int)->(j:int)
    requires 0<=n<=slots.len(),0<=k<super::occupied_before(slots,n),
    ensures 0<=j<n,slots[j].value.is_some(),super::occupied_before(slots,j)==k,
    decreases n,
{
    if n==0 {assert(false);0}
    else if k<super::occupied_before(slots,n-1) {
        occupied_rank(slots,n-1,k)
    } else {n-1}
}

#[verifier::spinoff_prover]
fn abort_all<B,T>(tasks:&Arena<SharedMember<B,T>>,
    Ghost(free):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>,
    Tracked(perms):Tracked<&mut Signals<B>>)->(out:Vec<Option<B>>)
    requires consistent(tasks,free,live),
        forall|j:int| 0<=j<tasks.slots.len() && (#[trigger] tasks.slots@[j]).value.is_some() ==>
            supports_member(*old(perms),super::occupied_before(tasks.slots@,j) as int,
                tasks.slots@[j].value.unwrap()),
    ensures out.len()==tasks.len,final(perms).dom()==old(perms).dom(),
        forall|j:int| 0<=j<tasks.slots.len() && (#[trigger] tasks.slots@[j]).value.is_some() ==>
            super::occupied_before(tasks.slots@,j)<out.len() &&
            delivered(*old(perms),*final(perms),out@,super::occupied_before(tasks.slots@,j) as int),
        forall|i:int| old(perms).dom().contains(i) && !(0<=i<out.len()) ==>
            #[trigger] final(perms)[i]==old(perms)[i],
{
    let members=tasks.collect_values();
    proof {
        super::count_live(tasks.slots@,tasks.slots.len() as int,live);
        assert(members.len()==tasks.len);
        assert forall|i:int| #![trigger members@[i]] 0<=i<members.len() implies
            supports_member(*perms,i,*members@[i]) by {
            let j=occupied_rank(tasks.slots@,tasks.slots.len() as int,i);
            assert(Some(*members@[i])==tasks.slots@[j].value);
        }
    }
    let signals=abort_snapshot(members,Tracked(perms));
    assert forall|j:int| 0<=j<tasks.slots.len() && (#[trigger] tasks.slots@[j]).value.is_some()
        implies super::occupied_before(tasks.slots@,j)<signals.len() &&
            delivered(*old(perms),*perms,signals@,super::occupied_before(tasks.slots@,j) as int) by {
        let k=super::occupied_before(tasks.slots@,j) as int;
        assert(0<=k<signals.len());
        assert(delivered(*old(perms),*perms,signals@,k));
    }
    signals
}
}

verus! {
// A second bulk request without intervening re-arming must not return
// a worker signal twice, even when the result remains unobserved.
#[verifier::spinoff_prover]
fn abort_twice<B,T>(tasks:&Arena<SharedMember<B,T>>,
    Ghost(free):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>,
    Tracked(perms):Tracked<&mut Signals<B>>)->(out:(Vec<Option<B>>,Vec<Option<B>>))
    requires consistent(tasks,free,live),
        forall|j:int| 0<=j<tasks.slots.len() && (#[trigger] tasks.slots@[j]).value.is_some() ==>
            supports_member(*old(perms),super::occupied_before(tasks.slots@,j) as int,
                tasks.slots@[j].value.unwrap()),
    ensures out.0.len()==tasks.len,out.1.len()==tasks.len,
        forall|i:int| 0<=i<tasks.len ==> (#[trigger] out.1@[i]).is_none() &&
            delivered(*old(perms),*final(perms),out.0@,i),
{
    let first=abort_all(tasks,Ghost(free),Ghost(live),Tracked(&mut *perms));
    let ghost once=*perms;
    proof {
        super::count_live(tasks.slots@,tasks.slots.len() as int,live);
        assert forall|j:int| 0<=j<tasks.slots.len() && (#[trigger] tasks.slots@[j]).value.is_some() implies
            supports_member(once,super::occupied_before(tasks.slots@,j) as int,
                tasks.slots@[j].value.unwrap()) by {
            let i=super::occupied_before(tasks.slots@,j) as int;
            assert(delivered(*old(perms),once,first@,i));
        }
    }
    let second=abort_all(tasks,Ghost(free),Ghost(live),Tracked(&mut *perms));
    assert forall|i:int| 0<=i<tasks.len implies (#[trigger] second@[i]).is_none() &&
        delivered(*old(perms),*perms,first@,i) by {
        let j=occupied_rank(tasks.slots@,tasks.slots.len() as int,i);
        assert(tasks.slots@[j].value.is_some());
        assert(delivered(*old(perms),once,first@,i));
        assert(delivered(once,*perms,second@,i));
    }
    (first,second)
}
}

verus! {
// The shared Pair remains reachable through the worker's own right.
// The observer releases its receipt after handling both outputs.
fn take_withdrawal<H,B,T>(member:&mut Member<(H,Signal<B>),T>)
    ->(out:Option<(Option<B>,Slot<T,Key>)>)
    ensures match old(member).0 {
        None=>out.is_none() && *final(member)==*old(member),
        Some((owner,worker))=> {
            &&& final(member).0==Some((owner,None))
            &&& final(member).1==Slot::<T,Key>::Taken
            &&& out==Some((match worker {Some(w)=>w,None=>None},old(member).1))
        },
    },
{
    let captured={

            let Some(held)=member.0.as_mut() else {return None;};

        let worker=&mut held.1; let result=&mut member.1;
        Some(withdraw_pair(worker, result))
    };
    assert(member.1==Slot::<T,Key>::Taken);
    captured
}
}

verus! {
// The pending child's callback belongs to the worker only when
// settlement wins. Otherwise receipt withdrawal discards it.
#[verifier::spinoff_prover]
fn withdrawal_race<H,B,T>(member:&mut Member<(H,Signal<B>),T>,
    key:Key,value:T,worker_first:bool)
    ->(out:(Option<B>,Option<Key>,Result<Slot<T,Key>,T>))
    requires old(member).0.is_some(),old(member).1==Slot::<T,Key>::Waiting(Some(key)),
    ensures final(member).0==Some((old(member).0.unwrap().0,None)),
        final(member).1==Slot::<T,Key>::Taken,
        out.0==match old(member).0.unwrap().1 {Some(w)=>w,None=>None},
        if worker_first {
            out.1==Some(key) && out.2==Ok(Slot::<T,Key>::Finished(value))
        } else {
            out.1.is_none() && out.2==Err(value)
        },
{
    if worker_first {
        let held=member.0.as_mut().unwrap();
        let (signal,callback)=settle_worker(&mut held.1,&mut member.1,value);
        let (duplicate,abandoned)=take_withdrawal(member).unwrap();
        assert(duplicate.is_none());
        assert(abandoned==Slot::<T,Key>::Finished(value));
        let notify=match callback {
            Ok(observer)=>observer,
            Err(_)=>{assert(false);None},
        };
        (signal,notify,Ok(abandoned))
    } else {
        let (signal,abandoned)=take_withdrawal(member).unwrap();
        assert(abandoned==Slot::<T,Key>::Waiting(Some(key)));
        let held=member.0.as_mut().unwrap();
        let (duplicate,rejected)=settle_worker(&mut held.1,&mut member.1,value);
        assert(duplicate.is_none());
        assert(rejected==Err(value));
        match rejected {
            Err(payload)=>(signal,None,Err(payload)),
            Ok(unexpected)=>{assert(false);(signal,unexpected,Ok(abandoned))},
        }
    }
}
}

verus! {
// Destruct one pending and one still-queued child. When the worker
// already captured the callback it may enqueue into a retained Ready
// after both withdrawals, but the abandoned parent must stay gone.
#[verifier::spinoff_prover]
fn abandon_pair<H,T>(mut tasks:Arena<Member<(H,Signal<u64>),T>>,first:H,peer:H,
    value:T,worker_first:bool)->(out:(H,H,Result<Slot<T,Key>,T>,usize))
    requires consistent(&tasks,Seq::empty(),Set::empty()),tasks.slots.len()==0,
    ensures out.0==first,out.1==peer,
        if worker_first {
            out.2==Ok(Slot::<T,Key>::Finished(value)) && out.3==2
        } else {out.2==Err(value) && out.3==1},
{
    let mut queue=VecDeque::<Key>::new();
    let (left,right)=enroll_pair(&mut tasks,&mut queue,(first,Some(Some(1u64))),(peer,Some(Some(2u64))));
    let ghost before=tasks.slots@[right.index as int];
    let child=tasks.get_mut(left).unwrap();
    let (wake,callback,payload)=withdrawal_race(child,left,value,worker_first);
    assert(wake==Some(1u64));
    let (released,_)=child.0.take().unwrap();
    assert(tasks.slots@[right.index as int]==before);
    let other=tasks.get_mut(right).unwrap();
    let (notify,discarded)=take_withdrawal(other).unwrap();
    assert(notify==Some(2u64) && discarded==Slot::<T,Key>::Waiting(None));
    let (remaining,_)=other.0.take().unwrap();
    if let Some(key)=callback {
        let mut parent=None::<u8>;
        let late=push_key(&mut queue,&mut parent,key);
        assert(late.is_none());
        assert(queue@ =~= seq![right,left]);
    }
    (released,remaining,payload,queue.len())
}
}

// The cooperative checkpoint can yield before each probe. This client
// takes a finite prefix in which no worker changes a selected receipt.
verus! {
spec fn prefix_member<H,T>(initial:&Arena<Member<H,T>>,now:&Arena<Member<H,T>>,
    key:Key,armed:bool)->bool {
    let original=initial.slots@[key.index as int];
    let current=now.slots@[key.index as int];
    &&& super::valid_key(now,key)
    &&& if armed {
        current.value==Some((original.value.unwrap().0,Slot::<T,Key>::Waiting(Some(key))))
    } else {current==original}
}

#[verifier::spinoff_prover]
proof fn earlier_members<H,T>(initial:&Arena<Member<H,T>>,prior:&Arena<Member<H,T>>,
    now:&Arena<Member<H,T>>,keys:Seq<Key>,i:int)
    requires queue_ok(initial,keys),0<=i<keys.len(),peers(prior,now,keys[i].index),
        forall|j:int| 0<=j<keys.len() ==> prefix_member(initial,prior,#[trigger] keys[j],j<i),
    ensures forall|j:int| 0<=j<keys.len() && j!=i ==>
        prefix_member(initial,now,#[trigger] keys[j],j<i),
{
    assert forall|j:int| 0<=j<keys.len() && j!=i implies
        prefix_member(initial,now,#[trigger] keys[j],j<i) by {
        let k=keys[j];
        assert(prefix_member(initial,prior,k,j<i));
        assert(k.index!=keys[i].index);
        assert(now.slots@[k.index as int]==prior.slots@[k.index as int]);
    }
}

#[verifier::spinoff_prover]
fn first_finished<H,T>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,position:usize,
    recheck:bool,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,H,T))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        position<old(queue)@.len(),
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<position ==> old(tasks).slots@[old(queue)@[j].index as int]
            .value.unwrap().1==Slot::<T,Key>::Waiting(None),
        old(tasks).slots@[old(queue)@[position as int].index as int].value.unwrap().1 is Finished,
    ensures queue_ok(final(tasks),final(queue)@),out.0==old(queue)@[position as int],
        old(tasks).slots@[out.0.index as int].value==Some((Some(out.1),Slot::<T,Key>::Finished(out.2))),
        consistent(final(tasks),recycle(chain,out.0.index,out.0.generation),active.remove(out.0.index)),
        expired(final(tasks).slots@,recycle(chain,out.0.index,out.0.generation),out.0.index,out.0.generation),
        final(queue)@==old(queue)@.subrange(position as int+1,old(queue)@.len() as int),
        forall|j:int| 0<=j<old(queue)@.len() && j!=position ==>
            prefix_member(old(tasks),final(tasks),#[trigger] old(queue)@[j],j<position),
{
    let ghost keys=old(queue)@;
    assert forall|j:int| 0<=j<keys.len() implies
        prefix_member(old(tasks),tasks,#[trigger] keys[j],false) by {
        assert(probeable(tasks,keys[j]));
    }
    let mut i=0usize;
    loop
        invariant i<=position<keys.len(),keys==old(queue)@,
            queue_ok(old(tasks),keys),consistent(tasks,chain,active),queue_ok(tasks,queue@),
            queue@==keys.subrange(i as int,keys.len() as int),
            forall|j:int| 0<=j<keys.len() ==> prefix_member(old(tasks),tasks,#[trigger] keys[j],j<i),
            forall|j:int| #![trigger keys[j]] 0<=j<position ==> old(tasks).slots@[keys[j].index as int]
                .value.unwrap().1==Slot::<T,Key>::Waiting(None),
            old(tasks).slots@[keys[position as int].index as int].value.unwrap().1 is Finished,
        decreases position-i,
    {
        let ghost prior=*tasks;
        let ghost head=keys[i as int];
        assert(prefix_member(old(tasks),tasks,head,false));
        assert(queue@[0]==head);
        let (key,result)=consume_front(tasks,queue,recheck,Ghost(chain),Ghost(active));
        assert(key==head);
        proof {
            earlier_members(old(tasks),&prior,tasks,keys,i as int);
            assert(queue@ =~= keys.subrange(i as int+1,keys.len() as int));
        }
        let selected=i==position;
        if selected {
            assert(result.is_some());
            let (owner,value)=result.unwrap();
            return (key,owner,value);
        }
        assert(result.is_none());
        assert(prefix_member(old(tasks),tasks,key,true));
        assert forall|j:int| 0<=j<keys.len() implies
            prefix_member(old(tasks),tasks,#[trigger] keys[j],j<i+1) by {
            if j!=i {assert(prefix_member(old(tasks),tasks,keys[j],j<i));}
        }
        i+=1;
    }
}
}

verus! {
// The pending head is armed, then its worker publishes during the
// cooperative interval before the next ready probe.
#[verifier::spinoff_prover]
fn finish_between<H,T,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),T>>,queue:&mut VecDeque<Key>,
    value:T,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:Option<B>)
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),old(queue)@.len()>0,
        old(tasks).slots@[old(queue)@[0].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
    ensures consistent(final(tasks),chain,active),queue_ok(final(tasks),final(queue)@),
        final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int).push(old(queue)@[0]),({
            let key=old(queue)@[0];
            let owner=old(tasks).slots@[key.index as int].value.unwrap().0.unwrap();
            &&& peers(old(tasks),final(tasks),key.index)
            &&& super::valid_key(final(tasks),key)
            &&& final(tasks).slots@[key.index as int].value==Some((Some((owner.0,None)),Slot::<T,Key>::Finished(value)))
            &&& out==match owner.1 { Some(w)=>w,None=>None }
        }),
{
    let ghost keys=queue@;
    proof {unique_front(tasks,keys);}
    let (key,probe)=consume_front(tasks,queue,false,Ghost(chain),Ghost(active));
    assert(probe.is_none());
    let ghost armed=*tasks;
    assert(!queue@.contains(key)) by {
        if queue@.contains(key) {
            let j=queue@.index_of(key);
            assert(0<=j<queue@.len() && queue@[j]==key);
            assert(keys[j+1]==key);
            assert(keys[j+1].index!=keys[0].index);
        }
    }
    let mut parent=None::<u8>;
    let (signal,wake)=worker_complete(tasks,queue,&mut parent,key,value,Ghost(chain),Ghost(active));
    assert(wake.is_none());
    assert(queue@.last()==key);
    assert forall|i:int| 0<=i<old(tasks).slots.len() && i!=key.index implies
        #[trigger] tasks.slots@[i]==old(tasks).slots@[i] by {
        assert(armed.slots@[i]==old(tasks).slots@[i]);
        assert(tasks.slots@[i]==armed.slots@[i]);
    }
    signal
}
}

verus! {
#[verifier::spinoff_prover]
fn resume_after_finish<H,T,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),T>>,
    queue:&mut VecDeque<Key>,value:T,position:usize,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,(H,Option<Option<B>>),T,Option<B>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        0<position<old(queue)@.len(),
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<position ==>
            old(tasks).slots@[old(queue)@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
        old(tasks).slots@[old(queue)@[position as int].index as int].value.unwrap().1 is Finished,
    ensures out.0==old(queue)@[position as int],
        old(tasks).slots@[out.0.index as int].value==Some((Some(out.1),Slot::<T,Key>::Finished(out.2))),
        consistent(final(tasks),recycle(chain,out.0.index,out.0.generation),active.remove(out.0.index)),
        final(queue)@==old(queue)@.subrange(position as int+1,old(queue)@.len() as int).push(old(queue)@[0]),({
            let head=old(queue)@[0];
            let owner=old(tasks).slots@[head.index as int].value.unwrap().0.unwrap();
            &&& super::valid_key(final(tasks),head)
            &&& final(tasks).slots@[head.index as int].value==Some((Some((owner.0,None)),Slot::<T,Key>::Finished(value)))
            &&& out.3==match owner.1 {Some(w)=>w,None=>None}
        }),
{
    let ghost keys=queue@;
    let ghost head=keys[0];
    assert(old(tasks).slots@[keys[0].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None));
    let retired=finish_between(tasks,queue,value,Ghost(chain),Ghost(active));
    let ghost resumed=*tasks;
    let ghost ready=queue@;
    assert(ready[position as int-1]==keys[position as int]);
    assert forall|j:int| #![trigger ready[j]] 0<=j<position-1 implies
        tasks.slots@[ready[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None) by {
        assert(ready[j]==keys[j+1]);
        assert(probeable(old(tasks),keys[j+1]));
        assert(keys[j+1].index!=head.index);
        assert(tasks.slots@[ready[j].index as int]==old(tasks).slots@[keys[j+1].index as int]);
    }
    let ghost target=keys[position as int];
    assert(probeable(old(tasks),target));
    assert(target.index!=head.index);
    assert(tasks.slots@[target.index as int]==old(tasks).slots@[target.index as int]);
    let offset=position-1;
    assert(queue@[offset as int]==target);
    let (key,owner,result)=first_finished(tasks,queue,offset,false,Ghost(chain),Ghost(active));
    proof {
        let tail=ready.len()-1;
        assert(ready[tail]==head);
        assert(prefix_member(&resumed,tasks,ready[tail],false));
        assert(queue@ =~= keys.subrange(position as int+1,keys.len() as int).push(head));
    }
    (key,owner,result,retired)
}
}

verus! {
#[verifier::spinoff_prover]
fn refill_after_prefix<H,T,E>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,
    position:usize,submission:Result<H,E>,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,H,T,Result<Key,E>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        position<old(queue)@.len(),old(queue)@[position as int].generation<u64::MAX,
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<position ==>
            old(tasks).slots@[old(queue)@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
        old(tasks).slots@[old(queue)@[position as int].index as int].value.unwrap().1 is Finished,
    ensures queue_ok(final(tasks),final(queue)@),out.0==old(queue)@[position as int],
        old(tasks).slots@[out.0.index as int].value==Some((Some(out.1),Slot::<T,Key>::Finished(out.2))),
        !super::valid_key(final(tasks),out.0),({
            let suffix=old(queue)@.subrange(position as int+1,old(queue)@.len() as int);
            match submission {
                Err(error)=>out.3==Err(error) && final(queue)@==suffix &&
                    consistent(final(tasks),recycle(chain,out.0.index,out.0.generation),active.remove(out.0.index)),
                Ok(next)=>match out.3 {
                    Err(_)=>false,
                    Ok(fresh)=>{
                        &&& fresh.index==out.0.index && fresh.generation>out.0.generation
                        &&& super::valid_key(final(tasks),fresh)
                        &&& final(tasks).slots@[fresh.index as int].value.unwrap().0==Some(next)
                        &&& final(queue)@==suffix.push(fresh)
                        &&& consistent(final(tasks),chain,active)
                    },
                },
            }
        }),
{
    let (retired,owner,value)=first_finished(tasks,queue,position,false,Ghost(chain),Ghost(active));
    let ghost free=recycle(chain,retired.index,retired.generation);
    let ghost rest=active.remove(retired.index);
    assert(tasks.free==Some(retired.index));
    assert(probeable(old(tasks),retired));
    assert(active.contains(retired.index));
    let mut waiter=None::<u8>;
    let admitted=submit(tasks,queue,&mut waiter,submission,Ghost(free),Ghost(rest));
    let result=match admitted {
        Err(error)=>Err(error),
        Ok((fresh,notification))=>{
            assert(notification.is_none());
            assert(tail(free) =~= chain);
            assert(rest.insert(fresh.index) =~= active);
            assert(expired(tasks.slots@,tail(free),retired.index,retired.generation));
            assert(fresh.generation>retired.generation);
            let stale=tasks.get(retired);
            assert(stale.is_none());
            let compacted=tasks.get_mut(retired);
            assert(compacted.is_none());
            Ok(fresh)
        },
    };
    (retired,owner,value,result)
}
}

verus! {
#[verifier::spinoff_prover]
fn arm_prefix<H,T>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,limit:usize,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        limit<=old(queue)@.len(),
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<limit ==>
            old(tasks).slots@[old(queue)@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
    ensures consistent(final(tasks),chain,active),queue_ok(final(tasks),final(queue)@),
        final(queue)@==old(queue)@.subrange(limit as int,old(queue)@.len() as int),
        forall|j:int| 0<=j<old(queue)@.len() ==>
            prefix_member(old(tasks),final(tasks),#[trigger] old(queue)@[j],j<limit),
{
    let ghost keys=old(queue)@;
    assert forall|j:int| 0<=j<keys.len() implies
        prefix_member(old(tasks),tasks,#[trigger] keys[j],false) by {
        assert(probeable(tasks,keys[j]));
    }
    let mut i=0usize;
    while i<limit
        invariant i<=limit,limit<=keys.len(),keys==old(queue)@,
            queue_ok(old(tasks),keys),consistent(tasks,chain,active),queue_ok(tasks,queue@),
            queue@==keys.subrange(i as int,keys.len() as int),
            forall|j:int| 0<=j<keys.len() ==> prefix_member(old(tasks),tasks,#[trigger] keys[j],j<i),
            forall|j:int| #![trigger keys[j]] 0<=j<limit ==>
                old(tasks).slots@[keys[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
        decreases limit-i,
    {
        let ghost prior=*tasks;
        let ghost head=keys[i as int];
        assert(prefix_member(old(tasks),tasks,head,false));
        assert(queue@[0]==head);
        let (key,result)=consume_front(tasks,queue,false,Ghost(chain),Ghost(active));
        assert(key==head && result.is_none());
        proof {
            earlier_members(old(tasks),&prior,tasks,keys,i as int);
            assert(queue@ =~= keys.subrange(i as int+1,keys.len() as int));
        }
        assert(prefix_member(old(tasks),tasks,key,true));
        assert forall|j:int| 0<=j<keys.len() implies
            prefix_member(old(tasks),tasks,#[trigger] keys[j],j<i+1) by {
            if j!=i {assert(prefix_member(old(tasks),tasks,keys[j],j<i));}
        }
        i+=1;
    }
    assert(i==limit);
}
}

verus! {
#[verifier::spinoff_prover]
fn resume_exhausted<H,T,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),T>>,
    queue:&mut VecDeque<Key>,position:usize,target:Key,value:T,waker:u8,cancel_first:bool,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,H,T,Option<B>,Option<u8>,Option<u8>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        position<old(queue)@.len(),old(queue)@[position as int]==target,
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<old(queue)@.len() ==>
            old(tasks).slots@[old(queue)@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
    ensures out.0==old(queue)@[position as int],out.2==value,final(queue)@.len()==0,
        out.4==(if cancel_first {Some(waker)} else {None}),
        out.5==(if cancel_first {None} else {Some(waker)}),
        consistent(final(tasks),recycle(chain,out.0.index,out.0.generation),active.remove(out.0.index)),
        expired(final(tasks).slots@,recycle(chain,out.0.index,out.0.generation),out.0.index,out.0.generation),
        ({
            let owner=old(tasks).slots@[out.0.index as int].value.unwrap().0.unwrap();
            &&& owner.0==out.1
            &&& out.3==match owner.1 {Some(w)=>w,None=>None}
        }),
{
    let ghost keys=queue@;
    let count=queue.len();
    arm_prefix(tasks,queue,count,Ghost(chain),Ghost(active));
    assert(queue@.len()==0);
    assert(prefix_member(old(tasks),tasks,keys[position as int],true));
    assert(probeable(old(tasks),target));
    let mut waiter=None;
    let mut registered=false;
    let (available,replaced)=next_poll(queue,&mut waiter,&mut registered,waker);
    assert(available.is_none() && replaced.is_none() && registered);
    let mut discarded=None;
    if cancel_first {
        discarded=withdraw_parent(registered,&mut waiter);
    }
    assert(waiter.is_none()==cancel_first);
    let (retired,wake)=worker_complete(tasks,queue,&mut waiter,target,value,Ghost(chain),Ghost(active));
    assert(queue@.len()==1 && queue@[0]==target);
    if !cancel_first {
        discarded=withdraw_parent(registered,&mut waiter);
    }
    let (key,result)=consume_front(tasks,queue,false,Ghost(chain),Ghost(active));
    assert(result.is_some());
    let ((owner,signal),output)=result.unwrap();
    assert(signal.is_none());
    (key,owner,output,retired,discarded,wake)
}
}

verus! {
// Resolve membership from the scanned key sequence rather than supplying
// a separate flag that claims the observer has or has not been installed.
#[verifier::spinoff_prover]
proof fn pending_position<H,T>(initial:&Arena<Member<H,T>>,armed:&Arena<Member<H,T>>,
    keys:Seq<Key>,suffix:Seq<Key>,position:int,limit:int)
    requires queue_ok(initial,keys),0<=position<keys.len(),0<=limit<=keys.len(),
        suffix==keys.subrange(limit,keys.len() as int),
        forall|j:int| 0<=j<keys.len() ==> prefix_member(initial,armed,#[trigger] keys[j],j<limit),
        initial.slots@[keys[position].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
    ensures suffix.contains(keys[position])==(limit<=position),({
        let target=keys[position];
        let member=armed.slots@[target.index as int].value.unwrap();
        &&& super::valid_key(armed,target)
        &&& member.0==initial.slots@[target.index as int].value.unwrap().0
        &&& member.0.is_some()
        &&& member.1==Slot::<T,Key>::Waiting(if position<limit {Some(target)} else {None})
    }),
{
    assert(prefix_member(initial,armed,keys[position],position<limit));
    assert(probeable(initial,keys[position]));
    if position<limit {
        if suffix.contains(keys[position]) {
            let i=suffix.index_of(keys[position]);
            assert(0<=i<suffix.len() && suffix[i]==keys[position]);
            assert(keys[limit+i]==keys[position]);
            assert(keys[position].index!=keys[limit+i].index);
        }
    } else {
        assert(suffix[position-limit]==keys[position]);
    }
}

#[verifier::spinoff_prover]
fn finish_during_scan<H,T,B>(tasks:&mut Arena<Member<(H,Option<Option<B>>),T>>,
    queue:&mut VecDeque<Key>,position:usize,limit:usize,target:Key,value:T,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(H,T,Option<B>))
    requires consistent(old(tasks),chain,active),queue_ok(old(tasks),old(queue)@),
        position<old(queue)@.len(),old(queue)@[position as int]==target,limit<=old(queue)@.len(),
        forall|j:int| #![trigger old(queue)@[j]] 0<=j<old(queue)@.len() ==>
            old(tasks).slots@[old(queue)@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None),
    ensures out.1==value,queue_ok(final(tasks),final(queue)@),
        consistent(final(tasks),recycle(chain,target.index,target.generation),active.remove(target.index)),
        expired(final(tasks).slots@,recycle(chain,target.index,target.generation),target.index,target.generation),
        if position<limit {final(queue)@.len()==0} else {
            final(queue)@==old(queue)@.subrange(position as int+1,old(queue)@.len() as int)
        },({
            let owner=old(tasks).slots@[target.index as int].value.unwrap().0.unwrap();
            &&& owner.0==out.0
            &&& out.2==match owner.1 {Some(w)=>w,None=>None}
        }),
{
    let ghost keys=queue@;
    let count=queue.len();
    arm_prefix(tasks,queue,limit,Ghost(chain),Ghost(active));
    let ghost armed=*tasks;
    proof {pending_position(old(tasks),tasks,keys,queue@,position as int,limit as int);}
    let mut parent=None;
    let (signal,wake)=worker_complete(tasks,queue,&mut parent,target,value,Ghost(chain),Ghost(active));
    assert(wake.is_none());
    let offset=if position<limit {count-limit} else {position-limit};
    assert(offset<queue@.len() && queue@[offset as int]==target);
    assert forall|j:int| #![trigger queue@[j]] 0<=j<offset implies
        tasks.slots@[queue@[j].index as int].value.unwrap().1==Slot::<T,Key>::Waiting(None) by {
        let i=limit as int+j;
        assert(i<keys.len() && i!=position);
        assert(queue@[j]==keys[i]);
        assert(keys[i].index!=target.index);
        assert(probeable(old(tasks),keys[i]));
        assert(prefix_member(old(tasks),&armed,keys[i],false));
        assert(tasks.slots@[keys[i].index as int]==armed.slots@[keys[i].index as int]);
    }
    let (chosen,(owner,state),answer)=first_finished(tasks,queue,offset,false,Ghost(chain),Ghost(active));
    assert(chosen==target && state.is_none());
    if position>=limit {
        assert(queue@ =~= keys.subrange(position as int+1,keys.len() as int));
    }
    (owner,answer,signal)
}
}
