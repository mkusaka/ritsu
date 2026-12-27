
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
    NATIVE_POLL_MEMBER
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
    let empty=tasks.remove(key,Ghost(free),Ghost(live)).unwrap();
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
    let current=tasks.insert((Some(next),Slot::Waiting(None)),Ghost(after),Ghost(active));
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
    ensures out.0==old(queue)@[0],
        final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int),
        queue_ok(final(tasks),final(queue)@),
        match out.1 {
            None=>{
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
fn worker_complete<H,T>(tasks:&mut Arena<Member<H,T>>,queue:&mut VecDeque<Key>,
    waiter:&mut Option<u8>,key:Key,value:T,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Option<u8>)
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
        final(tasks).slots@[key.index as int].value.unwrap().1==Slot::<T,Key>::Finished(value),
        final(tasks).slots@[key.index as int].value.unwrap().0==
            old(tasks).slots@[key.index as int].value.unwrap().0,
        if old(queue)@.contains(key) {
            final(queue)@==old(queue)@ && *final(waiter)==*old(waiter) && out.is_none()
        } else {
            final(queue)@==old(queue)@.push(key) && final(waiter).is_none() && out==*old(waiter)
        },
{
    let task=tasks.get_mut(key).unwrap();
    let notification=finish(&mut task.1,value);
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
    match notification {
        Ok(Some(callback))=>{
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
        },
        Ok(None)=>None,
        Err(_)=>{assert(false);None},
    }
}
}
