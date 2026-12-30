// A lock with many readers or one writer, as sync/locks.rs composes it from its steps.
// One mutex serializes them, so each function below is one critical section.
include!("wait_queue.rs");
include!("specs/shares.rs");
#[path = "../src/sync/share_steps.rs"]
mod share_steps;
use share_steps::{admit, cancel_share, poll_share, return_share, try_share};
#[path = "../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::{restore, withdraw as take};
#[path = "../src/sync/guard_steps.rs"]
mod guard_steps;
use guard_steps::{restore_guard, view_slot};

verus! {
type Queue<W>=Map<u128,(bool,W)>;

// Calls that hold a share, by a name of their own, and whether each writes. A call that was
// served while it waited has its ticket as its name, and holds its share before it is polled.
struct Lock<W,V> {
    queue:BTreeMap<u128,(bool,W)>,
    next:u128,
    readers:usize,
    writer:bool,
    held:Ghost<Map<int,bool>>,
    // Names of calls that never waited are negative.
    fresh:Ghost<nat>,
    // The base handle of the value, and the readers with a handle of their own. A reader gets it
    // when it is polled, and gives it up before it returns its share. The type of the handle is
    // an Arc, whose count is trusted.
    value:Option<V>,
    cloned:Ghost<Set<int>>,
}

spec fn kind(held:Map<int,bool>,write:bool)->Set<int> {
    held.dom().filter(|id:int| held[id]==write)
}

impl<W,V> Lock<W,V> {
    // Holds inside of a critical section as well.
    spec fn exclusive(self)->bool {
        let held=self.held@;
        &&& btree_map_wf(&self.queue)
        &&& self.readers==kind(held,false).len()
        &&& kind(held,true).len()==if self.writer {1nat} else {0nat}
        &&& self.writer ==> self.readers==0
        &&& forall|i:u128| #[trigger] self.queue@.contains_key(i) ==> i<self.next && !held.contains_key(i as int)
        &&& forall|i:int| #[trigger] held.contains_key(i) ==> i<self.next && i>= -(self.fresh@ as int)
        &&& forall|i:int| #[trigger] self.cloned@.contains(i) ==> held.contains_key(i) && !held[i]
        // Only a writer takes the base handle out.
        &&& self.value.is_none() ==> self.writer
    }
    // And this whenever the mutex is free: nobody waits who could be served.
    spec fn valid(self)->bool {
        self.exclusive() && settled(self.queue@,self.readers,self.writer)
    }
}

// No reader beside a writer, and one writer at most.
proof fn writers_are_alone<W,V>(l:Lock<W,V>,a:int,b:int)
    requires l.exclusive(),l.held@.contains_key(a),l.held@.contains_key(b),l.held@[a],
    ensures a==b,
{
    let writers=kind(l.held@,true);
    assert(writers.contains(a));
    if l.held@[b] {
        if a!=b {
            assert(writers.contains(b));
            assert(writers.remove(a).contains(b));
            assert(writers.remove(a).len()>0);
        }
    } else {
        assert(kind(l.held@,false).contains(b));
        assert(kind(l.held@,false).len()>0);
    }
}

// The reason for this lock. While nobody writes, a read sleeps only behind a write that waits.
// So one that holds a share and is never polled keeps nothing from other readers.
proof fn a_read_waits_only_for_writes<W,V>(l:Lock<W,V>,id:u128)
    requires l.valid(),!l.writer,l.queue@.contains_key(id),!l.queue@[id].0,l.readers<usize::MAX,
    ensures exists|w:u128| #[trigger] l.queue@.contains_key(w) && w<id && l.queue@[w].0,
{
    let o=smallest(l.queue@,id);
    assert(oldest(l.queue@,o));
    assert(!room(l.queue@[o].0,l.readers,l.writer));
    assert(l.queue@[o].0 && o<id);
}

proof fn smallest<W>(q:Queue<W>,id:u128)->(o:u128)
    requires q.contains_key(id),
    ensures oldest(q,o),
    decreases id,
{
    if oldest(q,id) {id} else {
        let j=choose|j:u128| #[trigger] q.contains_key(j) && j<id;
        smallest(q,j)
    }
}

proof fn grant(held:Map<int,bool>,id:int,write:bool)
    requires !held.contains_key(id),
    ensures ({
        let after=held.insert(id,write);
        &&& kind(after,write).len()==kind(held,write).len()+1
        &&& kind(after,!write).len()==kind(held,!write).len()
    }),
{
    let after=held.insert(id,write);
    assert(kind(after,write) =~= kind(held,write).insert(id));
    assert(kind(after,!write) =~= kind(held,!write));
}

proof fn revoke(held:Map<int,bool>,id:int)
    requires held.contains_key(id),
    ensures ({
        let after=held.remove(id);
        &&& kind(held,held[id]).len()>0
        &&& kind(after,held[id]).len()+1==kind(held,held[id]).len()
        &&& kind(after,!held[id]).len()==kind(held,!held[id]).len()
    }),
{
    let after=held.remove(id);
    assert(kind(held,held[id]).contains(id));
    assert(kind(after,held[id]) =~= kind(held,held[id]).remove(id));
    assert(kind(after,!held[id]) =~= kind(held,!held[id]));
}

// How much has to happen before a waiting call is served. Each older one that waits first gets a
// share and then returns it.
spec fn older<W>(q:Queue<W>,id:u128)->Set<u128> {
    q.dom().filter(|i:u128| i<id)
}
spec fn rank<W,V>(l:Lock<W,V>,id:u128)->nat {
    2*older(l.queue@,id).len()+l.held@.dom().len()
}
spec fn no_further<W,V>(before:Lock<W,V>,after:Lock<W,V>,by:nat)->bool {
    forall|t:u128| #[trigger] after.queue@.contains_key(t) && before.queue@.contains_key(t)
        ==> rank(after,t)+by<=rank(before,t)
}

// Whoever waits has somebody to wait for. So the rank can fall as long as holders go on.
proof fn waiting_has_a_holder<W,V>(l:Lock<W,V>,id:u128)
    requires l.valid(),l.queue@.contains_key(id),
    ensures exists|h:int| #[trigger] l.held@.contains_key(h),
{
    let o=smallest(l.queue@,id);
    assert(!room(l.queue@[o].0,l.readers,l.writer));
    let some=kind(l.held@,l.writer);
    assert(some.len()>0);
    let h=some.choose();
    assert(some.contains(h));
    assert(l.held@.contains_key(h));
}

// Of all that wait, nobody passes an older one, and whoever got a share left the queue.
spec fn served<W,V>(before:Lock<W,V>,after:Lock<W,V>)->bool {
    &&& after.next==before.next && after.fresh==before.fresh
    &&& after.value==before.value && after.cloned==before.cloned
    &&& after.queue@.submap_of(before.queue@)
    &&& forall|i:u128,j:u128| #![trigger after.queue@.contains_key(i),before.queue@.contains_key(j)]
        after.queue@.contains_key(i) && before.queue@.contains_key(j) && i<=j ==> after.queue@.contains_key(j)
    &&& forall|i:int| #[trigger] after.held@.contains_key(i) <==> before.held@.contains_key(i)
        || (0<=i && before.queue@.contains_key(i as u128) && i<=u128::MAX && !after.queue@.contains_key(i as u128))
    &&& forall|i:int| #[trigger] before.held@.contains_key(i) ==> after.held@[i]==before.held@[i]
    &&& forall|i:u128| #[trigger] before.queue@.contains_key(i) && !after.queue@.contains_key(i)
        ==> after.held@[i as int]==before.queue@[i].0
}

// Equal wakers still occupy different positions, one per removed ticket.
spec fn batch<W>(q:Queue<W>,left:Queue<W>,keys:Seq<u128>,wake:Seq<W>)->bool {
    &&& keys.to_set()==q.dom().difference(left.dom())
    &&& keys.len()==wake.len()
    &&& forall|i:int| 0<=i<keys.len() ==> q.contains_key(#[trigger] keys[i]) && wake[i]==q[keys[i]].1
    &&& forall|i:int,j:int| 0<=i<j<keys.len() ==> keys[i]<keys[j]
    &&& forall|i:int,k:u128| 0<=i<keys.len() && #[trigger] left.contains_key(k) ==> #[trigger] keys[i]<k
}

// The loop at the end of a critical section. The observers are called after it.
fn settle<W,V>(l:&mut Lock<W,V>)->(woken:Vec<W>)
    requires old(l).exclusive(),
    ensures final(l).valid(),served(*old(l),*final(l)),no_further(*old(l),*final(l),0),
        final(l).next==old(l).next,final(l).fresh==old(l).fresh,
        exists|keys:Seq<u128>| batch(old(l).queue@,final(l).queue@,keys,woken@),
        woken@.len()==old(l).queue@.dom().len()-final(l).queue@.dom().len(),
{
    let mut woken=Vec::new();
    let ghost mut keys=Seq::<u128>::empty();
    assert(keys.to_set() =~= l.queue@.dom().difference(l.queue@.dom()));
    let ghost start=*l;
    loop
        invariant l.exclusive(),served(start,*l),no_further(start,*l,0),
            batch(start.queue@,l.queue@,keys,woken@),
            woken@.len()==start.queue@.dom().len()-l.queue@.dom().len(),
        ensures l.valid(),served(start,*l),no_further(start,*l,0),
            batch(start.queue@,l.queue@,keys,woken@),
            woken@.len()==start.queue@.dom().len()-l.queue@.dom().len(),
        decreases l.queue@.dom().len(),
    {
        let ghost before=*l;
        match admit(&mut l.queue,&mut l.readers,&mut l.writer) {
            None=>break,
            Some(observer)=>{
                proof {
                    let id=choose|id:u128| #[trigger] oldest(before.queue@,id);
                    assert(oldest(before.queue@,id));
                    assert(before.queue@.contains_key(id));
                    assert(before.queue@[id]==start.queue@[id]);
                    keys.lemma_push_to_set_commute(id);
                    assert(keys.push(id).to_set() =~= start.queue@.dom().difference(l.queue@.dom()));
                    assert forall|i:int,k:u128| 0<=i<keys.push(id).len() && #[trigger] l.queue@.contains_key(k)
                        implies #[trigger] keys.push(id)[i]<k by {
                        assert(before.queue@.contains_key(k) && id<k);
                        if i<keys.len() {assert(keys[i]<k);}
                    }
                    keys=keys.push(id);
                    grant(before.held@,id as int,before.queue@[id].0);
                    l.held@=before.held@.insert(id as int,before.queue@[id].0);
                    assert(l.held@.dom() =~= before.held@.dom().insert(id as int));
                    assert forall|t:u128| #[trigger] l.queue@.contains_key(t) implies rank(*l,t)<rank(before,t) by {
                        assert(older(before.queue@,t).contains(id));
                        assert(older(l.queue@,t) =~= older(before.queue@,t).remove(id));
                    }
                }
                woken.push(observer);
            }
        }
    }
    assert(batch(start.queue@,l.queue@,keys,woken@));
    woken
}
// What a pending call may still do. It waits, or it was served and has not been polled.
spec fn owns<W,V>(l:Lock<W,V>,ticket:Option<u128>,write:bool)->bool {
    match ticket {
        None=>true,
        Some(id)=>if l.queue@.contains_key(id) {l.queue@[id].0==write}
            else {l.held@.contains_key(id as int) && l.held@[id as int]==write && !l.cloned@.contains(id as int)},
    }
}

