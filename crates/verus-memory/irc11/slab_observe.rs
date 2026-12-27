// Reuse the checked production slot transition. The enclosing
// projection supplies the index, generation and exclusive slot access.
mod resident_slot {
include!("../proofs/arena.rs");
include!("../proofs/support/slot_frame.rs");
include!("../proofs/support/arena_lookup.rs");
verus! {
pub(super) struct Occupied<T> {
    cell:Cell<T>,
}

pub(super) closed spec fn resident<T>(slot:&Occupied<T>,generation:u64,value:T)->bool {
    slot.cell.value==Some(value) && slot.cell.generation==generation && slot.cell.next.is_none()
}

pub(super) fn hold<T>(value:T,generation:u64)->(out:Occupied<T>)
    ensures resident(&out,generation,value),
{
    Occupied{cell:Cell{value:Some(value),generation,next:None}}
}

pub(super) fn borrow<T>(slot:&Occupied<T>,Ghost(generation):Ghost<u64>,Ghost(value):Ghost<T>)
    ->(out:&T)
    requires resident(slot,generation,value),
    ensures *out==value,
{
    slot.cell.value.as_ref().unwrap()
}

pub(super) fn retain<T>(slot:Occupied<T>,Ghost(generation):Ghost<u64>,Ghost(value):Ghost<T>)->(out:T)
    requires resident(&slot,generation,value),
    ensures out==value,
{
    slot.cell.value.unwrap()
}

pub(super) fn detach<T>(slot:Occupied<T>,index:usize,generation:u64,
    free:&mut Option<usize>,Ghost(value):Ghost<T>)->(out:T)
    requires resident(&slot,generation,value),
    ensures out==value,
        *final(free)==if generation==u64::MAX {*old(free)} else {Some(index)},
{
    let mut cell=slot.cell;
    let out=retire_cell(&mut cell,index,free);
    let same_generation=matches_generation(generation,cell.generation);
    assert(cell.value.is_none());
    assert(!(same_generation && cell.value.is_some()));
    assert(same_generation==(generation==u64::MAX));
    if generation==u64::MAX {
        assert(cell.generation==generation && cell.next.is_none());
    } else {
        assert(cell.generation==generation+1 && cell.next==*old(free));
    }
    out.unwrap()
}
}

include!("../src/group_steps.rs");
use super::{Allocation,Node,Pool,Share,Groups,Group,Key,ViewSeen,
    linked,owns,held,admission,bounded_debit,release,initial,retire_once,unwind_pending,size_of,ThreadView};

verus! {
type Resident<T>=Tracked<Share<Node<T>>>;
struct Entry<T> {
    node:Resident<T>,
    retired:bool,
}
type Last<T>=(*mut Allocation<Node<T>>,Tracked<Pool<Node<T>>>,
    Tracked<Groups>,Tracked<Group>,Tracked<ViewSeen>,Option<Resident<T>>,Option<Tracked<Group>>);

spec fn installed<T>(slots:Seq<Cell<Entry<T>>>,live:Set<usize>,
    pending:&Last<T>,value:T,key:Key)->bool {
    let slot=slots[key.1 as int];
    &&& live.contains(key.1) && key.1<slots.len()
    &&& slot.generation==key.2 && slot.value.is_some()
    &&& linked(pending.0,&pending.1@)
    &&& pending.1@.credit.resource().value().value.value==value
    &&& slot.value.unwrap().retired && owns(&pending.1@,&slot.value.unwrap().node@)
    &&& super::live(&pending.1@,&pending.2@) && held(&pending.2@,&pending.3@)
    &&& pending.2@.key==key
    &&& match pending.5 {
        None=>pending.1@.n==1 && pending.2@.n==1 && pending.3@.key()==0 &&
            pending.6.is_none() && admission(&pending.2@),
        Some(share)=> {
            &&& pending.1@.n==2 && owns(&pending.1@,&share@) && pending.3@.key()==1
            &&& match pending.6 {
                None=>pending.2@.n==1 && !admission(&pending.2@),
                Some(right)=>pending.2@.n==2 && admission(&pending.2@) &&
                    held(&pending.2@,&right@) && right@.key()==0,
            }
        },
    }
}

#[verifier::spinoff_prover]
fn publish_and_retire<T>(slots:&mut Vec<Cell<Entry<T>>>,free:&mut Option<usize>,value:T,
    arena:usize,key:Key,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Last<T>)
    requires key.0==arena,size_of::<Allocation<Node<T>>>()>0,state(old(slots)@,*old(free),chain,active),
        match *old(free) {
            Some(i)=>key.1==i && key.2==old(slots)@[i as int].generation,
            None=>old(slots).len()<usize::MAX && key.1==old(slots).len() && key.2==0,
        },
    ensures state(final(slots)@,*final(free),tail(chain),active.insert(key.1)),
        installed(final(slots)@,active.insert(key.1),&out,value,key),
        !active.contains(key.1),
        forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g) ==>
            expired(final(slots)@,tail(chain),i,g),
{
    let (p,pool,entry,Tracked(mut g),ticket,Tracked(mut view),_)=initial(value,Ghost(key));
    let resident=Entry{node:entry,retired:false};
    let (i,generation)=insert(slots,free,resident,Ghost(chain),Ghost(active));
    assert(i==key.1 && generation==key.2);
    let index=locate(slots.as_slice(),arena,key.0,key.1,key.2).unwrap();
    assert(index==i);
    let stored=slots[index].value.as_ref().unwrap();
    proof {
        ticket.borrow().agree(&g.auth);
        let dom=g.auth@.dom();
        assert(dom.contains(0nat));
        assert(dom.len()==1);
        assert(dom.remove(0nat).len()==0);
        assert(!dom.remove(0nat).contains(1nat));
        assert(!dom.contains(1nat));
    }
    let (current,pending)=unwind_pending(p,stored.retired,pool,Tracked(stored.node.borrow()),
        Tracked(&mut g),Tracked(&mut view),Ghost(1nat),1);
    let ghost before=slots@;
    let placed=vstd::std_specs::vec::vec_index_mut(&mut *slots,i);
    let target=placed.value.as_mut().unwrap();
    let first=retire_once(&mut target.retired);
    assert(first && target.retired);
    let denied=group_claim!(@steps target.retired,table=(),owner=(),()=(),());
    assert(denied.is_none());
    proof {
        value_frame(before,slots@,*free,tail(chain),active.insert(i),i);
        assert forall|k:usize,g:u64| #[trigger] expired(old(slots)@,chain,k,g)
            implies expired(slots@,tail(chain),k,g) by {
            assert(expired(before,tail(chain),k,g));
        }
    }
    match pending {
        None=>(p,current,Tracked(g),ticket,Tracked(view),None,None),
        Some((owner,lease))=>(p,current,Tracked(g),lease,Tracked(view),Some(owner),Some(ticket)),
    }
}

// A failed logical CAS must return the current claim without
// withdrawing the table's physical owner or changing the free list.
#[verifier::spinoff_prover]
fn last_in_table<T>(slots:&mut [Cell<Entry<T>>],free:&mut Option<usize>,pending:Last<T>,
    arena:usize,key:Key,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,Ghost(value):Ghost<T>)
    ->(out:Result<(T,Tracked<ViewSeen>),Last<T>>)
    requires key.0==arena,state(old(slots)@,*old(free),chain,active),
        installed(old(slots)@,active,&pending,value,key),
    ensures match out {
        Err(back)=>final(slots)@==old(slots)@ && *final(free)==*old(free) &&
            installed(final(slots)@,active,&back,value,key) && back.0==pending.0 &&
            back.1==pending.1 && back.4@@.contains(pending.4@@) &&
            (back.6.is_some() ==> pending.6.is_some()) &&
            (forall|v:ThreadView| #[trigger] pending.2@.seen.contains(v) ==> back.2@.seen.contains(v)) &&
            (pending.6.is_some() && back.6.is_none() ==>
                exists|v:ThreadView| #[trigger] back.2@.seen.contains(v) && v.contains(pending.4@@)),
        Ok(v)=> {
            let after=recycle(chain,key.1,key.2);
            &&& v.0==value && pending.6.is_none()
            &&& v.1@@.contains(pending.4@@)
            &&& forall|prior:ThreadView| #[trigger] pending.2@.seen.contains(prior) ==> v.1@@.contains(prior)
            &&& forall|prior:ThreadView| #[trigger] pending.1@.seen.contains(prior) ==> v.1@@.contains(prior)
            &&& state(final(slots)@,*final(free),after,active.remove(key.1))
            &&& expired(final(slots)@,after,key.1,key.2)
            &&& forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g) ==>
                    expired(final(slots)@,after,i,g)
            &&& forall|j:int| 0<=j<old(slots).len() && j!=key.1 ==>
                    #[trigger] final(slots)@[j]==old(slots)@[j]
        },
    },
{
    let (p,pool,Tracked(mut groups),ticket,Tracked(mut view),owner,admit)=pending;
    let index=locate(&*slots,arena,key.0,key.1,key.2).unwrap();
    let slot=&slots[index].value.as_ref().unwrap().node;
    if let Some(right)=admit {
        let (attempt,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(slot.borrow()),
            Tracked(&mut groups),right,Tracked(&mut view),key);
        let retained=match attempt {
            Err(back)=>Some(back),
            Ok(result)=>{
                assert(result.is_none() && groups.n==1 && !admission(&groups));
                proof {
                    let publication=choose|v:ThreadView| groups.seen==pending.2@.seen.insert(v)
                        && #[trigger] v.contains(pending.4@@);
                    assert(groups.seen.contains(publication));
                }
                None
            },
        };
        return Err((p,pool,Tracked(groups),ticket,Tracked(view),owner,retained));
    }
    let debtor=match &owner {Some(extra)=>extra,None=>slot};
    let (attempt,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(debtor.borrow()),
        Tracked(&mut groups),ticket,Tracked(&mut view),key);
    let winner=match attempt {
        Err(back)=>return Err((p,pool,Tracked(groups),back,Tracked(view),owner,None)),
        Ok(winner)=>winner,
    };
    let detached=group_remove!(@steps winner,k,verus_exec_expr!({
        assert(k==key);
        let found=locate(&*slots,arena,k.0,k.1,k.2).unwrap();
        assert(found==key.1);
        retire(&mut *slots,found,&mut *free,Ghost(chain),Ghost(active))
    }));
    let removed=detached.unwrap().unwrap();
    assert(removed.retired);
    let entry=removed.node;
    reject_stale(&*slots,arena,key.0,key.1,key.2,Ghost(recycle(chain,key.1,key.2)));
    let ghost elected=view@;
    let (rest,final_owner)=match owner {
        None=>(pool,entry),
        Some(extra)=>{
            let rem=release(p,pool,entry,Tracked(&mut view),|_unused:Node<T>| ()).unwrap_err();
            assert(rem@.n==1);
            (rem,extra)
        },
    };
    let ghost before_drop=view@;
    let ghost publications=rest@.seen;
    proof {
        ThreadView::contains_refl(elected);
        assert(before_drop.contains(elected));
    }
    let result=release(p,rest,final_owner,Tracked(&mut view),
        |node:Node<T>|->(v:T) ensures v==node.value, {node.value}).unwrap();
    proof {
        ThreadView::contains_trans(view@,before_drop,elected);
        ThreadView::contains_trans(view@,elected,pending.4@@);
        assert forall|prior:ThreadView| #[trigger] pending.2@.seen.contains(prior)
            implies view@.contains(prior) by {
            ThreadView::contains_trans(view@,elected,prior);
        }
        assert forall|prior:ThreadView| #[trigger] pending.1@.seen.contains(prior)
            implies view@.contains(prior) by {
            assert(publications.contains(prior));
        }
    }
    Ok((result,Tracked(view)))
}
}

verus! {
spec fn owed<T>(r:&Last<T>)->nat {
    if r.6.is_some() {2nat} else {1nat}
}

#[verifier::spinoff_prover]
fn service_installed<T>(slots:&mut [Cell<Entry<T>>],free:&mut Option<usize>,start:Last<T>,
    arena:usize,key:Key,budget:usize,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,
    Ghost(value):Ghost<T>)->(out:(Result<(T,Tracked<ViewSeen>),Last<T>>,Ghost<nat>))
    requires key.0==arena,state(old(slots)@,*old(free),chain,active),
        installed(old(slots)@,active,&start,value,key),
    ensures out.1@<=budget,
        match out.0 {
            Err(back)=>final(slots)@==old(slots)@ && *final(free)==*old(free) &&
                installed(final(slots)@,active,&back,value,key) && back.0==start.0 &&
                back.1==start.1 && back.4@@.contains(start.4@@) &&
                owed(&back)+budget==owed(&start)+out.1@ &&
                (forall|v:ThreadView| #[trigger] start.2@.seen.contains(v) ==> back.2@.seen.contains(v)),
            Ok(v)=> {
                let after=recycle(chain,key.1,key.2);
                &&& v.0==value && owed(&start)+out.1@<=budget
                &&& v.1@@.contains(start.4@@)
                &&& forall|prior:ThreadView| #[trigger] start.2@.seen.contains(prior) ==> v.1@@.contains(prior)
                &&& forall|prior:ThreadView| #[trigger] start.1@.seen.contains(prior) ==> v.1@@.contains(prior)
                &&& state(final(slots)@,*final(free),after,active.remove(key.1))
                &&& expired(final(slots)@,after,key.1,key.2)
                &&& forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g) ==>
                    expired(final(slots)@,after,i,g)
                &&& forall|j:int| 0<=j<old(slots).len() && j!=key.1 ==>
                    #[trigger] final(slots)@[j]==old(slots)@[j]
            },
        },
{
    let mut pending=start;
    let mut used=0usize;
    let ghost mut retries=0nat;
    proof {super::ThreadView::contains_refl(pending.4@@);}
    while used<budget
        invariant key.0==arena,slots@==old(slots)@,*free==*old(free),
            state(slots@,*free,chain,active),installed(slots@,active,&pending,value,key),
            pending.0==start.0,pending.1==start.1,pending.4@@.contains(start.4@@),
            forall|v:ThreadView| #[trigger] start.2@.seen.contains(v) ==> pending.2@.seen.contains(v),
            retries<=used<=budget,owed(&pending)+used==owed(&start)+retries,
        decreases budget-used,
    {
        let ghost previous=pending;
        let next=match last_in_table(&mut *slots,&mut *free,pending,arena,key,
            Ghost(chain),Ghost(active),Ghost(value)) {
            Ok((v,end))=>{
                proof {
                    ThreadView::contains_trans(end@@,previous.4@@,start.4@@);
                    assert forall|prior:ThreadView| #[trigger] start.2@.seen.contains(prior)
                        implies end@@.contains(prior) by {
                        assert(previous.2@.seen.contains(prior));
                    }
                }
                return (Ok((v,end)),Ghost(retries));
            },
            Err(back)=>back,
        };
        proof {
            super::ThreadView::contains_trans(next.4@@,previous.4@@,start.4@@);
            assert forall|v:ThreadView| #[trigger] start.2@.seen.contains(v)
                implies next.2@.seen.contains(v) by {
                assert(previous.2@.seen.contains(v));
            }
            if owed(&next)==owed(&previous) {retries=retries+1;}
        }
        used+=1;
        assert(owed(&next)+used==owed(&start)+retries);
        pending=next;
    }
    (Err(pending),Ghost(retries))
}


#[verifier::spinoff_prover]
fn transfer_to_lease<T>(slots:&mut [Cell<Entry<T>>],free:&mut Option<usize>,start:Last<T>,
    arena:usize,key:Key,budget:usize,Tracked(receiver):Tracked<ViewSeen>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,Ghost(value):Ghost<T>)
    ->(out:Result<(T,Tracked<ViewSeen>),Last<T>>)
    requires key.0==arena,state(old(slots)@,*old(free),chain,active),
        installed(old(slots)@,active,&start,value,key),start.6.is_some(),
    ensures match out {
        Err(back)=>final(slots)@==old(slots)@ && *final(free)==*old(free) &&
            installed(final(slots)@,active,&back,value,key) &&
            back.0==start.0 && back.1==start.1 &&
            (back.6.is_none() ==> exists|v:ThreadView| #[trigger] back.2@.seen.contains(v) &&
                v.contains(start.4@@)),
        Ok(done)=> {
            let after=recycle(chain,key.1,key.2);
            &&& done.0==value
            &&& done.1@@.contains(start.4@@)
            &&& done.1@@.contains(receiver@)
            &&& state(final(slots)@,*final(free),after,active.remove(key.1))
            &&& expired(final(slots)@,after,key.1,key.2)
        },
    },
{
    let next=match last_in_table(&mut *slots,&mut *free,start,arena,key,
        Ghost(chain),Ghost(active),Ghost(value)) {
        Ok(v)=>{assert(false);return Ok(v);},
        Err(back)=>back,
    };
    if next.6.is_some() {return Err(next);}
    let ghost release_view=choose|v:ThreadView| #[trigger] next.2@.seen.contains(v)
        && v.contains(start.4@@);
    // The receiver already owns the outstanding lease. Its thread
    // view need not contain the retiring thread's writes yet.
    let (p,pool,g,ticket,_,share,admit)=next;
    let local=(p,pool,g,ticket,Tracked(receiver),share,admit);
    let (result,_)=service_installed(&mut *slots,&mut *free,local,arena,key,budget,
        Ghost(chain),Ghost(active),Ghost(value));
    proof {
        match &result {
            Ok(done)=>{
                assert(done.1@@.contains(release_view));
                ThreadView::contains_trans(done.1@@,release_view,start.4@@);
            },
            Err(back)=>{assert(back.2@.seen.contains(release_view));},
        }
    }
    result
}

#[verifier::spinoff_prover]
fn retire_with_storage<T>(slots:&mut Vec<Cell<Entry<T>>>,free:&mut Option<usize>,value:T,
    arena:usize,budget:usize,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(Key,Result<T,Last<T>>,Ghost<nat>))
    requires size_of::<Allocation<Node<T>>>()>0,state(old(slots)@,*old(free),chain,active),
        old(free).is_none() ==> old(slots).len()<usize::MAX,
    ensures out.0.0==arena,!active.contains(out.0.1),out.2@<=budget,
        match out.1 {
            Err(next)=> {
                &&& state(final(slots)@,*final(free),tail(chain),active.insert(out.0.1))
                &&& installed(final(slots)@,active.insert(out.0.1),&next,value,out.0)
                &&& budget<2+out.2@
                &&& forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g) ==>
                    expired(final(slots)@,tail(chain),i,g)
            },
            Ok(v)=> {
                let after=recycle(tail(chain),out.0.1,out.0.2);
                &&& v==value && out.2@<budget
                &&& state(final(slots)@,*final(free),after,active)
                &&& expired(final(slots)@,after,out.0.1,out.0.2)
                &&& forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g) ==>
                    expired(final(slots)@,after,i,g)
            },
        },
{
    let key=match *free {
        Some(i)=>{
            assert(chain.len()>0);
            assert(linked_cell(slots@,chain,0));
            (arena,i,slots[i].generation)
        },
        None=>(arena,slots.len(),0u64),
    };
    let ready=publish_and_retire(slots,free,value,arena,key,Ghost(chain),Ghost(active));
    let ghost installed_slots=slots@;
    let ghost occupied=active.insert(key.1);
    let (out,losses)=service_installed(slots.as_mut_slice(),free,ready,arena,key,budget,
        Ghost(tail(chain)),Ghost(occupied),Ghost(value));
    proof {
        assert(occupied.remove(key.1) =~= active);
        if out.is_ok() {
            let after=recycle(tail(chain),key.1,key.2);
            assert forall|i:usize,g:u64| #[trigger] expired(old(slots)@,chain,i,g)
                implies expired(slots@,after,i,g) by {
                assert(expired(installed_slots,tail(chain),i,g));
            }
        }
    }
    let result=match out {Ok((v,_))=>Ok(v),Err(back)=>Err(back)};
    (key,result,losses)
}
}
}

