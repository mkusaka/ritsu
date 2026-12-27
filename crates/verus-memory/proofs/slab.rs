// One logical reference per independent claim group, including the
// admission at key zero. Clones of a lease share the group's reference.
include!("arena_key.rs");
include!("../src/group_steps.rs");
macro_rules! group_checked {
    (fn retire_once($r:ident:&mut bool)->bool $body:block) => {
        verus! {
            fn retire_once($r:&mut bool)->(out:bool)
                ensures *final($r),out==!*old($r),
            $body
        }
    };
}
group_steps!(group_checked);
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
verus! {
type Identity=(usize,usize,u64);
type Group=GhostPointsTo<nat,Identity>;
tracked struct Groups {
    tracked auth:GhostMapAuth<nat,Identity>,
    tracked count:PermissionUsize,
    ghost fresh:nat,
    ghost key:Identity,
}
spec fn live(counter:&PAtomicUsize,g:&Groups)->bool {
    &&& g.count.id()==counter.id()
    &&& g.count.value()==g.auth@.dom().len()
    &&& g.fresh>0
    &&& forall|i:nat| #[trigger] g.auth@.dom().contains(i) ==> i<g.fresh && g.auth@[i]==g.key
}
spec fn held(g:&Groups,t:&Group)->bool {
    t.id()==g.auth.id() && t.value()==g.key
}
spec fn admitted(g:&Groups)->bool {g.auth@.dom().contains(0nat)}

fn new_groups(Ghost(identity):Ghost<Identity>)
    ->(out:(PAtomicUsize,Tracked<Groups>,Tracked<Group>))
    ensures live(&out.0,&out.1@),admitted(&out.1@),
        out.1@.count.value()==1,
        held(&out.1@,&out.2@),out.2@.key()==0,out.1@.key==identity,
{
    let initialized=group_insert!(@steps initial,created=PAtomicUsize::new(initial),
        retired,verus_exec_expr!({
            assert(!retired);
            created
        }));
    let (counter,Tracked(count))=initialized;
    let tracked (mut auth,_)=GhostMapAuth::<nat,Identity>::new(Map::empty());
    let tracked admission=auth.insert(0nat,identity);
    proof { assert(auth@.dom() =~= set![0nat]); }
    let tracked g=Groups{auth,count,fresh:1,key:identity};
    (counter,Tracked(g),Tracked(admission))
}

// A claim attempt is made while admission is protected by the slab lock.
// A peer may drop a group between the observation and this CAS.
fn claim_group(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,seen:usize)
    ->(out:Result<Option<Tracked<Group>>,usize>)
    requires live(counter,old(g)),admitted(old(g)),
    ensures live(counter,final(g)),admitted(final(g)),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        match out {
            Err(actual)=>actual!=seen && actual==old(g).count.value()
                && final(g).auth@==old(g).auth@,
            Ok(None)=>(seen==0 || seen==usize::MAX) && final(g).auth@==old(g).auth@,
            Ok(Some(t))=>seen==old(g).count.value() && held(final(g),&t@) && t@.key()!=0
                && final(g).count.value()==old(g).count.value()+1
                && final(g).auth@==old(g).auth@.insert(t@.key(),old(g).key),
        },
{
    let permission=Tracked(&mut g.count);
    let attempt=group_update!(seen,increment,next,counter.compare_exchange(permission,seen,next));
    let result=match attempt {Some(v)=>v,None=>return Ok(None)};
    match result {
        Err(actual)=>Err(actual),
        Ok(_)=>{
            let ghost n=g.fresh;
            proof { assert(!g.auth@.dom().contains(n)); }
            let tracked t=g.auth.insert(n,g.key);
            proof {
                g.fresh=n+1;
                assert(g.auth@.dom() =~= old(g).auth@.dom().insert(n));
                assert forall|i:nat| #[trigger] g.auth@.dom().contains(i) implies
                    i<g.fresh && g.auth@[i]==g.key by {
                    if i!=n { assert(old(g).auth@.dom().contains(i)); }
                }
            }
            Ok(Some(Tracked(t)))
        }
    }
}
}