// One poll of read() or write(), or a call that does not wait.
fn poll<W,V>(l:&mut Lock<W,V>,ticket:&mut Option<u128>,write:bool,observer:W)
    ->(out:(bool,Option<W>,Ghost<int>))
    requires old(l).valid(),owns(*old(l),*old(ticket),write),old(ticket).is_none() ==> old(l).next<u128::MAX,
    ensures final(l).valid(),owns(*final(l),*final(ticket),write),no_further(*old(l),*final(l),0),
        out.0==final(ticket).is_none(),
        final(l).next>=old(l).next,final(l).fresh@>=old(l).fresh@,
        old(ticket).is_some() ==> out.2@==old(ticket).unwrap() as int,
        !out.0 ==> final(ticket).unwrap() as int==out.2@,
        old(ticket).is_none() ==> out.2@==if out.0 {-(old(l).fresh@ as int)-1} else {old(l).next as int},
        final(l).value==old(l).value,final(l).cloned==old(l).cloned,
        // With a share, there is a holder of that name.
        out.0 ==> final(l).held@.contains_key(out.2@) && final(l).held@[out.2@]==write
            && !final(l).cloned@.contains(out.2@),
        // A new call passes nobody, and one that waits changes nothing for the others.
        out.0 && old(ticket).is_none() ==> old(l).queue@.dom().len()==0,
        !out.0 ==> final(l).held@==old(l).held@,
        old(ticket).is_some() ==> final(l).queue@.dom()==old(l).queue@.dom(),
        old(ticket).is_some() ==> out.0==!old(l).queue@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> final(l).queue@.dom()
            ==if out.0 {old(l).queue@.dom()} else {old(l).queue@.dom().insert(old(l).next)},
        forall|t:u128| #[trigger] final(l).queue@.contains_key(t) && old(l).queue@.contains_key(t)
            ==> rank(*final(l),t)==rank(*old(l),t),
{
    let ghost before=*l;
    let ghost prior=*ticket;
    let out=poll_share(&mut l.queue,&mut l.next,ticket,&mut l.readers,&mut l.writer,write,observer);
    let ghost mut name=0int;
    proof {
        if let Some(id)=prior {
            name=id as int;
            assert(l.queue@.dom() =~= before.queue@.dom());
            assert forall|o:u128| #[trigger] oldest(l.queue@,o) implies !room(l.queue@[o].0,l.readers,l.writer) by {
                assert(oldest(before.queue@,o)) by {
                    assert forall|j:u128| #[trigger] before.queue@.contains_key(j) implies o<=j by {
                        assert(l.queue@.contains_key(j));
                    }
                }
            }
            assert forall|t:u128| #[trigger] l.queue@.contains_key(t) implies rank(*l,t)==rank(before,t) by {
                assert(older(l.queue@,t) =~= older(before.queue@,t));
            }
        } else if out.0 {
            l.fresh@=before.fresh@+1;
            name= -(l.fresh@ as int);
            assert(!before.held@.contains_key(name));
            grant(before.held@,name,write);
            l.held@=before.held@.insert(name,write);
        } else {
            name=before.next as int;
            assert forall|o:u128| #[trigger] oldest(l.queue@,o) implies !room(l.queue@[o].0,l.readers,l.writer) by {
                if before.queue@.contains_key(o) {
                    assert(oldest(before.queue@,o)) by {
                        assert forall|j:u128| #[trigger] before.queue@.contains_key(j) implies o<=j by {
                            assert(l.queue@.contains_key(j));
                        }
                    }
                } else {
                    assert(o==before.next);
                    assert forall|j:u128| !before.queue@.contains_key(j) by {
                        if before.queue@.contains_key(j) {assert(l.queue@.contains_key(j));}
                    }
                    assert(before.queue@ =~= Map::<u128,(bool,W)>::empty());
                }
            }
            assert forall|t:u128| #[trigger] l.queue@.contains_key(t) && before.queue@.contains_key(t)
                implies rank(*l,t)==rank(before,t) by {
                assert(older(l.queue@,t) =~= older(before.queue@,t));
            }
        }
    }
    (out.0,out.1,Ghost(name))
}