// A read-only projection for a nonspurious miss. A matching
// observation cannot replace the real CAS in slab_node.
mod observation {
include!("../src/group_steps.rs");
include!("retry.rs");
include!("../src/commit.rs");
include!("../proofs/support/failed_load.rs");
use vstd::thread_view::ViewSeen;
use super::{READ,down,increment};
verus! {
pub(super) fn sample(counter:&PAtomicWeakUsize,mut expected:usize,retain:bool,
    Tracked(points):Tracked<&AtomicPointsTo<usize>>,Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(usize,Ghost<nat>))
    requires counter.loc()==points.loc(),expected>0,retain ==> expected<usize::MAX,
    ensures final(view)@.contains(old(view)@),
        points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=out.1@,
        points.get_timestamp(final(view)@).is_some(),points.get_timestamp(final(view)@).unwrap()>=out.1@,
        points.hist().contains_timestamp(out.1@),points.hist().get(out.1@).is_some(),
        points.hist().get(out.1@).unwrap().0==out.0,
{
    let (actual,Tracked(acq),Ghost(ld))=counter.load(READ,Tracked(&mut *view),Tracked(points));
    let ghost event=read_cut(*points,expected,actual,old(view)@,view@,acq@,ld,READ);
    if actual!=expected {
        assert(retry::missed(event));
        proof {excludes_expected(event);}
        let rejected:Result<usize,usize>=Err(actual);
        let attempt=if retain {
            group_update!(expected,increment,_next,rejected)
        } else {
            group_update!(expected,down,_next,rejected)
        };
        let result=refresh_word!(expected,attempt.unwrap());
        assert(result.is_none() && expected==actual);
    }
    (expected,Ghost(ld.timestamp))
}
}

}