verus! {
fn release_group(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,seen:usize,
    Tracked(t):Tracked<Group>,key:Identity)
    ->(out:Result<Option<Identity>,(usize,Tracked<Group>)>)
    requires live(counter,old(g)),held(old(g),&t),key==old(g).key,seen>0,
    ensures live(counter,final(g)),final(g).key==old(g).key,
        final(g).auth.id()==old(g).auth.id(),
        !admitted(old(g)) ==> !admitted(final(g)),
        match out {
            Err((actual,right))=>actual==old(g).count.value() && actual!=seen && actual>0
                && final(g).auth@==old(g).auth@ && right@==t,
            Ok(result)=>seen==old(g).count.value() && final(g).auth@==old(g).auth@.remove(t.key())
                && final(g).count.value()+1==old(g).count.value()
                && (admitted(final(g))==(admitted(old(g)) && t.key()!=0))
                && result==if final(g).count.value()==0 {Some(key)} else {None},
        },
{
    proof {
        t.agree(&g.auth);
        assert(g.auth@.dom().contains(t.key()));
        assert(g.auth@.dom().len()>0);
    }
    let permission=Tracked(&mut g.count);
    let attempt=group_update!(seen,decrement,next,counter.compare_exchange(permission,seen,next));
    match attempt.unwrap() {
        Err(actual)=>Err((actual,Tracked(t))),
        Ok(previous)=>{
            proof {
                g.auth.delete_points_to(t);
                assert(g.auth@.dom() =~= old(g).auth@.dom().remove(t.key()));
                assert forall|i:nat| #[trigger] g.auth@.dom().contains(i) implies
                    i<g.fresh && g.auth@[i]==g.key by {
                    assert(old(g).auth@.dom().contains(i));
                }
            }
            Ok(release_right(previous,key))
        }
    }
}

// The only zero-count path consumes the authoritative group permission.
// It removes this identity from the arena exactly once. Any still-held
// token would contradict agreement with the empty map.
fn reclaim<T>(counter:&PAtomicUsize,Tracked(g):Tracked<Groups>,
    slots:&mut [Cell<T>],free:&mut Option<usize>,arena:usize,key:Identity,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Option<T>)
    requires live(counter,&g),g.count.value()==0,g.key==key,
        arena==key.0,state(old(slots)@,*old(free),chain,active),
        active.contains(key.1),old(slots)@[key.1 as int].generation==key.2,
    ensures
        state(final(slots)@,*final(free),recycle(chain,key.1,key.2),active.remove(key.1)),
        out==old(slots)@[key.1 as int].value,out.is_some(),
        expired(final(slots)@,recycle(chain,key.1,key.2),key.1,key.2),
{
    proof {
        assert(g.auth@.dom() =~= Set::<nat>::empty());
        assert(!admitted(&g));
    }
    let id=locate(slots,arena,key.0,key.1,key.2).unwrap();
    retire(slots,id,free,Ghost(chain),Ghost(active))
}

proof fn zero_excludes_group(counter:&PAtomicUsize,tracked g:&Groups,tracked t:&Group)
    requires live(counter,g),held(g,t),
    ensures g.count.value()>0,
{
    t.agree(&g.auth);
    assert(g.auth@.dom().contains(t.key()));
}
}

// Reuse the checked physical retain/release loop for the actual group
// right. It stays in the allocation through every nonfinal release.
mod physical {
    include!("strong_linear.rs");
    verus! {
    pub(super) fn hold<T>(right:T,trace:Vec<bool>)->(out:T)
        ensures out==right,
    {
        grouped(right,trace)
    }
    }
}

verus! {
fn lease_group(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,
    ticket:Tracked<Group>,key:Identity,trace:Option<Vec<bool>>)
    ->(out:Option<Identity>)
    requires live(counter,old(g)),held(old(g),&ticket@), ticket@.key()!=0,
        key==old(g).key,
    ensures live(counter,final(g)),final(g).key==key,
        final(g).auth.id()==old(g).auth.id(),
        final(g).auth@==old(g).auth@.remove(ticket@.key()),
        admitted(final(g))==admitted(old(g)),
        final(g).count.value()+1==old(g).count.value(),
        out==if final(g).count.value()==0 {Some(key)} else {None},
{
    // A scoped claim never puts its ticket into an escaping group.
    // Both paths consume exactly the original right before removal.
    let Tracked(returned)=match trace {
        Some(copies)=>physical::hold(ticket,copies),
        None=>ticket,
    };
    proof { zero_excludes_group(counter,g,&returned); }
    let observed=counter.load(Tracked(&g.count));
    match release_group(counter,Tracked(&mut *g),observed,Tracked(returned),key) {
        Ok(result)=>result,
        Err(_)=>{assert(false); None}
    }
}
}

verus! {
// One entry, an arbitrary existing arena and any finite trace of group
// clones. Retirement can run before or after the group's last release.
fn retire_entry<T>(arena:usize,slots:&mut Vec<Cell<T>>,free:&mut Option<usize>,
    value:T,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,
    early:bool,trace:Option<Vec<bool>>)
    ->(result:T)
    requires state(old(slots)@,*old(free),chain,active),
        old(free).is_none() ==> old(slots).len()<usize::MAX,
    ensures result==value,
        exists|after:Seq<usize>| #[trigger] state(final(slots)@,*final(free),after,active),
{
    let (id,generation)=insert(slots,free,value,Ghost(chain),Ghost(active));
    let key=(arena,id,generation);
    let (counter,Tracked(mut groups),Tracked(admission))=new_groups(Ghost(key));
    let first=counter.load(Tracked(&groups.count));
    let lease=claim_group(&counter,Tracked(&mut groups),first).unwrap().unwrap();
    let mut retired_flag=false;
    let last=if early {
        let first=retire_once(&mut retired_flag);
        assert(first);
        let seen=counter.load(Tracked(&groups.count));
        let retired=release_group(&counter,Tracked(&mut groups),seen,Tracked(admission),key).unwrap();
        assert(retired.is_none() && !admitted(&groups));
        lease_group(&counter,Tracked(&mut groups),lease,key,trace)
    } else {
        let result=lease_group(&counter,Tracked(&mut groups),lease,key,trace);
        assert(result.is_none() && admitted(&groups));
        let first=retire_once(&mut retired_flag);
        assert(first);
        let seen=counter.load(Tracked(&groups.count));
        release_group(&counter,Tracked(&mut groups),seen,Tracked(admission),key).unwrap()
    };
    assert(last==Some(key));
    let again=retire_once(&mut retired_flag);
    assert(!again);
    let ghost live_ids=active.insert(id);
    let ghost after=recycle(tail(chain),id,generation);
    let result=reclaim(&counter,Tracked(groups),slots,free,arena,last.unwrap(),
        Ghost(tail(chain)),Ghost(live_ids)).unwrap();
    proof {
        assert(live_ids.remove(id) =~= active);
        assert(state(slots@,*free,after,active));
    }
    reject_stale(slots,arena,arena,id,generation,Ghost(after));
    result
}
}