// Drop a guard. The handle of a reader is gone before, and the one of a writer is put back.
fn release<W,V>(l:&mut Lock<W,V>,write:bool,guard:&mut Option<V>,Ghost(name):Ghost<int>)->(woken:Vec<W>)
    requires old(l).valid(),old(l).held@.contains_key(name),old(l).held@[name]==write,
        !old(l).cloned@.contains(name),
        write ==> old(l).value.is_none() && old(guard).is_some(),
    ensures final(l).valid(),!final(l).held@.contains_key(name),no_further(*old(l),*final(l),1),
        final(l).next==old(l).next,final(l).fresh==old(l).fresh,
        final(l).value==if write {*old(guard)} else {old(l).value},
        final(l).queue@.submap_of(old(l).queue@),
        exists|keys:Seq<u128>| batch(old(l).queue@,final(l).queue@,keys,woken@),
        // The others keep what they have.
        forall|i:int| #[trigger] old(l).held@.contains_key(i) && i!=name ==> final(l).held@.contains_key(i)
            && final(l).held@[i]==old(l).held@[i],
{
    let ghost before=*l;
    proof {revoke(before.held@,name);}
    if write {restore_guard(&mut l.value,guard);}
    return_share(write,&mut l.readers,&mut l.writer);
    proof {
        l.held@=before.held@.remove(name);
        assert(l.held@.dom() =~= before.held@.dom().remove(name));
    }
    let ghost middle=*l;
    let woken=settle(l);
    proof {
        assert forall|t:u128| #[trigger] l.queue@.contains_key(t) && before.queue@.contains_key(t)
            implies rank(*l,t)+1<=rank(before,t) by {
            assert(rank(middle,t)+1==rank(before,t));
        }
    }
    woken
}