include!("slab_claim.rs");
verus! {
#[verifier::spinoff_prover]
fn after_read<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    ticket:Tracked<Group>,Tracked(view):Tracked<&mut ViewSeen>,key:Key,expected:usize)
    ->(out:(usize,Ghost<nat>,Result<Option<Key>,Tracked<Group>>))
    requires linked(p,s),owns(s,owner),live(s,old(g)),held(old(g),&ticket@),
        key==old(g).key,expected>0,
    ensures live(s,final(g)),final(view)@.contains(old(view)@),
        old(g).count.hist().get(out.1@).unwrap().0==out.0,out.0>0,
        old(g).base<=out.1@<=old(g).last,final(g).key==key,
        final(g).auth.id()==old(g).auth.id(),
        match out.2 {
            Err(right)=>right@==ticket@ && *final(g)==*old(g),
            Ok(removed)=>out.0==expected && expected==old(g).n && final(g).n+1==old(g).n
                && final(g).auth@==old(g).auth@.remove(ticket@.key())
                && removed==if final(g).n==0 {Some(key)} else {None},
        },
{
    proof {
        owner.agree(&s.credit);
        ticket.borrow().agree(&g.auth);
        assert(g.auth@.dom().contains(ticket@.key()));
        assert(g.auth@.dom().len()>0);
    }
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(owner))]);
    let (actual,time)=observation::sample(&node.count,expected,false,Tracked(&g.count),Tracked(&mut *view));
    assert(g.base<=time@<=g.last);
    assert(actual>0);
    if actual!=expected {return (actual,time,Err(ticket));}
    let ghost before=view@;
    let result=debit(p,Tracked(s),Tracked(owner),Tracked(&mut *g),ticket,Tracked(&mut *view),key,actual);
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (actual,time,result)
}
}