// Drop a pending call. It leaves the queue, which can let in those behind it, or it returns
// the share that it was given and never used.
// Callback plan in delivery order. observer-cuts.py checks that Access::drop
// drains the first component before retiring the second, outside the lock.
fn cancel<W,V>(l:&mut Lock<W,V>,ticket:&mut Option<u128>,write:bool)->(out:(Vec<W>,Option<W>))
    requires old(l).valid(),owns(*old(l),*old(ticket),write),old(ticket).is_some(),
        old(ticket).is_some() && !old(l).queue@.contains_key(old(ticket).unwrap()) && write
            ==> old(l).value.is_some(),
    ensures final(l).valid(),final(ticket).is_none(),no_further(*old(l),*final(l),0),
        final(l).next==old(l).next,final(l).fresh==old(l).fresh,
        final(l).value==old(l).value,final(l).queue@.dom().subset_of(old(l).queue@.dom()),
        ({
            let id=old(ticket).unwrap();
            &&& !final(l).queue@.contains_key(id) && !final(l).held@.contains_key(id as int)
            &&& out.1.is_some()==old(l).queue@.contains_key(id)
            &&& out.1.is_some() ==> out.1==Some(old(l).queue@[id].1)
            &&& out.0@.len()+final(l).queue@.dom().len()==old(l).queue@.remove(id).dom().len()
            &&& exists|keys:Seq<u128>| batch(old(l).queue@.remove(id),final(l).queue@,keys,out.0@)
            &&& forall|i:int| #[trigger] old(l).held@.contains_key(i) && i!=id ==> final(l).held@.contains_key(i)
        }),
{
    let ghost before=*l;
    let ghost id=ticket.unwrap();
    proof {if !before.queue@.contains_key(id) {revoke(before.held@,id as int);}}
    let observer=cancel_share(&mut l.queue,ticket,&mut l.readers,&mut l.writer,write);
    proof {
        if !before.queue@.contains_key(id) {
            l.held@=before.held@.remove(id as int);
            assert(l.held@.dom() =~= before.held@.dom().remove(id as int));
        }
    }
    let ghost middle=*l;
    let woken=settle(l);
    proof {
        assert forall|t:u128| #[trigger] l.queue@.contains_key(t) && before.queue@.contains_key(t)
            implies rank(*l,t)<=rank(before,t) by {
            assert(middle.queue@.contains_key(t));
            assert(older(middle.queue@,t).subset_of(older(before.queue@,t)));
            vstd::set_lib::lemma_len_subset(older(middle.queue@,t),older(before.queue@,t));
        }
    }
    proof {
        assert(middle.queue@ =~= before.queue@.remove(id));
    }
    (woken,observer)
}