verus! {
#[verifier::spinoff_prover]
fn retry_claim<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    fresh:Tracked<Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,expected:usize)
    ->(out:(Tracked<Share<Node<T>>>,Option<Tracked<Group>>,usize))
    requires linked(p,s),owns(s,&fresh@),live(s,old(g)),admission(old(g)),
        old(g).n<s.n,!old(g).auth@.dom().contains(id),0<expected<usize::MAX,
    ensures live(s,final(g)),admission(final(g)),final(g).n<=s.n,
        out.0==fresh,out.2>0,final(view)@.contains(old(view)@),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        match out.1 {
            None=>*final(g)==*old(g),
            Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 && out.2==expected
                && expected==old(g).n && final(g).n==old(g).n+1
                && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    proof {fresh.borrow().agree(&s.credit);}
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(fresh.borrow()))]);
    let (actual,time)=observation::sample(&node.count,expected,true,Tracked(&g.count),Tracked(&mut *view));
    assert(g.auth@.dom().len()>0);
    assert(g.base<=time@<=g.last);
    assert(actual>0);
    if actual!=expected {return (fresh,None,actual);}
    let ghost before=view@;
    let result=claim(p,Tracked(s),Tracked(fresh.borrow()),Tracked(&mut *g),Tracked(&mut *view),actual,Ghost(id));
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (fresh,result,actual)
}
}

verus! {
#[verifier::spinoff_prover]
fn acquire_and_refresh<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<&mut Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize)
    ->(out:Option<(Tracked<Share<Node<T>>>,Option<Tracked<Group>>)>)
    requires linked(p,old(s)),owns(old(s),entry),live(old(s),old(g)),
        admission(old(g)),!old(g).auth@.dom().contains(id),old(g).n<=old(s).n,
        0<candidate<usize::MAX,
    ensures linked(p,final(s)),owns(final(s),entry),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        live(final(s),final(g)),admission(final(g)),final(g).n<=final(s).n,
        retired ==> out.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(vs)@.contains(old(vs)@),
        match out {
            None=>*final(g)==*old(g) && final(s).n==old(s).n,
            Some(pair)=>owns(final(s),&pair.0@) && final(s).n==old(s).n+1 &&
                match pair.1 {
                    None=>*final(g)==*old(g) && final(g).n<final(s).n,
                    Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 &&
                        final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
                },
        },
{
    let start=acquire(p,retired,Tracked(&mut *s),Tracked(entry),Tracked(&mut *g),
        Tracked(&mut *vs),Ghost(id));
    let Some((fresh,logical))=start else {return None;};
    if logical.is_some() {return Some((fresh,logical));}
    let ghost middle=vs@;
    let (survivor,grant,_)=retry_claim(p,Tracked(&*s),fresh,Tracked(&mut *g),
        Tracked(&mut *vs),Ghost(id),candidate);
    proof {ThreadView::contains_trans(vs@,middle,old(vs)@);}
    Some((survivor,grant))
}
}

verus! {
#[verifier::spinoff_prover]
fn stable_read(counter:&PAtomicWeakUsize,Tracked(points):Tracked<&AtomicPointsTo<usize>>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(n):Ghost<usize>)
    ->(out:(usize,Ghost<nat>,Ghost<nat>,Ghost<nat>))
    requires counter.loc()==points.loc(),dense(*points,base,last,n),n>0,
    ensures out.0>0,base<=out.1@,out.1@+out.3@<=out.2@<=last,
        points.hist().get(out.2@).unwrap().0==out.0,
        points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=out.1@,
        final(view)@.contains(old(view)@),
{
    let (mut current,_,Ghost(load))=counter.load(READ,Tracked(&mut *view),Tracked(points));
    let ghost first=load.timestamp;
    let ghost mut at=first;
    let ghost mut misses=0nat;
    assert(points.hist().contains_timestamp(at));
    assert(base<=at<=last);
    assert(current>0);
    loop
        invariant counter.loc()==points.loc(),dense(*points,base,last,n),n>0,
            base<=first,first+misses<=at<=last,current>0,
            points.hist().get(at).is_some(),points.hist().get(at).unwrap().0==current,
            points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=first,
            points.get_timestamp(view@).is_some(),points.get_timestamp(view@).unwrap()>=at,
            view@.contains(old(view)@),
        decreases last-at,
    {
        let ghost prior=view@;
        let (next,Ghost(time))=observation::sample(counter,current,false,Tracked(points),Tracked(&mut *view));
        proof {ThreadView::contains_trans(view@,prior,old(view)@);}
        assert(at<=time<=last);
        if next==current {return (next,Ghost(first),Ghost(time),Ghost(misses));}
        assert(time>at);
        assert(next>0);
        current=next;
        proof {at=time;misses=misses+1;}
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn bounded_debit<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    ticket:Tracked<Group>,Tracked(view):Tracked<&mut ViewSeen>,key:Key)
    ->(out:(Result<Option<Key>,Tracked<Group>>,Ghost<nat>))
    requires linked(p,s),owns(s,owner),live(s,old(g)),held(old(g),&ticket@),key==old(g).key,
    ensures live(s,final(g)),final(g).auth.id()==old(g).auth.id(),final(g).key==key,
        final(view)@.contains(old(view)@),old(g).base+out.1@<=old(g).last,
        match out.0 {
            Err(retained)=>retained@==ticket@ && *final(g)==*old(g),
            Ok(removed)=>final(g).n+1==old(g).n &&
                final(g).auth@==old(g).auth@.remove(ticket@.key()) &&
                removed==(if final(g).n==0 {Some(key)} else {None}) &&
                (forall|v:ThreadView| #[trigger] old(g).seen.contains(v) ==> final(view)@.contains(v)) &&
                (exists|published:ThreadView| final(g).seen==old(g).seen.insert(published)
                    && #[trigger] published.contains(old(view)@)),
        },
{
    proof {
        owner.agree(&s.credit);
        ticket.borrow().agree(&g.auth);
        assert(g.auth@.dom().contains(ticket@.key()));
        assert(g.auth@.dom().len()>0);
    }
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(owner))]);
    let (seen,_,_,Ghost(misses))=stable_read(&node.count,Tracked(&g.count),Tracked(&mut *view),
        Ghost(g.base),Ghost(g.last),Ghost(g.n));
    assert(g.base+misses<=g.last);
    let ghost prior=view@;
    let result=debit(p,Tracked(s),Tracked(owner),Tracked(&mut *g),ticket,Tracked(&mut *view),key,seen);
    proof {
        ThreadView::contains_trans(view@,prior,old(view)@);
        if result.is_ok() {
            assert(g.seen==old(g).seen.insert(prior));
            assert(prior.contains(old(view)@));
        }
    }
    (result,Ghost(misses))
}
}

verus! {
#[verifier::spinoff_prover]
fn unwind_pending<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize)
    ->(out:(Tracked<Pool<Node<T>>>,Option<(Tracked<Share<Node<T>>>,Tracked<Group>)>))
    requires linked(p,&s),owns(&s,entry),live(&s,old(g)),admission(old(g)),
        !old(g).auth@.dom().contains(id),old(g).n<=s.n,0<candidate<usize::MAX,
    ensures linked(p,&out.0@),owns(&out.0@,entry),out.0@.free==s.free,
        out.0@.credit.resource()==s.credit.resource(),live(&out.0@,final(g)),
        admission(final(g)),final(g).n<=out.0@.n,retired ==> out.1.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(view)@.contains(old(view)@),
        match out.1 {
            None=>*final(g)==*old(g) && out.0@.n==s.n,
            Some(pair)=>owns(&out.0@,&pair.0@) && out.0@.n==s.n+1 &&
                held(final(g),&pair.1@) && pair.1@.key()==id && id!=0 &&
                final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    let tracked mut current=s;
    let result=acquire_and_refresh(p,retired,Tracked(&mut current),Tracked(entry),
        Tracked(&mut *g),Tracked(&mut *view),Ghost(id),candidate);
    let Some((fresh,logical))=result else {return (Tracked(current),None);};
    if let Some(ticket)=logical {return (Tracked(current),Some((fresh,ticket)));}
    let ghost retained=view@;
    let Tracked(rest)=release(p,Tracked(current),fresh,Tracked(&mut *view),|_unused:Node<T>| ()).unwrap_err();
    assert(rest.n==s.n);
    proof {ThreadView::contains_trans(view@,retained,old(view)@);}
    (Tracked(rest),None)
}
}