// A reader with a share clones the handle, still under the mutex.
fn enter_reader<W,V:Clone>(l:&mut Lock<W,V>,Ghost(name):Ghost<int>)->(guard:Option<V>)
    requires old(l).valid(),old(l).held@.contains_key(name),!old(l).held@[name],
    ensures final(l).valid(),guard.is_some(),final(l).cloned@==old(l).cloned@.insert(name),
        final(l).held==old(l).held,final(l).queue==old(l).queue,
{
    proof {
        assert(kind(l.held@,false).contains(name));
        assert(kind(l.held@,false).len()>0);
        l.cloned@=l.cloned@.insert(name);
    }
    Some(view_slot(&l.value).clone())
}

// Without the mutex, before the share is returned.
proof fn drop_reader<W,V>(tracked l:&mut Lock<W,V>,name:int)
    requires old(l).valid(),
    ensures final(l).valid(),final(l).cloned@==old(l).cloned@.remove(name),
        final(l).held==old(l).held,final(l).queue==old(l).queue,final(l).value==old(l).value,
{
    l.cloned@=l.cloned@.remove(name);
}

// A writer with a share takes the only handle, so that it can change the value in place.
fn enter_writer<W,V>(l:&mut Lock<W,V>,Ghost(name):Ghost<int>)->(guard:Option<V>)
    requires old(l).valid(),old(l).held@.contains_key(name),old(l).held@[name],old(l).value.is_some(),
    ensures final(l).valid(),guard==old(l).value,final(l).value.is_none(),
        final(l).held==old(l).held,final(l).queue==old(l).queue,
        // Nobody else has one.
        old(l).cloned@==Set::<int>::empty(),
{
    proof {
        assert(kind(l.held@,true).contains(name));
        assert(kind(l.held@,true).len()>0);
        assert(l.writer);
        assert forall|i:int| !l.cloned@.contains(i) by {
            if l.cloned@.contains(i) {
                assert(kind(l.held@,false).contains(i));
                assert(kind(l.held@,false).len()>0);
            }
        }
        assert(l.cloned@ =~= Set::<int>::empty());
    }
    take(&mut l.value)
}
}
include!("shared/share_loans.rs");