verus! {
#[verifier::spinoff_prover]
fn cancel_group<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize,key:Key)
    ->(out:(Tracked<Pool<Node<T>>>,Option<(Tracked<Share<Node<T>>>,Tracked<Group>)>))
    requires key==old(g).key,linked(p,&s),owns(&s,entry),live(&s,old(g)),admission(old(g)),
        !old(g).auth@.dom().contains(id),old(g).n<=s.n,0<candidate<usize::MAX,
    ensures linked(p,&out.0@),owns(&out.0@,entry),out.0@.free==s.free,
        out.0@.credit.resource()==s.credit.resource(),live(&out.0@,final(g)),
        admission(final(g)),final(g).n<=out.0@.n,retired ==> out.1.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(view)@.contains(old(view)@),
        match out.1 {
            None=>final(g).auth@==old(g).auth@ && final(g).n==old(g).n && out.0@.n==s.n,
            Some(pair)=>owns(&out.0@,&pair.0@) && out.0@.n==s.n+1 &&
                held(final(g),&pair.1@) && pair.1@.key()==id && id!=0 &&
                final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    let (Tracked(current),pending)=unwind_pending(p,retired,Tracked(s),Tracked(entry),
        Tracked(&mut *g),Tracked(&mut *view),Ghost(id),candidate);
    let Some((fresh,ticket))=pending else {return (Tracked(current),None);};
    let ghost admitted_view=view@;
    let (attempt,_)=bounded_debit(p,Tracked(&current),Tracked(fresh.borrow()),
        Tracked(&mut *g),ticket,Tracked(&mut *view),key);
    proof {ThreadView::contains_trans(view@,admitted_view,old(view)@);}
    let removed=match attempt {
        Err(right)=>return (Tracked(current),Some((fresh,right))),
        Ok(removed)=>removed,
    };
    assert(g.auth@ =~= old(g).auth@);
    assert(g.n==old(g).n);
    assert(old(g).auth@.dom().len()>0);
    assert(removed.is_none());
    let ghost before=view@;
    let Tracked(done)=release(p,Tracked(current),fresh,Tracked(&mut *view),|_unused:Node<T>| ()).unwrap_err();
    assert(done.n==s.n);
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (Tracked(done),None)
}
}

verus! {
type Sole<T>=(Tracked<Pool<Node<T>>>,Tracked<Share<Node<T>>>,
    Tracked<Groups>,Tracked<Group>,Tracked<ViewSeen>);

spec fn sole<T>(p:*mut Allocation<Node<T>>,h:&Sole<T>,key:Key)->bool {
    &&& linked(p,&h.0@) && owns(&h.0@,&h.1@) && h.0@.n==1
    &&& live(&h.0@,&h.2@) && held(&h.2@,&h.3@)
    &&& h.2@.key==key && h.2@.n==1 && h.3@.key()==0
}

#[verifier::spinoff_prover]
fn release_admission<T>(p:*mut Allocation<Node<T>>,h:Sole<T>,key:Key)
    ->(out:Result<T,Sole<T>>)
    requires sole(p,&h,key),
    ensures match out {
        Ok(value)=>value==h.0@.credit.resource().value().value.value,
        Err(rest)=>sole(p,&rest,key) && rest.0==h.0 && rest.1==h.1 &&
            rest.2@==h.2@ && rest.3@==h.3@ && rest.4@@.contains(h.4@@),
    },
{
    let (pool,entry,Tracked(mut g),ticket,Tracked(mut view))=h;
    let ghost expected=entry;
    let resident=resident_slot::hold(entry,key.2);
    let slot_owner=resident_slot::borrow(&resident,Ghost(key.2),Ghost(expected));
    let (result,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(slot_owner.borrow()),
        Tracked(&mut g),ticket,Tracked(&mut view),key);
    let removed=match result {
        Err(back)=>{
            let retained=resident_slot::retain(resident,Ghost(key.2),Ghost(expected));
            return Err((pool,retained,Tracked(g),back,Tracked(view)));
        },
        Ok(elected)=>elected,
    };
    assert(removed==Some(key) && g.n==0);
    let mut free:Option<usize>=None;
    let detached=group_remove!(@steps removed,winner,verus_exec_expr!({
        assert(winner==key);
        let slot=resident_slot::detach(resident,winner.1,winner.2,&mut free,Ghost(expected));
        (pool,slot)
    }));
    assert(detached.is_some());
    assert(free==if key.2==u64::MAX {None} else {Some(key.1)});
    let (owned,share)=detached.unwrap();
    let value=release(p,owned,share,Tracked(&mut view),
        |node:Node<T>|->(x:T) ensures x==node.value, {node.value}).unwrap();
    Ok(value)
}
}

verus! {
type Pair<T>=(Tracked<Share<Node<T>>>,Tracked<Group>);
type Interrupted<T>=(*mut Allocation<Node<T>>,Sole<T>,Option<Pair<T>>);

spec fn suspended<T>(r:&Interrupted<T>,value:T,key:Key)->bool {
    let p=r.0;
    let h=r.1;
    &&& h.0@.credit.resource().value().value.value==value
    &&& match r.2 {
        None=>sole(p,&h,key),
        Some(pair)=> {
            &&& linked(p,&h.0@) && owns(&h.0@,&h.1@) && owns(&h.0@,&pair.0@)
            &&& live(&h.0@,&h.2@) && held(&h.2@,&h.3@) && held(&h.2@,&pair.1@)
            &&& h.2@.key==key && h.3@.key()==0 && pair.1@.key()==1
            &&& h.0@.n==2 && h.2@.n==2
        },
    }
}

#[verifier::spinoff_prover]
fn cycle<T>(value:T,key:Key)->(out:Result<T,Interrupted<T>>)
    requires size_of::<Allocation<Node<T>>>()>0,
    ensures match out { Ok(v)=>v==value, Err(r)=>suspended(&r,value,key) },
{
    let (p,pool,entry,Tracked(mut g),ticket,Tracked(mut view),_)=initial(value,Ghost(key));
    proof {
        ticket.borrow().agree(&g.auth);
        let dom=g.auth@.dom();
        assert(dom.contains(0nat));
        assert(dom.len()==1);
        assert(dom.remove(0nat).len()==0);
        assert(!dom.remove(0nat).contains(1nat));
        assert(!dom.contains(1nat));
    }
    let mut retired=false;
    let (current,pending)=cancel_group(p,retired,pool,Tracked(entry.borrow()),
        Tracked(&mut g),Tracked(&mut view),Ghost(1nat),1,key);
    let rights=(current,entry,Tracked(g),ticket,Tracked(view));
    if let Some(pair)=pending {
        return Err((p,rights,Some(pair)));
    }
    let won=retire_once(&mut retired);
    assert(won && retired);
    assert(sole(p,&rights,key));
    match release_admission(p,rights,key) {
        Ok(v)=>Ok(v),
        Err(rest)=>Err((p,rest,None)),
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn resume_node<T>(state:Interrupted<T>,key:Key,Ghost(value):Ghost<T>)
    ->(out:Result<T,(Interrupted<T>,bool)>)
    requires suspended(&state,value,key),
    ensures match out {
        Ok(v)=>v==value && state.2.is_none(),
        Err((next,progress))=> {
            &&& suspended(&next,value,key) && next.0==state.0
            &&& next.1.0@.credit.resource()==state.1.0@.credit.resource()
            &&& next.1.0@.free==state.1.0@.free
            &&& next.1.4@@.contains(state.1.4@@)
            &&& if progress {state.2.is_some() && next.2.is_none()}
                else {next.2.is_some()==state.2.is_some()}
        },
    },
{
    let (p,rights,pending)=state;
    let Some((extra,lease))=pending else {
        return match release_admission(p,rights,key) {
            Ok(v)=>Ok(v),
            Err(rest)=>Err(((p,rest,None),false)),
        };
    };
    let (pool,entry,Tracked(mut g),ticket,Tracked(mut view))=rights;
    let (result,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(extra.borrow()),
        Tracked(&mut g),lease,Tracked(&mut view),key);
    let removed=match result {
        Err(back)=>{
            let kept=(pool,entry,Tracked(g),ticket,Tracked(view));
            return Err(((p,kept,Some((extra,back))),false));
        },
        Ok(removed)=>removed,
    };
    assert(removed.is_none() && g.n==1);
    let ghost before=view@;
    let rest=release(p,pool,extra,Tracked(&mut view),|_unused:Node<T>| ()).unwrap_err();
    proof {ThreadView::contains_trans(view@,before,state.1.4@@);}
    let mut retired=false;
    let first=retire_once(&mut retired);
    assert(first && retired);
    let sole_rights=(rest,entry,Tracked(g),ticket,Tracked(view));
    assert(sole(p,&sole_rights,key));
    Err(((p,sole_rights,None),true))
}
}

verus! {
spec fn debt<T>(r:&Interrupted<T>)->nat {
    if r.2.is_some() {2nat} else {1nat}
}

#[verifier::spinoff_prover]
fn service_node<T>(state:Interrupted<T>,key:Key,Ghost(value):Ghost<T>,budget:usize)
    ->(out:(Result<T,Interrupted<T>>,Ghost<nat>,Ghost<nat>))
    requires suspended(&state,value,key),
    ensures out.1@+out.2@<=budget,
        match out.0 {
            Ok(v)=>v==value && out.1@==debt(&state),
            Err(next)=>suspended(&next,value,key) && next.0==state.0 &&
                next.1.0@.free==state.1.0@.free && next.1.4@@.contains(state.1.4@@) &&
                out.1@+out.2@==budget && debt(&next)+out.1@==debt(&state) && out.1@<2,
        },
{
    let mut pending=state;
    let mut used=0usize;
    let ghost mut wins=0nat;
    let ghost mut failures=0nat;
    proof {ThreadView::contains_refl(pending.1.4@@);}
    while used<budget
        invariant used<=budget,used==wins+failures,debt(&pending)+wins==debt(&state),
            suspended(&pending,value,key),pending.0==state.0,
            pending.1.0@.free==state.1.0@.free,pending.1.4@@.contains(state.1.4@@),
        decreases budget-used,
    {
        let ghost before=pending.1.4@@;
        let result=resume_node(pending,key,Ghost(value));
        let (next,progress)=match result {
            Ok(v)=>return (Ok(v),Ghost(wins+1),Ghost(failures)),
            Err(retained)=>retained,
        };
        proof {
            ThreadView::contains_trans(next.1.4@@,before,state.1.4@@);
            if progress {wins=wins+1;} else {failures=failures+1;}
        }
        assert(debt(&next)+wins==debt(&state));
        pending=next;
        used+=1;
    }
    (Err(pending),Ghost(wins),Ghost(failures))
}
}

verus! {
// The table flag is closed with both the admission and any successful
// claim still outstanding. No group cancellation precedes retirement.
#[verifier::spinoff_prover]
fn retire_before_claim_drop<T>(value:T,key:Key)->(out:Interrupted<T>)
    requires size_of::<Allocation<Node<T>>>()>0,
    ensures suspended(&out,value,key),
{
    let (p,pool,entry,Tracked(mut g),ticket,Tracked(mut view),_)=initial(value,Ghost(key));
    proof {
        ticket.borrow().agree(&g.auth);
        let dom=g.auth@.dom();
        assert(dom.contains(0nat));
        assert(dom.len()==1);
        assert(dom.remove(0nat).len()==0);
        assert(!dom.remove(0nat).contains(1nat));
        assert(!dom.contains(1nat));
    }
    let mut retired=false;
    let (current,pending)=unwind_pending(p,retired,pool,Tracked(entry.borrow()),
        Tracked(&mut g),Tracked(&mut view),Ghost(1nat),1);
    let closed=retire_once(&mut retired);
    assert(closed && retired);
    (p,(current,entry,Tracked(g),ticket,Tracked(view)),pending)
}

// The slot keeps its physical share until the lease spends the last
// logical ticket. The second share belongs to that lease.
type Closing<T>=(*mut Allocation<Node<T>>,Sole<T>,Tracked<Share<Node<T>>>);
spec fn waiting_claim<T>(state:&Closing<T>,value:T,key:Key)->bool {
    let h=state.1;
    &&& linked(state.0,&h.0@) && owns(&h.0@,&h.1@) && owns(&h.0@,&state.2@)
    &&& h.0@.credit.resource().value().value.value==value && h.0@.n==2
    &&& live(&h.0@,&h.2@) && held(&h.2@,&h.3@)
    &&& h.2@.key==key && h.2@.n==1 && h.3@.key()==1 && !admission(&h.2@)
}

#[verifier::spinoff_prover]
fn close_with_claim<T>(state:Interrupted<T>,key:Key,Ghost(value):Ghost<T>)
    ->(out:Result<Closing<T>,Interrupted<T>>)
    requires suspended(&state,value,key),state.2.is_some(),
    ensures match out {
        Ok(next)=>waiting_claim(&next,value,key) && next.0==state.0 &&
            next.1.0==state.1.0 && next.1.4@@.contains(state.1.4@@),
        Err(next)=>suspended(&next,value,key) && next.0==state.0 &&
            next.1.0==state.1.0 && next.2==state.2 && next.1.4@@.contains(state.1.4@@),
    },
{
    let (p,(pool,entry,Tracked(mut g),admission_right,Tracked(mut view)),pending)=state;
    let (owner,lease)=pending.unwrap();
    let (attempt,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(entry.borrow()),
        Tracked(&mut g),admission_right,Tracked(&mut view),key);
    match attempt {
        Err(back)=>Err((p,(pool,entry,Tracked(g),back,Tracked(view)),Some((owner,lease)))),
        Ok(result)=>{
            assert(result.is_none() && g.n==1 && !admission(&g));
            Ok((p,(pool,entry,Tracked(g),lease,Tracked(view)),owner))
        },
    }
}

#[verifier::spinoff_prover]
fn finish_claim<T>(state:Closing<T>,key:Key,Ghost(value):Ghost<T>)
    ->(out:Result<T,Closing<T>>)
    requires waiting_claim(&state,value,key),
    ensures match out {
        Ok(v)=>v==value,
        Err(next)=>waiting_claim(&next,value,key) && next.0==state.0 &&
            next.1.0==state.1.0 && next.2==state.2 && next.1.4@@.contains(state.1.4@@),
    },
{
    let (p,(pool,entry,Tracked(mut g),lease,Tracked(mut view)),owner)=state;
    let ghost expected=entry;
    let slot=resident_slot::hold(entry,key.2);
    let (attempt,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(owner.borrow()),
        Tracked(&mut g),lease,Tracked(&mut view),key);
    let elected=match attempt {
        Err(back)=>{
            let kept=resident_slot::retain(slot,Ghost(key.2),Ghost(expected));
            return Err((p,(pool,kept,Tracked(g),back,Tracked(view)),owner));
        },
        Ok(result)=>result,
    };
    assert(elected==Some(key) && g.n==0);
    let mut free:Option<usize>=None;
    let removed=group_remove!(@steps elected,selected,verus_exec_expr!({
        assert(selected==key);
        resident_slot::detach(slot,selected.1,selected.2,&mut free,Ghost(expected))
    }));
    assert(free==if key.2==u64::MAX {None} else {Some(key.1)});
    let slot=removed.unwrap();
    let rest=release(p,pool,slot,Tracked(&mut view),|_unused:Node<T>| ()).unwrap_err();
    assert(rest@.n==1);
    let payload=release(p,rest,owner,Tracked(&mut view),
        |node:Node<T>|->(x:T) ensures x==node.value, {node.value}).unwrap();
    Ok(payload)
}
}

verus! {
// Both states have already closed admission under the lock. Only
// the first still owes the logical debit belonging to that admission.
enum Retirement<T> {
    Debit(Interrupted<T>),
    Drain(Closing<T>),
}

spec fn outstanding<T>(r:&Retirement<T>,value:T,key:Key)->bool {
    match r {
        Retirement::Debit(state)=>suspended(state,value,key),
        Retirement::Drain(state)=>waiting_claim(state,value,key),
    }
}

spec fn remaining_debits<T>(r:&Retirement<T>)->nat {
    match r {
        Retirement::Debit(state)=>debt(state),
        Retirement::Drain(_)=>1nat,
    }
}

spec fn backing<T>(r:&Retirement<T>)->(*mut Allocation<Node<T>>,Pool<Node<T>>) {
    match r {
        Retirement::Debit(state)=>(state.0,state.1.0@),
        Retirement::Drain(state)=>(state.0,state.1.0@),
    }
}

spec fn observed_view<T>(r:&Retirement<T>)->ThreadView {
    match r {
        Retirement::Debit(state)=>state.1.4@@,
        Retirement::Drain(state)=>state.1.4@@,
    }
}

#[verifier::spinoff_prover]
fn progress_retirement<T>(r:Retirement<T>,key:Key,Ghost(value):Ghost<T>)
    ->(out:Result<T,(Retirement<T>,bool)>)
    requires outstanding(&r,value,key),
    ensures match out {
        Ok(v)=>v==value && remaining_debits(&r)==1,
        Err((next,moved))=>outstanding(&next,value,key) && backing(&next)==backing(&r) &&
            observed_view(&next).contains(observed_view(&r)) &&
            remaining_debits(&next)+(if moved {1nat} else {0nat})==remaining_debits(&r),
    },
{
    match r {
        Retirement::Debit(state)=>{
            if state.2.is_some() {
                match close_with_claim(state,key,Ghost(value)) {
                    Ok(wait)=>Err((Retirement::Drain(wait),true)),
                    Err(back)=>Err((Retirement::Debit(back),false)),
                }
            } else {
                let (p,sole_rights,_)=state;
                match release_admission(p,sole_rights,key) {
                    Ok(v)=>Ok(v),
                    Err(back)=>Err((Retirement::Debit((p,back,None)),false)),
                }
            }
        },
        Retirement::Drain(state)=>match finish_claim(state,key,Ghost(value)) {
            Ok(v)=>Ok(v),
            Err(back)=>Err((Retirement::Drain(back),false)),
        },
    }
}

#[verifier::spinoff_prover]
fn service_retirement<T>(r:Retirement<T>,key:Key,Ghost(value):Ghost<T>,budget:usize)
    ->(out:(Result<T,Retirement<T>>,Ghost<nat>,Ghost<nat>))
    requires outstanding(&r,value,key),
    ensures out.1@+out.2@<=budget,
        match out.0 {
            Ok(v)=>v==value && out.1@==remaining_debits(&r),
            Err(next)=>outstanding(&next,value,key) && backing(&next)==backing(&r) &&
                observed_view(&next).contains(observed_view(&r)) &&
                out.1@+out.2@==budget && remaining_debits(&next)+out.1@==remaining_debits(&r) &&
                budget<remaining_debits(&r)+out.2@,
        },
{
    let mut pending=r;
    let mut used=0usize;
    let ghost mut completed=0nat;
    let ghost mut losses=0nat;
    proof {ThreadView::contains_refl(observed_view(&pending));}
    while used<budget
        invariant used<=budget,used==completed+losses,
            remaining_debits(&pending)+completed==remaining_debits(&r),
            outstanding(&pending,value,key),backing(&pending)==backing(&r),
            observed_view(&pending).contains(observed_view(&r)),
        decreases budget-used,
    {
        let ghost before=observed_view(&pending);
        let (next,progress)=match progress_retirement(pending,key,Ghost(value)) {
            Ok(v)=>return (Ok(v),Ghost(completed+1),Ghost(losses)),
            Err(back)=>back,
        };
        proof {
            ThreadView::contains_trans(observed_view(&next),before,observed_view(&r));
            if progress {completed=completed+1;} else {losses=losses+1;}
        }
        assert(remaining_debits(&next)+completed==remaining_debits(&r));
        pending=next;
        used+=1;
    }
    assert(remaining_debits(&pending)>0) by {
        match &pending {
            Retirement::Debit(_)=>{},
            Retirement::Drain(_)=>{},
        }
    }
    (Err(pending),Ghost(completed),Ghost(losses))
}
}

verus! {
#[verifier::spinoff_prover]
fn retire_node_with_budget<T>(value:T,key:Key,budget:usize)
    ->(out:(Result<T,Retirement<T>>,Ghost<nat>))
    requires size_of::<Allocation<Node<T>>>()>0,
    ensures out.1@<=budget,
        match out.0 {
            Ok(v)=>v==value,
            Err(next)=>outstanding(&next,value,key) && budget<2+out.1@,
        },
{
    let initial=retire_before_claim_drop(value,key);
    let pending=Retirement::Debit(initial);
    assert(remaining_debits(&pending)<=2);
    let (result,_,losses)=service_retirement(pending,key,Ghost(value),budget);
    (result,losses)
}
}
