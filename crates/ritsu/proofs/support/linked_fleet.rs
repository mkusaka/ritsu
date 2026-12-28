// Project the sequence used by the worker proof from the actual
// admission links. Each link owns its typed payload. The movement
// bit stored in the list is required to match that payload's policy.
use super::{LaneEdit,changed,queue_ids,identity,append_ids,remove_ids};
use super::{began,begin_after_callback,ready_with_abort,lane_represents,joined_result,taken_right,Job};
use super::{claimed_local,queue_ticket,take_ticket,Event,cleared_right,owner_retire,fresh as new_rights,
    queue_or_join,dispatch,polling_right};
use super::{Inbox,initial,Action,Fleet,consistent,allowed,evolve,ties,sound,eligible,preserve,held_for_callback,transfer_live};

verus! {
spec fn paired_edit(q:Seq<Job>,after:Seq<Job>,edit:LaneEdit,step:(Job,Action))->bool {
    &&& changed(q,after,edit)
    &&& match edit {
        LaneEdit::Keep=>true,
        LaneEdit::Offer(j)=>step==(j,Action::Admit),
        LaneEdit::Take(i)=>step.0==q[i] && step.1 is Install,
    }
}

spec fn items<F>(q:&AdmissionDeque<(bool,F,u64)>,s:Seq<usize>)->Seq<(bool,F,u64)> {
    s.map(|i:int,id:usize|q.cells[id as int].value.unwrap())
}

spec fn aligned<F>(q:&AdmissionDeque<(bool,F,u64)>,s:Seq<usize>,i:int)->bool {
    q.cells[s[i] as int].value==Some(items(q,s)[i]) &&
    q.cells[s[i] as int].movable==items(q,s)[i].0
}

spec fn realizes<F>(q:&AdmissionDeque<(bool,F,u64)>,s:Seq<usize>,f:Seq<usize>,m:Seq<usize>,w:nat)->bool {
    &&& good(q,s,f,m)
    &&& queue_ids(w,items(q,s)).no_duplicates()
    &&& forall|i:int|0<=i<s.len() ==> #[trigger] aligned(q,s,i)
}

fn start<F>(Ghost(w):Ghost<nat>)->(out:AdmissionDeque<(bool,F,u64)>)
    ensures realizes(&out,Seq::empty(),Seq::empty(),Seq::empty(),w),out.cells.len()==0,
{
    empty()
}

#[verifier::spinoff_prover]
fn enqueue_link<F>(q:&mut AdmissionDeque<(bool,F,u64)>,packet:(bool,F,u64),
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>,Ghost(w):Ghost<nat>)
    requires realizes(old(q),s,f,m,w),old(q).cells.len()<usize::MAX,
        !queue_ids(w,items(old(q),s)).contains(identity(w,packet)),
    ensures ({
        let id=fresh(old(q));
        let t=s.push(id);
        let before=items(old(q),s);
        let after=items(final(q),t);
        &&& realizes(final(q),t,remaining(f),added(s,m,id,packet.0),w)
        &&& after==before.push(packet)
        &&& changed(queue_ids(w,before),queue_ids(w,after),LaneEdit::Offer(identity(w,packet)))
    }),
{
    let movable=packet.0;
    submit(q,packet,movable,Ghost(s),Ghost(f),Ghost(m));
    proof {
        let id=fresh(old(q));
        let t=s.push(id);
        let before=items(old(q),s);
        let after=items(q,t);
        assert forall|i:int|0<=i<t.len() implies #[trigger] aligned(q,t,i)
            && after[i]==before.push(packet)[i] by {
            if i<s.len() {
                assert(t[i]==s[i]);
                assert(aligned(old(q),s,i));
                assert(q.cells[s[i] as int].value==old(q).cells[s[i] as int].value);
                assert(q.cells[s[i] as int].movable==old(q).cells[s[i] as int].movable);
            } else {
                assert(t[i]==id);
                assert(q.cells[id as int].value==Some(packet));
            }
        }
        assert(after =~= before.push(packet)) by {
            assert forall|i:int|0<=i<t.len() implies #[trigger] after[i]==before.push(packet)[i] by {
                assert(aligned(q,t,i));
            }
        }
        append_ids(w,before,packet);
        assert(queue_ids(w,after).no_duplicates());
    }
}
}

// A successful owner pop or thief unlink. The concrete implementation
// supplies the selected index and the mobility of every retained entry.
verus! {
#[verifier::spinoff_prover]
fn take_link<F>(q:&mut AdmissionDeque<(bool,F,u64)>,steal:bool,
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>,Ghost(w):Ghost<nat>)
        ->(out:(bool,F,u64))
    requires realizes(old(q),s,f,m,w),s.len()>0,steal ==> m.len()>0,
    ensures ({
        let k=selection(old(q),s,m,steal);
        let t=s.remove(k);
        let before=items(old(q),s);
        let after=items(final(q),t);
        &&& 0<=k<s.len() && out==before[k]
        &&& !steal ==> k==0
        &&& steal ==> out.0 && forall|i:int|k<i<s.len() ==> !(#[trigger] before[i]).0
        &&& realizes(final(q),t,seq![s[k]]+f,remaining_mobile(old(q),s,m,k),w)
        &&& after==before.remove(k)
        &&& changed(queue_ids(w,before),queue_ids(w,after),LaneEdit::Take(k))
        &&& final(q).movable+(if out.0 {1int} else {0int})==old(q).movable
        &&& !out.0 ==> old(q).movable<old(q).len
    }),
{
    let ghost k=selection(old(q),s,m,steal);
    proof {
        if steal {
            assert(mobile(old(q),s,m,m.len()-1));
            assert(old(q).newest==m[m.len()-1]);
            assert(s.contains(old(q).newest));
            assert(0<=k<s.len() && s[k]==old(q).newest);
        }
        assert(aligned(old(q),s,k));
    }
    let value=receive(q,steal,Ghost(s),Ghost(f),Ghost(m));
    proof {
        let t=s.remove(k);
        let before=items(old(q),s);
        let after=items(q,t);
        assert forall|i:int|0<=i<t.len() implies #[trigger] aligned(q,t,i)
            && after[i]==before.remove(k)[i] by {
            let j=if i<k {i} else {i+1};
            assert(t[i]==s[j]);
            assert(aligned(old(q),s,j));
            assert(q.cells[s[j] as int].value==old(q).cells[s[j] as int].value);
            assert(q.cells[s[j] as int].movable==old(q).cells[s[j] as int].movable);
        }
        assert(after =~= before.remove(k)) by {
            assert forall|i:int|0<=i<t.len() implies #[trigger] after[i]==before.remove(k)[i] by {
                assert(aligned(q,t,i));
            }
        }
        if steal {
            assert forall|i:int|k<i<s.len() implies !(#[trigger] before[i]).0 by {
                assert(aligned(old(q),s,i));
                assert(!old(q).cells[s[i] as int].movable);
            }
        }
        if before[k].0 {
            assert(m.contains(s[k]));
            assert(m.len()>0);
            assert(remaining_mobile(old(q),s,m,k).len()+1==m.len());
        }
        remove_ids(w,before,k);
    }
    value.unwrap()
}
}

verus! {
spec fn carries<F>(q:&AdmissionDeque<(bool,F,u64)>,s:Seq<usize>,f:Seq<usize>,m:Seq<usize>,
        fleet:Fleet,w:nat,live:usize,pending:usize)->bool {
    &&& realizes(q,s,f,m,w) && fleet.workers.contains_key(w)
    &&& q.len<=fleet.workers[w].live && live==fleet.workers[w].live+pending
    &&& queue_ids(w,items(q,s)).to_set()==fleet.workers[w].queued
}

// The thief receives the payload owned by the concrete link itself.
// There is no second queue of cloned or reconstructed jobs.
#[verifier::spinoff_prover]
fn steal_link<F>(q:&mut AdmissionDeque<(bool,F,u64)>,src:&mut usize,dst:&mut usize,returned:usize,
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>,
        Ghost(fleet):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,
        Ghost(cap):Ghost<nat>,Ghost(stale):Ghost<usize>)->(out:(bool,F,u64))
    requires consistent(fleet,cap),w!=d,carries(old(q),s,f,m,fleet,w,*old(src),stale),
        m.len()>0,!fleet.workers[w].closed,fleet.workers.contains_key(d),
        !fleet.workers[d].closed,fleet.workers[d].queued.is_empty(),
        fleet.workers[d].live<cap,*old(dst)==fleet.workers[d].live+returned,
    ensures out.0,*final(src)+1==*old(src),*final(dst)+returned==*old(dst)+1,({
        let k=selection(old(q),s,m,true);
        let j=identity(w,out);
        let after=evolve(fleet,j,Action::Install(d));
        &&& 0<=k<s.len() && out==items(old(q),s)[k]
        &&& paired_edit(queue_ids(w,items(old(q),s)),queue_ids(w,items(final(q),s.remove(k))),
                 LaneEdit::Take(k),(j,Action::Install(d)))
        &&& allowed(fleet,cap,j,Action::Install(d)) && consistent(after,cap)
        &&& held_for_callback(after,j,d)
        &&& carries(final(q),s.remove(k),seq![s[k]]+f,remaining_mobile(old(q),s,m,k),
                    after,w,*final(src),stale)
        &&& after.workers[d].live==*final(dst)
    }),
{
    crate::live::apply_returns(dst,returned);
    let ghost k=selection(old(q),s,m,true);
    let entry=take_link(q,true,Ghost(s),Ghost(f),Ghost(m),Ghost(w));
    proof {
        let j=identity(w,entry);
        let ids=queue_ids(w,items(old(q),s));
        assert(ids[k]==j);
        assert(fleet.workers[w].queued.contains(j));
        assert(ties(fleet,w,j));
        assert(sound(fleet.jobs[j]));
        assert(eligible(fleet.workers[w],fleet.workers[d],j,cap));
        preserve(fleet,cap,j,Action::Install(d));
        remove_ids(w,items(old(q),s),k);
    }
    transfer_live(src,dst);
    entry
}
}

verus! {
#[verifier::spinoff_prover]
fn issue_link<F>(q:&mut AdmissionDeque<(bool,F,u64)>,live:&mut usize,returned:usize,packet:(bool,F,u64),
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>,
        Ghost(fleet):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)->(out:u64)
    requires consistent(fleet,cap),carries(old(q),s,f,m,fleet,w,*old(live),returned),
        old(q).cells.len()<usize::MAX,!fleet.workers[w].closed,fleet.workers[w].live<cap,
        !fleet.jobs.contains_key(identity(w,packet)),
    ensures out==packet.2,*final(live)+returned==*old(live)+1,({
        let id=fresh(old(q));
        let j=identity(w,packet);
        let after=evolve(fleet,j,Action::Admit);
        &&& allowed(fleet,cap,j,Action::Admit) && consistent(after,cap)
        &&& paired_edit(queue_ids(w,items(old(q),s)),queue_ids(w,items(final(q),s.push(id))),
                 LaneEdit::Offer(j),(j,Action::Admit))
        &&& carries(final(q),s.push(id),remaining(f),added(s,m,id,packet.0),after,w,*final(live),0)
        &&& items(final(q),s.push(id))==items(old(q),s).push(packet)
        &&& queue_ids(w,items(final(q),s.push(id))).len()<=cap
        &&& queue_ids(w,items(final(q),s.push(id)))[s.len() as int]==j
    }),
{
    let serial=packet.2;
    let ghost j=identity(w,packet);
    proof {
        assert(ties(fleet,w,j));
        assert(!fleet.workers[w].queued.contains(j));
        let ids=queue_ids(w,items(old(q),s));
        assert(!ids.contains(j));
        ids.lemma_push_to_set_commute(j);
        preserve(fleet,cap,j,Action::Admit);
    }
    crate::live::apply_returns(live,returned);
    crate::live::admit_live(live);
    enqueue_link(q,packet,Ghost(s),Ghost(f),Ghost(m),Ghost(w));
    serial
}

#[verifier::spinoff_prover]
fn owner_link<F>(q:&mut AdmissionDeque<(bool,F,u64)>,live:usize,
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>,
        Ghost(fleet):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(stale):Ghost<usize>)->(out:(bool,F,u64))
    requires consistent(fleet,cap),carries(old(q),s,f,m,fleet,w,live,stale),
        s.len()>0,!fleet.workers[w].closed,
    ensures out==items(old(q),s)[0],({
        let j=identity(w,out);
        let after=evolve(fleet,j,Action::Install(w));
        &&& allowed(fleet,cap,j,Action::Install(w)) && consistent(after,cap)
        &&& paired_edit(queue_ids(w,items(old(q),s)),queue_ids(w,items(final(q),s.remove(0))),
                 LaneEdit::Take(0),(j,Action::Install(w)))
        &&& held_for_callback(after,j,w)
        &&& carries(final(q),s.remove(0),seq![s[0]]+f,remaining_mobile(old(q),s,m,0),
                    after,w,live,stale)
    }),
{
    let entry=take_link(q,false,Ghost(s),Ghost(f),Ghost(m),Ghost(w));
    proof {
        let j=identity(w,entry);
        assert(queue_ids(w,items(old(q),s))[0]==j);
        assert(fleet.workers[w].queued.contains(j));
        assert(ties(fleet,w,j));
        assert(sound(fleet.jobs[j]));
        preserve(fleet,cap,j,Action::Install(w));
        remove_ids(w,items(old(q),s),0);
    }
    entry
}
}

// Construct a concrete empty owner and deliver the very first packet
// to this worker or a thief. The two choices share the same submit.
verus! {
spec fn boot(w:nat,d:nat)->Fleet {
    let workers=Set::<nat>::empty().insert(w).insert(d);
    Fleet{
        workers:Map::new(workers,|k:nat|Inbox{
            worker:k,closed:false,live:0,held:Set::empty(),queued:Set::empty()}),
        jobs:Map::empty(),
    }
}

spec fn installed<F>(w:nat,d:nat,packet:(bool,F,u64))->Fleet {
    let j=identity(w,packet);
    evolve(evolve(boot(w,d),j,Action::Admit),j,Action::Install(d))
}

#[verifier::spinoff_prover]
fn issue_and_claim<F>(packet:(bool,F,u64),steal:bool,Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,
        Ghost(cap):Ghost<nat>)->(out:((bool,F,u64),u64,usize,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> packet.0,
    ensures out.0==packet,out.1==packet.2,
        out.2==(if steal {0usize} else {1usize}),out.3==(if steal {1usize} else {0usize}),
        consistent(installed(w,d,packet),cap),
        held_for_callback(installed(w,d,packet),identity(w,packet),d),
{
    let ghost before=boot(w,d);
    let ghost empty_seq=Seq::<usize>::empty();
    let ghost j=identity(w,packet);
    let ghost admitted=evolve(before,j,Action::Admit);
    let mut q=start::<F>(Ghost(w));
    let mut owner=0usize;
    let mut thief=0usize;
    let ghost id=fresh(&q);
    proof {
        initial(Set::<nat>::empty().insert(w).insert(d),cap);
        assert(consistent(before,cap));
        assert(queue_ids(w,items(&q,empty_seq)).to_set() =~= Set::<super::Job>::empty());
        assert(carries(&q,empty_seq,empty_seq,empty_seq,before,w,owner,0));
    }
    let serial=issue_link(&mut q,&mut owner,0,packet,Ghost(empty_seq),Ghost(empty_seq),
        Ghost(empty_seq),Ghost(before),Ghost(w),Ghost(cap));
    let ghost slots=empty_seq.push(id);
    let ghost free=remaining(empty_seq);
    let ghost movers=added(empty_seq,empty_seq,id,packet.0);
    assert(items(&q,slots)[0]==packet);
    let entry=if steal {
        steal_link(&mut q,&mut owner,&mut thief,0,Ghost(slots),Ghost(free),Ghost(movers),
            Ghost(admitted),Ghost(w),Ghost(d),Ghost(cap),Ghost(0usize))
    } else {
        owner_link(&mut q,owner,Ghost(slots),Ghost(free),Ghost(movers),
            Ghost(admitted),Ghost(w),Ghost(cap),Ghost(0usize))
    };
    assert(q.len==0);
    (entry,serial,owner,thief)
}
}

// A task whose first poll returns its owned input. User code has no
// effects in this client, so no actor can intervene except the real
// abort cut selected in ready_with_abort.
verus! {
#[verifier::spinoff_prover]
proof fn just_installed<T>(packet:(bool,T,u64),w:nat,d:nat)
    ensures installed(w,d,packet).workers.contains_key(d),
        !installed(w,d,packet).workers[d].closed,
        installed(w,d,packet).workers[d].live==1,
        installed(w,d,packet).workers[d].queued.is_empty(),
        !installed(w,d,packet).jobs[identity(w,packet)].aborted,
{
    if d==w {
        let j=identity(w,packet);
        assert(Set::<Job>::empty().insert(j).remove(j) =~= Set::<Job>::empty());
    }
}

#[verifier::spinoff_prover]
fn immediate_join<T,B,O>(packet:(bool,T,u64),steal:bool,wake:B,observer:O,requested:bool,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(u64,Option<B>,Option<B>,Option<O>,Option<T>,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> packet.0,
    ensures out.0==packet.2,out.3==Some(observer),out.4==Some(packet.1),out.5==0,
        if requested {out.1==Some(wake) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(wake)},({
            let j=identity(w,packet);
            let run=began(installed(w,d,packet),j);
            let after=if requested {evolve(run,j,Action::Request)} else {run};
            let done=joined_result(after,j);
            &&& consistent(done,cap) && done.jobs[j].rights==taken_right()
            &&& !allowed(done,cap,j,Action::Release)
        }),
{
    let ghost j=identity(w,packet);
    let ghost active=installed(w,d,packet);
    let (entry,serial,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    let mut worker=Some(None::<B>);
    proof {
        just_installed(packet,w,d);
        assert(super::follows(seq![active],Seq::empty(),cap));
    }
    let ghost cuts=seq![active];
    let ghost events=Seq::<(Job,Action)>::empty();
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(events),
        Ghost(cap),Ghost(j),Ghost(d));
    assert(started.0);
    let ghost run=began(active,j);
    let mut lane=crate::Locked::<(),()>{refusing:false,closed:false,
        live:if steal {thief} else {owner},movable:0,queue:Vec::new(),
        waiter:None,work:false,idle:false};
    proof {
        assert(queue_ids(d,lane.queue@).to_set() =~= Set::<Job>::empty());
        assert(lane_represents(lane,run.workers[d],0));
    }
    let pending=crate::live::Closing::window(0,false);
    let (early,retired,parent,value,drained,asked,reported)=ready_with_abort(
        &mut lane,&mut worker,entry.1,observer,requested,pending,Ghost(0),
        Ghost(run),Ghost(cap),Ghost(j),Ghost(d));
    assert(drained.holds(0) && !asked && reported==Some(lane.live));
    (serial,early,retired,parent,value,lane.live)
}
}

// A pre-poll abort takes the exclusive claim through retirement and
// clean cancellation. In this case the issued task never needs a poll.
verus! {
spec fn cancelled_result(f:Fleet,j:Job,withdrawn:bool)->Fleet {
    let asked=evolve(f,j,Action::Request);
    let released=evolve(claimed_local(asked,j),j,Action::Release);
    let published=evolve(released,j,Action::Local(Event::Wake,cleared_right()));
    if withdrawn {evolve(published,j,Action::Local(Event::Wake,taken_right()))} else {published}
}

#[verifier::spinoff_prover]
proof fn cancel_install(f:Fleet,j:Job,w:nat,cap:nat,withdrawn:bool)
    requires consistent(f,cap),held_for_callback(f,j,w),
    ensures ({
        let cut=claimed_local(evolve(f,j,Action::Request),j);
        let done=cancelled_result(f,j,withdrawn);
        let released=evolve(cut,j,Action::Release);
        &&& consistent(released,cap) && super::released_local(released,j,w)
        &&& released.jobs[j].aborted && released.jobs[j].rights==owner_retire(take_ticket())
        &&& released.workers[w].live+1==f.workers[w].live
        &&& !allowed(cut,cap,j,Action::Local(Event::Begin,polling_right()))
        &&& consistent(done,cap) && done.jobs[j].released
        &&& done.jobs[j].rights==if withdrawn {taken_right()} else {cleared_right()}
        &&& !allowed(done,cap,j,Action::Release)
        &&& done.workers[w].live+1==f.workers[w].live
    }),
{
    let asked=evolve(f,j,Action::Request);
    let queued=evolve(asked,j,Action::Local(Event::Wake,queue_ticket()));
    let cut=claimed_local(asked,j);
    let released=evolve(cut,j,Action::Release);
    let published=evolve(released,j,Action::Local(Event::Wake,cleared_right()));
    preserve(f,cap,j,Action::Request);
    assert(queue_or_join(new_rights(),queue_ticket()));
    preserve(asked,cap,j,Action::Local(Event::Wake,queue_ticket()));
    assert(queue_or_join(queue_ticket(),take_ticket()));
    preserve(queued,cap,j,Action::Local(Event::Wake,take_ticket()));
    assert(dispatch(take_ticket(),Event::Begin,polling_right()));
    assert(ties(cut,w,j));
    super::super::release(cut.workers[w],j,cap);
    preserve(cut,cap,j,Action::Release);
    assert(queue_or_join(owner_retire(take_ticket()),cleared_right()));
    preserve(released,cap,j,Action::Local(Event::Wake,cleared_right()));
    if withdrawn {
        assert(queue_or_join(cleared_right(),taken_right()));
        preserve(published,cap,j,Action::Local(Event::Wake,taken_right()));
    }
}

#[verifier::spinoff_prover]
fn immediate_cancel<T,O>(packet:(bool,T,u64),steal:bool,observer:O,withdrawn:bool,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(T,u64,Option<O>,Option<O>,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> packet.0,
    ensures out.0==packet.1,out.1==packet.2,out.4==0,
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},({
            let j=identity(w,packet);
            let done=cancelled_result(installed(w,d,packet),j,withdrawn);
            &&& consistent(done,cap) && !allowed(done,cap,j,Action::Release)
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
            &&& done.workers[d].live==0
        }),
{
    let ghost active=installed(w,d,packet);
    let ghost j=identity(w,packet);
    let (entry,serial,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    proof {
        just_installed(packet,w,d);
        cancel_install(active,j,d,cap,withdrawn);
    }
    let mut live=if steal {thief} else {owner};
    let window=crate::live::Closing::window(0,false);
    let (body,id,discarded,wake,posted,asked)=crate::live::aborted(
        entry,observer,withdrawn,window,Ghost(0));
    assert(serial==id && !asked);
    let empty=posted.drain(&mut live,Ghost(1));
    assert(empty.holds(0));
    (body,id,discarded,wake,live)
}
}

// RAW_BOX_CLIENT
use vstd::cell::pcell::{PCell,PointsTo as CellPermit};
use vstd::raw_ptr::ptr_ref;

verus! {
// Model the heap owner behind the erased separate task. An initialized
// payload permission is independent of the containing allocation right.
struct Storage<T> {
    ptr:*mut PCell<Option<T>>,
    block:Tracked<RawBox<PCell<Option<T>>>>,
    contents:Tracked<CellPermit<Option<T>>>,
}

impl<T> Storage<T> {
    spec fn owns(&self,value:Option<T>)->bool {
        &&& allocated(self.ptr,&self.block@)
        &&& self.block@.body.value().id()==self.contents@.id()
        &&& *self.contents@.value()==value
    }

    fn create(value:T)->(out:Self)
        ensures out.owns(Some(value)),
    {
        let (cell,contents)=PCell::new(Some(value));
        let (ptr,block)=pack(cell);
        Self{ptr,block,contents}
    }

    // This client transfers a movable value. Destruction in place
    // of a pinned future remains a distinct adapter obligation.
    fn clear(self,Ghost(value):Ghost<T>)->(out:(T,Self))
        requires self.owns(Some(value)),
        ensures out.0==value,out.1.owns(None),out.1.ptr==self.ptr,
    {
        let Tracked(block)=self.block;
        let Tracked(mut contents)=self.contents;
        let cell=ptr_ref(self.ptr as *const PCell<Option<T>>,Tracked(&block.body));
        let prior=cell.replace(Tracked(&mut contents),None);
        (prior.unwrap(),Self{ptr:self.ptr,block:Tracked(block),contents:Tracked(contents)})
    }

    fn reclaim(self)
        requires self.owns(None),
    {
        let cell=consume(self.ptr,self.block);
        assert(cell.id()==self.contents@.id());
    }
}
}

// The linear allocation receipt travels through the production queue,
// while the result slot receives only the extracted value. Reclaiming
// the empty block consumes the sole deallocation capability.
verus! {
#[verifier::spinoff_prover]
fn boxed_result<T,B,O>(value:T,serial:u64,movable:bool,steal:bool,wake:B,observer:O,
        requested:bool,Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(u64,Option<B>,Option<B>,Option<O>,Option<T>,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
    ensures out.0==serial,out.3==Some(observer),out.4==Some(value),out.5==0,
        if requested {out.1==Some(wake) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(wake)},
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let ghost j=identity(w,packet);
    let ghost active=installed(w,d,packet);
    let (entry,join,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    let mut worker=Some(None::<B>);
    proof {
        just_installed(packet,w,d);
        assert(super::follows(seq![active],Seq::empty(),cap));
    }
    let ghost cuts=seq![active];
    let ghost events=Seq::<(Job,Action)>::empty();
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(events),
        Ghost(cap),Ghost(j),Ghost(d));
    assert(started.0);
    let ghost run=began(active,j);
    let mut lane=crate::Locked::<(),()>{refusing:false,closed:false,
        live:if steal {thief} else {owner},movable:0,queue:Vec::new(),
        waiter:None,work:false,idle:false};
    proof {
        assert(queue_ids(d,lane.queue@).to_set() =~= Set::<Job>::empty());
        assert(lane_represents(lane,run.workers[d],0));
    }
    let (result,empty)=entry.1.clear(Ghost(value));
    assert(empty.ptr==address);
    let pending=crate::live::Closing::window(0,false);
    let (early,retired,parent,output,drained,asked,reported)=ready_with_abort(
        &mut lane,&mut worker,result,observer,requested,pending,Ghost(0),
        Ghost(run),Ghost(cap),Ghost(j),Ghost(d));
    assert(drained.holds(0) && !asked && reported==Some(lane.live));
    empty.reclaim();
    (join,early,retired,parent,output,lane.live)
}
}

// RECEIPT_CLIENT
use super::{join,Slot,abort,withdraw_pair,resolve_pair};

verus! {
// Pre-poll cancellation retires the initialized body without running
// user code. The caller receives the unique destruction token. The
// cancellation value is tagged with the original join identity.
#[verifier::spinoff_prover]
fn boxed_cancel<T,O>(value:T,serial:u64,movable:bool,steal:bool,observer:O,withdrawn:bool,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(T,u64,Option<O>,Option<O>,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
    ensures out.0==value,out.1==serial,out.4==0,
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let ghost j=identity(w,packet);
    let ghost active=installed(w,d,packet);
    let (entry,join,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    let mut worker=Some(None::<u64>);
    let mut slot=Slot::<Result<(),u64>,O>::Waiting(Some(observer));
    proof {
        just_installed(packet,w,d);
        cancel_install(active,j,d,cap,withdrawn);
    }
    let requested=abort(Ghost(active),Ghost(cap),Ghost(j),&mut worker);
    assert(requested.is_none());
    let retired=if withdrawn {
        let (prior,old_slot)=withdraw_pair(&mut worker,&mut slot);
        assert(prior.is_none());
        match old_slot {Slot::Waiting(wake)=>wake,_=>{assert(false);None}}
    } else {None};
    let plan=worker_plan(&worker,false);
    assert(plan==Some(false));
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let mut live=if steal {thief} else {owner};
    let (credit,asked)=crate::live::post(false);
    let (stale,signal)=resolve_pair(&mut worker,&mut slot,Err(join));
    assert(stale.is_none());
    let selected=match signal {
        Ok(wake)=>{assert(!withdrawn && slot==Slot::Finished(Err(serial)));wake},
        Err(rejected)=>{assert(withdrawn && rejected==Err(serial));None}
    };
    cleared.reclaim();
    credit.drain(&mut live);
    (token,join,retired,selected,live)
}
}

use super::{delivered,request_across_pending};

verus! {
fn read_active<'a,T>(ptr:*mut PCell<Option<T>>,
        Tracked(block):Tracked<&'a RawBox<PCell<Option<T>>>>,
        Tracked(contents):Tracked<&'a CellPermit<Option<T>>>)->(out:&'a T)
    requires allocated(ptr,block),block.body.value().id()==contents.id(),contents.value().is_some(),
    ensures *out==contents.value().unwrap(),
{
    let cell=ptr_ref(ptr as *const PCell<Option<T>>,Tracked(&block.body));
    cell.borrow(Tracked(contents)).as_ref().unwrap()
}

// Borrow the same allocation in two separate polls. A request may
// already own the second wake or may claim it after Pending. In
// either case the cancellation turn cannot repoll the body.
#[verifier::spinoff_prover]
fn boxed_pending<T,B,O>(value:T,serial:u64,movable:bool,steal:bool,wake:B,observer:O,
        early:bool,next:Option<B>,before:bool,Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(T,Option<B>,Option<B>,Option<O>,usize))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
    ensures match next {
        Some(other)=>out==(value,Some(wake),Some(other),Some(observer),0usize),
        None=>out==(value,None,Some(wake),Some(observer),0usize),
    },
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let ghost j=identity(w,packet);
    let ghost active=installed(w,d,packet);
    let (entry,join,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    let mut worker=Some(None::<B>);
    proof {
        just_installed(packet,w,d);
        assert(super::follows(seq![active],Seq::empty(),cap));
    }
    let ghost cuts=seq![active];
    let ghost events=Seq::<(Job,Action)>::empty();
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(events),
        Ghost(cap),Ghost(j),Ghost(d));
    assert(started.0);
    let seen=read_active(entry.1.ptr,Tracked(entry.1.block.borrow()),Tracked(entry.1.contents.borrow()));
    assert(*seen==value);
    let ghost run=began(active,j);
    let (again,old_wake)=repoll(&mut worker,next,before,Ghost(run),Ghost(j),Ghost(d),Ghost(cap));
    assert(again);
    let second=read_active(entry.1.ptr,Tracked(entry.1.block.borrow()),Tracked(entry.1.contents.borrow()));
    assert(entry.1.ptr==address && *second==value);
    let signal=request_across_pending(&mut worker,early,Ghost(run),Ghost(cap),Ghost(j),Ghost(d));
    let next=worker_plan(&worker,false);
    assert(next==Some(false));
    proof {cancel_install(delivered(run,j,early),j,d,cap,false);}
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let mut live=if steal {thief} else {owner};
    let (credit,asked)=crate::live::post(false);
    let mut slot=Slot::<Result<(),u64>,O>::Waiting(Some(observer));
    let (stale,result)=resolve_pair(&mut worker,&mut slot,Err(join));
    assert(stale.is_none() && slot==Slot::Finished(Err(serial)));
    let parent=match result {Ok(w)=>w,Err(_)=>{assert(false);None}};
    cleared.reclaim();
    credit.drain(&mut live);
    (token,old_wake,signal,parent,live)
}
}

use super::{arm,begin_granted,running_owner,idle_right,notified_right,pending_cut};

verus! {
// An ordinary wake, distinct from a cancellation request, may arrive
// on either side of Pending. Re-entering the next poll restores the
// same fleet while replacing exactly the previous worker registration.
spec fn repeat_cut(f:Fleet,j:Job,early:bool)->Fleet {
    if early {
        let n=evolve(f,j,Action::Local(Event::Wake,notified_right()));
        evolve(n,j,Action::Local(Event::Pending,new_rights()))
    } else {
        evolve(pending_cut(f,j),j,Action::Local(Event::Wake,new_rights()))
    }
}

#[verifier::spinoff_prover]
fn repoll<B>(worker:&mut Option<Option<B>>,next:Option<B>,early:bool,
        Ghost(f):Ghost<Fleet>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(bool,Option<B>))
    requires consistent(f,cap),running_owner(f,j,w),!f.jobs[j].aborted,!f.workers[w].closed,
        old(worker).is_some(),old(worker).unwrap().is_some(),
    ensures match next {
            Some(wake)=>out==(true,old(worker).unwrap()) && *final(worker)==Some(Some(wake)),
            None=>out==(true,None) && *final(worker)==*old(worker),
        },
        consistent(repeat_cut(f,j,early),cap),held_for_callback(repeat_cut(f,j,early),j,w),
        began(repeat_cut(f,j,early),j)==f,
{
    proof {
        if early {
            assert(dispatch(polling_right(),Event::Wake,notified_right()));
            preserve(f,cap,j,Action::Local(Event::Wake,notified_right()));
            let n=evolve(f,j,Action::Local(Event::Wake,notified_right()));
            assert(dispatch(notified_right(),Event::Pending,new_rights()));
            preserve(n,cap,j,Action::Local(Event::Pending,new_rights()));
        } else {
            assert(dispatch(polling_right(),Event::Pending,idle_right()));
            preserve(f,cap,j,Action::Local(Event::Pending,idle_right()));
            assert(dispatch(idle_right(),Event::Wake,new_rights()));
            preserve(pending_cut(f,j),cap,j,Action::Local(Event::Wake,new_rights()));
        }
        let q=repeat_cut(f,j,early);
        begin_granted(q,cap,j,w);
        let second=began(q,j);
        assert(second.jobs[j]==f.jobs[j]);
        assert(second.jobs =~= f.jobs);
    }
    let plan=worker_plan(worker,next.is_none());
    match next {
        Some(wake)=>{assert(plan.is_none());arm(worker,wake)}
        None=>{assert(plan==Some(true));(plan.unwrap(),None)}
    }
}
}

use super::{concurrent,follows,release_to_result,resolve_after_refill,disarm,observe,resolution};

verus! {
// The two histories bracket different callbacks. First the vacancy
// callback may run after a steal. Later the returned seat can admit a
// new job before the original result reaches its own observer.
#[verifier::spinoff_prover]
fn boxed_overlap<T,B,O>(value:T,serial:u64,movable:bool,steal:bool,wake:B,observer:O,
        turns:Vec<(Option<B>,bool)>,busy:bool,requested:bool,count:usize,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(other):Ghost<Job>,
        Ghost(a):Ghost<Seq<Fleet>>,Ghost(b):Ghost<Seq<(Job,Action)>>,
        Ghost(c):Ghost<Seq<Fleet>>,Ghost(e):Ghost<Seq<(Job,Action)>>)
        ->(out:(u64,Option<B>,Option<B>,Option<O>,Option<T>,usize,Vec<Option<B>>))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
        j==identity(w,(movable,(),serial)),
        a.len()==b.len()+1,a[0]==installed(w,d,(movable,(),serial)),
        follows(a,b,cap),forall|i:int|0<=i<b.len() ==> concurrent(j,b[i]),
        !a.last().workers[d].closed,!a.last().jobs[j].aborted,
        count==a.last().workers[d].live,
        c.len()==e.len()+1,c[0]==evolve(if busy {
            evolve(began(a.last(),j),j,Action::Request)
        } else {began(a.last(),j)},j,Action::Release),
        follows(c,e,cap),forall|i:int|0<=i<e.len() ==> #[trigger] super::release_action(c[i],j,e[i]),
        c.last().workers[d].held.contains(other),requested==c.last().jobs[j].aborted,
    ensures requested==(busy || super::requested_during(e,e.len(),j)),
        c[0].workers[d].live+1==count,super::owes_result(c[0],j,d),
        out.0==serial,out.3==Some(observer),out.4==Some(value),out.5+1==count,
        out.6.len()==turns.len(),
        forall|i:int|0<=i<turns.len() ==> #[trigger] out.6@[i]==displaced_route(wake,turns@,i),
        if requested {out.1==Some(last_route(wake,turns@,turns@.len())) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(last_route(wake,turns@,turns@.len()))},({
            let published=evolve(c.last(),j,Action::Local(Event::Wake,resolution(c.last().jobs[j].rights)));
            &&& consistent(published,cap) && !allowed(published,cap,j,Action::Release)
            &&& published.jobs[other]==c.last().jobs[other]
            &&& published.workers[d].held.contains(other)
            &&& ({
                let done=super::joined_after_refill(published,j);
                &&& consistent(done,cap) && done.workers==c.last().workers
                &&& done.jobs[other]==c.last().jobs[other]
                &&& done.jobs[j].rights==taken_right() && done.jobs[j].released
                &&& !allowed(done,cap,j,Action::Release)
                &&& !allowed(done,cap,j,Action::Local(Event::Begin,polling_right()))
            })
        }),
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let (entry,join,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    assert(a[0]==installed(w,d,packet));
    assert(a.last()==a[b.len() as int]);
    let mut worker=Some(None::<B>);
    let started=begin_after_callback(&mut worker,wake,Ghost(a),Ghost(b),Ghost(cap),Ghost(j),Ghost(d));
    assert(started.0);
    let ghost started_poll=began(a.last(),j);
    let first=read_active(entry.1.ptr,Tracked(entry.1.block.borrow()),Tracked(entry.1.contents.borrow()));
    assert(*first==value);
    let log=repeated_reads(&entry.1,&mut worker,turns,Ghost(value),Ghost(wake),
        Ghost(started_poll),Ghost(j),Ghost(d),Ghost(cap));
    let early=if busy {abort(Ghost(started_poll),Ghost(cap),Ghost(j),&mut worker)} else {None};
    let (output,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    proof {
        let run=if busy {evolve(started_poll,j,Action::Request)} else {started_poll};
        preserve(run,cap,j,Action::Release);
        release_to_result(run,cap,j,d);
        assert(c[0].workers[d].live+1==count);
        assert(c.last()==c[e.len() as int]);
        super::wake_interval(c,e,e.len(),j,d,cap);
        assert(requested==(busy || super::requested_during(e,e.len(),j)));
    }
    let mut live=count;
    let (posted,asked)=crate::live::post(false);
    posted.drain(&mut live);
    let signal=if requested && !busy {disarm(&mut worker)} else {early};
    let (retired,parent,mut slot)=resolve_after_refill(&mut worker,output,observer,
        Ghost(c),Ghost(e),Ghost(cap),Ghost(j),Ghost(d),Ghost(other));
    cleared.reclaim();
    let ghost published=evolve(c.last(),j,Action::Local(Event::Wake,resolution(c.last().jobs[j].rights)));
    proof { super::complete_after_refill(published,j,other,cap); }
    let ghost completed=slot;
    let (taken,extra)=observe(&mut slot,None);
    proof {
        let consumed=super::observe_refines_consumption(cleared_right(),completed,None,slot,(taken,extra));
        assert(consumed==super::joined_after_refill(published,j).jobs[j].rights);
    }
    let ghost spent=slot;
    let (again,unused)=observe(&mut slot,None);
    proof {
        let repeated=super::observe_refines_consumption(taken_right(),spent,None,slot,(again,unused));
        assert(repeated==taken_right());
    }
    assert(again==Slot::<T,O>::Taken && slot==Slot::<T,O>::Taken);
    let Slot::Finished(result)=taken else {assert(false);unreachable!()};
    (join,signal,retired,parent,Some(result),live,log)
}
}

use super::{callback_interval,retire_requested};

verus! {
// The source is refilled during a callback and the transferred job is
// cancelled before its first poll. Only its destination loses a seat.
#[verifier::spinoff_prover]
fn boxed_interrupted<T,H,O>(dst:&mut crate::Locked<T,H>,value:T,serial:u64,
        observer:O,withdrawn:bool,Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(other):Ghost<Job>,Ghost(at):Ghost<int>,
        Ghost(a):Ghost<Seq<Fleet>>,Ghost(b):Ghost<Seq<(Job,Action)>>)
        ->(out:(T,u64,Option<O>,Option<O>))
    requires 0<cap<=usize::MAX,w!=d,j==identity(w,(true,(),serial)),j!=other,
        a.len()==b.len()+1,a[0]==installed(w,d,(true,(),serial)),
        follows(a,b,cap),forall|i:int|0<=i<b.len() ==> concurrent(j,b[i]),
        0<=at<b.len(),b[at]==(j,Action::Request),
        a.last().workers.contains_key(w),a.last().workers[w].held.contains(other),
        lane_represents(*old(dst),a.last().workers[d],0),
        old(dst).queue.len()<old(dst).live,!old(dst).closed,
    ensures final(dst).live+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.0==value,out.1==serial,
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},({
            let end=a.last();
            let done=cancelled_result(end,j,withdrawn);
            &&& consistent(done,cap)
            &&& done.jobs[j].released && !allowed(done,cap,j,Action::Release)
            &&& done.jobs[other]==end.jobs[other]
            &&& done.workers[w]==end.workers[w] && done.workers[w].held.contains(other)
            &&& lane_represents(*final(dst),done.workers[d],0)
        }),
{
    let packet=(true,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let (entry,join,owner,thief)=issue_and_claim(packet,true,Ghost(w),Ghost(d),Ghost(cap));
    let ghost end=a.last();
    proof {
        assert(a[0]==installed(w,d,packet));
        assert(end==a[b.len() as int]);
        callback_interval(a,b,cap,b.len(),j,d);
        assert(end.jobs[j].aborted);
        assert(ties(end,w,other));
        let asked=evolve(end,j,Action::Request);
        assert(asked.jobs[j]==end.jobs[j]);
        assert(asked.jobs =~= end.jobs);
        assert(asked==end);
        cancel_install(end,j,d,cap,withdrawn);
    }
    let mut worker=Some(None::<u64>);
    let prior=disarm(&mut worker);
    assert(prior.is_none());
    let plan=worker_plan(&worker,false);
    assert(plan==Some(false));
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let window=crate::live::Closing::window(0,false);
    let out=retire_requested(dst,(true,token,join),observer,withdrawn,window,Ghost(0),Ghost(a),Ghost(b),
        Ghost(cap),Ghost(j),Ghost(d),Ghost(at),Ghost(other));
    proof {
        let released=evolve(claimed_local(end,j),j,Action::Release);
        let done=cancelled_result(end,j,withdrawn);
        assert(done.workers==released.workers);
        assert(done.jobs[other]==released.jobs[other]);
    }
    cleared.reclaim();
    assert(out.4.holds(0) && !out.5 && out.6==Some(dst.live));
    (out.0,out.1,out.2,out.3)
}
}

verus! {
// A capacity-one inbox has either never been used, or owns exactly
// one empty slot. Both admissions must choose index zero.
spec fn unit_slot()->Seq<usize> { seq![0usize] }

#[verifier::spinoff_prover]
fn offer_unit<T>(q:&mut AdmissionDeque<(bool,T,u64)>,live:&mut usize,value:T,serial:u64,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(free):Ghost<Seq<usize>>)->(out:u64)
    requires consistent(f,1),f.workers.contains_key(w),!f.workers[w].closed,
        f.workers[w].live==0,f.workers[w].queued.is_empty(),*old(live)==0,
        !f.jobs.contains_key(identity(w,(false,value,serial))),
        realizes(old(q),Seq::empty(),free,Seq::empty(),w),free.len()==0 || free==unit_slot(),
    ensures out==serial,*final(live)==1,final(q).cells.len()==1,({
        let j=identity(w,(false,value,serial));
        let after=evolve(f,j,Action::Admit);
        &&& allowed(f,1,j,Action::Admit) && consistent(after,1)
        &&& carries(final(q),unit_slot(),Seq::empty(),Seq::empty(),after,w,1,0)
        &&& items(final(q),unit_slot())[0]==(false,value,serial)
    }),
{
    let ghost empty=Seq::<usize>::empty();
    proof {
        assert(queue_ids(w,items(q,empty)).to_set() =~= f.workers[w].queued);
        assert(carries(q,empty,free,empty,f,w,0,0));
        assert(fresh(q)==0);
        assert(remaining(free) =~= empty);
        assert(empty.push(0usize) =~= unit_slot());
    }
    issue_link(q,live,0,(false,value,serial),Ghost(empty),Ghost(free),Ghost(empty),
        Ghost(f),Ghost(w),Ghost(1nat))
}

#[verifier::spinoff_prover]
fn pop_unit<T>(q:&mut AdmissionDeque<(bool,T,u64)>,live:usize,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>)->(out:(bool,T,u64))
    requires consistent(f,1),!f.workers[w].closed,live==1,
        carries(old(q),unit_slot(),Seq::empty(),Seq::empty(),f,w,live,0),
        !items(old(q),unit_slot())[0].0,
    ensures out==items(old(q),unit_slot())[0],
        realizes(final(q),Seq::empty(),unit_slot(),Seq::empty(),w),
        final(q).cells.len()==1,({
            let j=identity(w,out);
            let active=evolve(f,j,Action::Install(w));
            &&& consistent(active,1) && held_for_callback(active,j,w)
        }),
{
    let ghost empty=Seq::<usize>::empty();
    let ghost s=unit_slot();
    proof {
        assert(aligned(q,s,0));
        assert(!q.cells[0].movable);
        assert(remaining_mobile(q,s,empty,0)==empty);
        assert(s.remove(0) =~= empty);
        assert(seq![s[0]]+empty =~= s);
    }
    owner_link(q,live,Ghost(s),Ghost(empty),Ghost(empty),Ghost(f),Ghost(w),Ghost(1nat),Ghost(0usize))
}
}

verus! {
// A constructive overlap case. Reuse a single link while the first
// result is still unpublished. The second packet remains queued throughout
// the old observer's notification and can then be claimed unchanged.
#[verifier::spinoff_prover]
fn reuse_link<T,B,O>(value:T,replacement:T,serial:u64,next:u64,wake:B,observer:O,
        Ghost(w):Ghost<nat>)->(out:(T,T,u64,u64,Option<B>,Option<O>,usize))
    requires serial!=next,
    ensures out==(value,replacement,serial,next,Some(wake),Some(observer),1usize),
{
    let ghost before=boot(w,w);
    let ghost empty=Seq::<usize>::empty();
    let ghost id=unit_slot();
    let ghost j=identity(w,(false,(),serial));
    let ghost other=identity(w,(false,(),next));
    let ghost cap=1nat;
    let mut live=0usize;
    let mut q=start::<T>(Ghost(w));
    proof {
        initial(Set::<nat>::empty().insert(w).insert(w),cap);
        assert(consistent(before,cap));
    }
    let join=offer_unit(&mut q,&mut live,value,serial,Ghost(before),Ghost(w),Ghost(empty));
    let ghost admitted=evolve(before,j,Action::Admit);
    let first=pop_unit(&mut q,live,Ghost(admitted),Ghost(w));
    let ghost active=installed(w,w,(false,(),serial));
    let ghost cuts=seq![active];
    let ghost none=Seq::<(Job,Action)>::empty();
    proof {
        just_installed((false,(),serial),w,w);
        assert(follows(cuts,none,cap));
    }
    let mut worker=Some(None::<B>);
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(none),Ghost(cap),Ghost(j),Ghost(w));
    assert(started.0);
    let ghost run=began(active,j);
    let ghost released=evolve(run,j,Action::Release);
    proof {
        preserve(run,cap,j,Action::Release);
        release_to_result(run,cap,j,w);
        assert(released.workers[w].queued =~= Set::<Job>::empty());
        assert(!released.jobs.contains_key(other));
    }
    let (credit,asked)=crate::live::post(false);
    credit.drain(&mut live);
    let second=offer_unit(&mut q,&mut live,replacement,next,Ghost(released),Ghost(w),Ghost(id));
    let ghost refilled=evolve(released,other,Action::Admit);
    let ghost stale=Action::Local(Event::Wake,notified_right());
    let ghost marked=evolve(refilled,j,stale);
    let ghost states=seq![released,refilled,marked,marked];
    let ghost steps=seq![(other,Action::Admit),(j,stale),(j,stale)];
    proof {
        assert(dispatch(polling_right(),Event::Wake,notified_right()));
        assert(dispatch(notified_right(),Event::Wake,notified_right()));
        assert(refilled.jobs[j].rights==polling_right());
        preserve(refilled,cap,j,stale);
        assert(evolve(marked,j,stale).jobs =~= marked.jobs);
        assert(evolve(marked,j,stale)==marked);
        assert forall|i:int|0<=i<steps.len() implies
            #[trigger] super::release_action(states[i],j,steps[i]) by {
            assert(i==0 || i==1 || i==2);
        }
        assert(follows(states,steps,cap)) by {
            assert forall|i:int|0<=i<steps.len() implies
                allowed(states[i],cap,steps[i].0,steps[i].1)
                && #[trigger] states[i+1]==evolve(states[i],steps[i].0,steps[i].1) by {
                assert(i==0 || i==1 || i==2);
            }
        }
        assert(marked.workers[w].held.contains(other));
    }
    let (retired,parent,mut slot)=resolve_after_refill(&mut worker,first.1,observer,
        Ghost(states),Ghost(steps),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));
    let ghost published=evolve(marked,j,Action::Local(Event::Wake,resolution(notified_right())));
    proof { super::complete_after_refill(published,j,other,cap); }
    let ghost completed=slot;
    let (taken,extra)=observe(&mut slot,None);
    proof {
        let r=published.jobs[j].rights;
        let read=super::observe_refines_consumption(r,completed,None,slot,(taken,extra));
        assert(read==super::early_consumption(r));
        super::early_join(published,j,cap,read);
    }
    let ghost done=super::joined_after_refill(published,j);
    let Slot::Finished(result)=taken else {assert(false);unreachable!()};
    let later=pop_unit(&mut q,live,Ghost(done),Ghost(w));
    assert(q.cells.len()==1 && q.len==0);
    (result,later.1,join,second,retired,parent,live)
}
}

use super::{lane_history,fifo_service,head_claims,grants,trace};

verus! {
spec fn callback_at(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,j:Job,i:int)->bool {
    let after=states[i+1];
    let d=after.jobs[j].owner;
    &&& events[i]==(j,Action::Install(d))
    &&& held_for_callback(after,j,d)
    &&& after.workers[d].held.contains(j)
    &&& !after.workers[d].queued.contains(j)
    &&& forall|other:nat| !(#[trigger] allowed(after,cap,j,Action::Install(other)))
}


#[verifier::spinoff_prover]
proof fn after_claim(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,j:Job,i:int,n:int)
    requires states.len()==events.len()+1,consistent(states[0],cap),follows(states,events,cap),
        0<=i<n<=events.len(),callback_at(states,events,cap,j,i),
    ensures states[n].jobs.contains_key(j),states[n].jobs[j].local,
        states[n].jobs[j].owner==states[i+1].jobs[j].owner,
        !allowed(states[n],cap,j,Action::Admit),
        (forall|w:nat| !(#[trigger] allowed(states[n],cap,j,Action::Install(w)))),
        n<events.len() ==> !callback_at(states,events,cap,j,n),
    decreases n-i,
{
    if i+1<n {
        after_claim(states,events,cap,j,i,n-1);
        let p=n-1;
        let (k,a)=events[p];
        trace(states,events,cap,p as nat);
        assert(states[p+1]==evolve(states[p],k,a));
        super::no_reuse(states[p],cap,k,a,j);
    }
    assert(states[n].jobs.contains_key(j) && states[n].jobs[j].local);
    if n<events.len() {
        assert(allowed(states[n],cap,events[n].0,events[n].1)) by {
            assert(states[n+1]==evolve(states[n],events[n].0,events[n].1));
        }
    }
}

spec fn served_once(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,j:Job,i:int)->bool {
    &&& callback_at(states,events,cap,j,i)
    &&& forall|k:int|0<=k<events.len() && #[trigger] callback_at(states,events,cap,j,k) ==> k==i
    &&& states.last().jobs.contains_key(j)
    &&& states.last().jobs[j].owner==states[i+1].jobs[j].owner
    &&& !allowed(states.last(),cap,j,Action::Admit)
}

#[verifier::spinoff_prover]
proof fn linked_service(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,
        cuts:Seq<Seq<Job>>,edits:Seq<LaneEdit>,j:Job,initial:int)
    requires states.len()==events.len()+1,consistent(states[0],cap),follows(states,events,cap),
        cuts.len()==edits.len()+1,events.len()==edits.len(),
        forall|i:int|0<=i<events.len() ==> paired_edit(cuts[i],#[trigger] cuts[i+1],edits[i],events[i]),
        0<=initial<cuts[0].len()<=cap,cuts[0][initial]==j,head_claims(edits,edits.len())>=cap,
    ensures exists|i:int|0<=i<events.len() && #[trigger] served_once(states,events,cap,j,i),
{
    assert(lane_history(cuts,edits)) by {
        assert forall|i:int|0<=i<edits.len() implies changed(cuts[i],#[trigger] cuts[i+1],edits[i]) by {
            assert(paired_edit(cuts[i],cuts[i+1],edits[i],events[i]));
        }
    }
    fifo_service(cuts,edits,j,initial);
    let i=choose|i:int|0<=i<edits.len() && #[trigger] grants(cuts[i],edits[i],j);
    assert(paired_edit(cuts[i],cuts[i+1],edits[i],events[i]));
    let (k,action)=events[i];
    match edits[i] {
        LaneEdit::Take(at)=>{assert(k==cuts[i][at]);},
        _=>{assert(false);}
    }
    assert(k==j);
    let before=states[i];
    let after=states[i+1];
    trace(states,events,cap,i as nat);
    assert(after==evolve(before,j,action));
    assert(allowed(before,cap,j,action));
    preserve(before,cap,j,action);
    match action {
        Action::Install(d)=>{
            assert(sound(before.jobs[j]));
            assert(before.jobs[j].rights==new_rights());
            assert(held_for_callback(after,j,d));
            assert(after.workers.contains_key(d));
            assert(ties(after,d,j));
            assert(callback_at(states,events,cap,j,i));
        },
        _=>{assert(false);}
    }

    after_claim(states,events,cap,j,i,events.len() as int);
    assert(states.last()==states[events.len() as int]);
    assert forall|k:int|0<=k<events.len() && #[trigger] callback_at(states,events,cap,j,k)
            implies k==i by {
        if k<i {after_claim(states,events,cap,j,k,i);}
        if k>i {after_claim(states,events,cap,j,i,k);}
    }
    assert(served_once(states,events,cap,j,i));
}
}

// The detached Vec also owns cells outside its logical FIFO. At zero
// length prove that the free list covers every cell, including holes
// left by past steals. An empty FIFO alone would not imply this.
verus! {
spec fn cell_ids(n:nat)->Set<usize>
    decreases n,
{
    if n==0 {Set::empty()} else {cell_ids((n-1) as nat).insert((n-1) as usize)}
}

proof fn cell_count(n:nat)
    requires n<=usize::MAX,
    ensures cell_ids(n).len()==n,
        forall|id:usize| #[trigger] cell_ids(n).contains(id) == (id < n),
    decreases n,
{
    if n==0 {
        assert(cell_ids(n) =~= Set::<usize>::empty());
    } else {
        let id=(n-1) as usize;
        cell_count(id as nat);
        assert(!cell_ids(id as nat).contains(id));
        assert(cell_ids(n) =~= cell_ids(id as nat).insert(id));
        assert forall|k:usize| #[trigger] cell_ids(n).contains(k) == (k < n) by {
            assert(cell_ids(id as nat).contains(k)==(k < id));
        }
    }
}

#[verifier::spinoff_prover]
proof fn only_free_cells<T>(q:&AdmissionDeque<T>,free:Seq<usize>)
    requires linked(q,Seq::empty(),free),
    ensures forall|i:int| 0<=i<q.cells.len() ==> (#[trigger] q.cells[i].value).is_none(),
{
    let all=cell_ids(q.cells.len() as nat);
    let available=free.to_set();
    cell_count(q.cells.len() as nat);
    free.unique_seq_to_set();
    assert forall|id:usize| available.contains(id) implies #[trigger] all.contains(id) by {
        let k=choose|k:int| 0<=k<free.len() && free[k]==id;
        assert(vacant(q,free,k));
    }
    assert forall|i:int| 0<=i<q.cells.len() implies (#[trigger] q.cells[i].value).is_none() by {
        let id=i as usize;
        if !available.contains(id) {
            assert(available.insert(id).subset_of(all));
            vstd::set_lib::lemma_len_subset(available.insert(id),all);
            assert(false);
        }
        let k=choose|k:int| 0<=k<free.len() && free[k]==id;
        assert(vacant(q,free,k));
    }
}
}

// Normalize a detached batch to FIFO order with typed moves. The
// consuming destructor may subsequently visit it in any permutation.
verus! {
#[verifier::spinoff_prover]
fn collect_links<F>(q:&mut AdmissionDeque<(bool,F,u64)>,Ghost(ids):Ghost<Seq<usize>>,
        Ghost(holes):Ghost<Seq<usize>>,Ghost(moves):Ghost<Seq<usize>>,Ghost(w):Ghost<nat>)
        ->(out:Vec<(bool,F,u64)>)
    requires realizes(old(q),ids,holes,moves,w),
    ensures out@==items(old(q),ids),final(q).len==0,
        forall|i:int| 0<=i<final(q).cells.len() ==> (#[trigger] final(q).cells[i].value).is_none(),
{
    let mut batch=Vec::new();
    let ghost mut s=ids;
    let ghost mut f=holes;
    let ghost mut m=moves;
    while q.len>0
        invariant realizes(q,s,f,m,w),batch@+items(q,s)==items(old(q),ids),
        decreases s.len(),
    {
        let ghost prior=items(q,s);
        let ghost prefix=batch@;
        let ghost rest=remaining_mobile(q,s,m,0);
        let token=take_link(q,false,Ghost(s),Ghost(f),Ghost(m),Ghost(w));
        batch.push(token);
        proof {
            f=seq![s[0]]+f;
            s=s.remove(0);
            m=rest;
            assert(prior =~= seq![token]+items(q,s));
            assert(batch@+items(q,s) =~= prefix+prior);
        }
    }
    proof {
        assert(s =~= Seq::<usize>::empty());
        only_free_cells(q,f);
        assert(items(q,s) =~= Seq::<(bool,F,u64)>::empty());
        assert(batch@ =~= items(old(q),ids));
    }
    batch
}

#[verifier::spinoff_prover]
fn closed_links<F,H>(lane:&mut crate::Locked<F,H>,q:&mut AdmissionDeque<(bool,F,u64)>,
        order:&Vec<usize>,drains:&Vec<bool>,count:usize,armed:bool,Ghost(run):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>,Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,
        Ghost(m):Ghost<Seq<usize>>)->(out:(Vec<(bool,F,u64)>,bool,Ghost<Fleet>))
    requires consistent(run,cap),run.workers.contains_key(w),realizes(old(q),s,f,m,w),
        super::retiring(*old(lane),items(old(q),s),run.workers[w],count),
        order.len()==s.len(),
        forall|i:int|0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
    ensures out.0.len()==s.len(),out.1==(armed && s.len()>0),
        super::retirement_log(items(old(q),s),order@,out.0@),
        final(lane).live+count+s.len()==old(lane).live,
        consistent(out.2@,cap),out.2@.workers.contains_key(w),out.2@.workers[w].queued.is_empty(),
        super::retiring(*final(lane),Seq::<(bool,F,u64)>::empty(),out.2@.workers[w],0),
        final(q).len==0,
        forall|i:int| 0<=i<final(q).cells.len() ==> (#[trigger] final(q).cells[i].value).is_none(),
{
    let mut batch=collect_links(q,Ghost(s),Ghost(f),Ghost(m),Ghost(w));
    let disposal=super::finish_closed(lane,&mut batch,order,drains,count,armed,Ghost(run),Ghost(w),Ghost(cap));
    assert(batch@ =~= Seq::<(bool,F,u64)>::empty());
    disposal
}
}

use super::{interrupted_poll,poll_action,poll_marks,at_poll,settle_interrupted,settled_cancel};

verus! {
spec fn last_route<B>(initial:B,turns:Seq<(Option<B>,bool)>,n:nat)->B
    decreases n,
{
    if n==0 {initial}
    else {
        match turns[n-1].0 {
            None=>last_route(initial,turns,(n-1) as nat),
            Some(wake)=>wake,
        }
    }
}

spec fn displaced_route<B>(initial:B,turns:Seq<(Option<B>,bool)>,i:int)->Option<B> {
    if turns[i].0.is_some() {Some(last_route(initial,turns,i as nat))} else {None}
}

// Optional replacements are actual owned wakes, not labels. A None turn
// keeps the current worker registration and displaces nothing.
#[verifier::spinoff_prover]
fn repeated_reads<T,B>(store:&Storage<T>,worker:&mut Option<Option<B>>,
        turns:Vec<(Option<B>,bool)>,Ghost(value):Ghost<T>,Ghost(initial):Ghost<B>,
        Ghost(f):Ghost<Fleet>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(log:Vec<Option<B>>)
    requires store.owns(Some(value)),*old(worker)==Some(Some(initial)),
        consistent(f,cap),running_owner(f,j,w),!f.jobs[j].aborted,!f.workers[w].closed,
    ensures *final(worker)==Some(Some(last_route(initial,turns@,turns@.len()))),
        log.len()==turns.len(),
        forall|i:int|0<=i<log.len() ==> #[trigger] log@[i]==displaced_route(initial,turns@,i),
{
    let mut log=Vec::<Option<B>>::new();
    for change in it: turns
        invariant
            it.seq()==turns@,log.len()==it.index(),
            store.owns(Some(value)),
            *worker==Some(Some(last_route(initial,turns@,log.len() as nat))),
            consistent(f,cap),running_owner(f,j,w),!f.jobs[j].aborted,!f.workers[w].closed,
            forall|i:int|0<=i<log.len() ==> #[trigger] log@[i]==displaced_route(initial,turns@,i),
    {
        let ghost before=log@;
        assert(change==turns@[before.len() as int]);
        let (again,prior)=repoll(worker,change.0,change.1,Ghost(f),Ghost(j),Ghost(w),Ghost(cap));
        assert(again);
        let current=read_active(store.ptr,Tracked(store.block.borrow()),Tracked(store.contents.borrow()));
        assert(*current==value);
        log.push(prior);
        proof {
            assert(*worker==Some(Some(last_route(initial,turns@,before.len()+1))));
            assert forall|i:int|0<=i<log.len() implies
                #[trigger] log@[i]==displaced_route(initial,turns@,i) by {
                if i<before.len() {assert(log@[i]==before[i]);}
                else {assert(i==before.len() && log@[i]==prior);}
            }
        }
    }
    log
}

// The same allocation survives ordinary repolls and then an interrupted
// poll. Once aborted and notified, only retirement can claim the body.
#[verifier::spinoff_prover]
fn boxed_poll_history<T,H,B,O>(dst:&mut crate::Locked<T,H>,value:T,serial:u64,
        movable:bool,steal:bool,wake:B,observer:O,withdrawn:bool,turns:Vec<(Option<B>,bool)>,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(idx):Ghost<nat>,
        Ghost(a):Ghost<Seq<Fleet>>,Ghost(b):Ghost<Seq<(Job,Action)>>)
        ->(out:(Option<B>,T,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool,Option<usize>,Vec<Option<B>>))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
        j==identity(w,(movable,(),serial)),a.len()==b.len()+1,idx < b.len(),
        a[0]==began(installed(w,d,(movable,(),serial)),j),
        follows(a,b,cap),forall|i:int|0<=i<b.len() ==> #[trigger] poll_action(a[i],j,b[i].0,b[i].1),
        b[idx as int]==(j,Action::Request),!poll_marks(b,j,idx).requested,
        poll_marks(b,j,b.len()).woken,poll_marks(b,j,b.len()).suspended,
        lane_represents(*old(dst),a.last().workers[d],prior),pending.holds(prior),
    ensures out.0==Some(last_route(wake,turns@,turns@.len())),out.1==value,
        out.8.len()==turns.len(),
        forall|i:int|0<=i<turns.len() ==> #[trigger] out.8@[i]==displaced_route(wake,turns@,i),
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.5.holds(0),!out.5.armed(),out.6==pending.armed(),out.7==Some(final(dst).live),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(serial) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(serial)
        },({
            let done=settled_cancel(a.last(),j,withdrawn);
            &&& consistent(done,cap) && lane_represents(*final(dst),done.workers[d],0)
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
            &&& super::represents(done.jobs[j].rights,out.4)
        }),
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let ghost active=installed(w,d,packet);
    let (entry,join,owner,thief)=issue_and_claim(packet,steal,Ghost(w),Ghost(d),Ghost(cap));
    let ghost cuts=seq![active];
    let ghost events=Seq::<(Job,Action)>::empty();
    let mut worker=Some(None::<B>);
    proof {
        assert(j==identity(w,packet));
        just_installed(packet,w,d);
        assert(follows(cuts,events,cap));
    }
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(events),
        Ghost(cap),Ghost(j),Ghost(d));
    assert(started.0);
    let seen=read_active(entry.1.ptr,Tracked(entry.1.block.borrow()),Tracked(entry.1.contents.borrow()));
    assert(*seen==value);
    proof {
        assert(a[0]==began(active,j));
        assert(a[0].jobs[j].rights==polling_right());
        assert(at_poll(a[0],j,d,poll_marks(b,j,0)));
        assert(a.last()==a[b.len() as int]);
    }
    let log=repeated_reads(&entry.1,&mut worker,turns,Ghost(value),Ghost(wake),
        Ghost(a[0]),Ghost(j),Ghost(d),Ghost(cap));
    let signal=interrupted_poll(&mut worker,Ghost(a),Ghost(b),Ghost(cap),Ghost(j),Ghost(d),Ghost(idx));
    let plan=worker_plan(&worker,false);
    assert(plan==Some(false));
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let out=settle_interrupted(dst,&mut worker,(movable,token,join),observer,withdrawn,
        pending,Ghost(prior),signal,Ghost(a.last()),Ghost(cap),Ghost(j),Ghost(d));
    cleared.reclaim();
    (out.0,out.1,out.2,out.3,out.4,out.5,out.6,out.7,log)
}
}

// Apply the counter cut to an actual free-list cell, even when other
// jobs still have outstanding capacity. The owner immediately removes
// the typed packet and restores the identical free chain.
verus! {
#[verifier::spinoff_prover]
fn linked_refill<T>(q:&mut AdmissionDeque<(bool,T,u64)>,live:&mut usize,returned:usize,
        packet:(bool,T,u64),cap:usize,Ghost(free):Ghost<Seq<usize>>,Ghost(p):Ghost<Fleet>,
        Ghost(w):Ghost<nat>,Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:((bool,T,u64),u64))
    requires consistent(p,cap as nat),*old(live)==cap,
        carries(old(q),Seq::empty(),free,Seq::empty(),p,w,cap,returned),
        0<free.len()<usize::MAX,!p.workers[w].closed,
        !p.jobs.contains_key(identity(w,packet)),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out==(packet,packet.2),*final(live)==scan.3,
        final(q).cells.len()==old(q).cells.len(),fresh(final(q))==fresh(old(q)),({
            let j=identity(w,packet);
            let active=super::refill_install(p,j,w);
            &&& consistent(active,cap as nat) && held_for_callback(active,j,w)
            &&& !active.jobs[j].aborted && !active.workers[w].closed
            &&& carries(final(q),Seq::empty(),free,Seq::empty(),active,w,scan.3,0)
        }),
{
    let ghost none=Seq::<usize>::empty();
    let ghost id=fresh(q);
    let ghost j=identity(w,packet);
    let ghost admitted=evolve(p,j,Action::Admit);
    proof {
        assert(vacant(q,free,0));
        assert(id==free[0]);
        assert(p.workers[w].live<cap);
    }
    let receipt=issue_link(q,live,returned,packet,Ghost(none),Ghost(free),Ghost(none),
        Ghost(p),Ghost(w),Ghost(cap as nat));
    let ghost slots=none.push(id);
    let ghost movers=added(none,none,id,packet.0);
    let ghost rest=remaining(free);
    proof {
        assert(items(old(q),none).len()==0);
        assert(items(q,slots)[0]==packet);
        assert(aligned(q,slots,0));
        assert(remaining_mobile(q,slots,movers,0) =~= none);
        assert(slots.remove(0) =~= none);
        assert(seq![slots[0]]+rest =~= free) by {
            assert forall|i:int|0<=i<free.len() implies #[trigger] free[i]==(seq![slots[0]]+rest)[i] by {
                if i>0 {assert(rest[i-1]==free[i]);}
            }
        }
    }
    let entry=owner_link(q,*live,Ghost(slots),Ghost(rest),Ghost(movers),Ghost(admitted),
        Ghost(w),Ghost(cap as nat),Ghost(0usize));
    assert(carries(q,none,free,none,super::refill_install(p,j,w),w,*live,0));
    (entry,receipt)
}
}

// Cancel a task after the return-funded reuse of a physical free-list
// cell. Use a typed allocation with a unique cell permission and return
// the body to the disposer before consuming its deallocation right.
verus! {
#[verifier::spinoff_prover]
fn boxed_refill<T,B,O>(q:&mut AdmissionDeque<(bool,Storage<T>,u64)>,cap:usize,returned:usize,
        value:T,movable:bool,serial:u64,wake:B,observer:O,early:bool,withdrawn:bool,
        Ghost(free):Ghost<Seq<usize>>,Ghost(p):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:(T,Option<B>,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,usize))
    requires consistent(p,cap as nat),
        carries(old(q),Seq::empty(),free,Seq::empty(),p,w,cap,returned),
        0<free.len()<usize::MAX,!p.workers[w].closed,
        !p.jobs.contains_key(identity(w,(movable,(),serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out.0==value,out.1==Some(wake),out.5+returned==cap,
        final(q).cells.len()==old(q).cells.len(),fresh(final(q))==fresh(old(q)),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(serial) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(serial)
        },({
            let j=identity(w,(movable,(),serial));
            let run=began(super::refill_install(p,j,w),j);
            let done=settled_cancel(delivered(run,j,early),j,withdrawn);
            &&& consistent(done,cap as nat)
            &&& carries(final(q),Seq::empty(),free,Seq::empty(),done,w,out.5,0)
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
        }),
{
    let packet=(movable,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let ghost j=identity(w,packet);
    let ghost active=super::refill_install(p,j,w);
    let mut live=cap;
    let (entry,join)=linked_refill(q,&mut live,returned,packet,cap,
        Ghost(free),Ghost(p),Ghost(w),Ghost(selected),Ghost(scan));
    let mut worker=Some(None::<B>);
    let ghost cuts=seq![active];
    let ghost events=Seq::<(Job,Action)>::empty();
    let started=begin_after_callback(&mut worker,wake,Ghost(cuts),Ghost(events),
        Ghost(cap as nat),Ghost(j),Ghost(w));
    assert(started.0);
    let seen=read_active(entry.1.ptr,Tracked(entry.1.block.borrow()),Tracked(entry.1.contents.borrow()));
    assert(*seen==value && entry.1.ptr==address);
    let ghost run=began(active,j);
    let ghost end=delivered(run,j,early);
    let signal=request_across_pending(&mut worker,early,Ghost(run),Ghost(cap as nat),Ghost(j),Ghost(w));
    assert(worker.is_none());
    let decision=worker_plan(&worker,false);
    assert(decision==Some(false));
    let mut lane=crate::Locked::<T,()>{refusing:false,closed:false,live,
        movable:0,queue:Vec::new(),waiter:None,work:false,idle:false};
    proof {
        let none=Seq::<usize>::empty();
        assert(queue_ids(w,items(q,none)).to_set() =~= Set::<Job>::empty());
        assert(queue_ids(w,lane.queue@).to_set() =~= Set::<Job>::empty());
        assert(lane_represents(lane,end.workers[w],0));
    }
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let pending=crate::live::Closing::window(0,false);
    let (asked,body,removed,result,slot,gate,armed,report)=settle_interrupted(
        &mut lane,&mut worker,(movable,token,join),observer,withdrawn,pending,Ghost(0usize),
        signal,Ghost(end),Ghost(cap as nat),Ghost(j),Ghost(w));
    assert(gate.holds(0) && !armed && report==Some(lane.live));
    proof {
        let done=settled_cancel(end,j,withdrawn);
        let none=Seq::<usize>::empty();
        assert(queue_ids(w,lane.queue@).to_set() =~= Set::<Job>::empty());
        assert(lane_represents(lane,done.workers[w],0));
        assert(carries(q,none,free,none,done,w,lane.live,0));
    }
    cleared.reclaim();
    (body,asked,removed,result,slot,lane.live)
}
}

// Follow a stolen unstarted payload across an arbitrary callback
// history. Closure on the destination does not consume a subsequent
// replacement at the source.
verus! {
#[verifier::spinoff_prover]
fn boxed_callback_close<T,H>(dst:&mut crate::Locked<T,H>,value:T,serial:u64,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(at):Ghost<int>,
        Ghost(a):Ghost<Seq<Fleet>>,Ghost(b):Ghost<Seq<(Job,Action)>>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>)
        ->(out:(T,u64,crate::live::Closing,bool,Option<usize>))
    requires 0<cap<=usize::MAX,w!=d,j==identity(w,(true,(),serial)),
        a[0]==installed(w,d,(true,(),serial)),
        super::counter_history(a,b,cap,d,counts,drains),counts[0]==(1usize,0usize),
        counts.last()==(old(dst).live,prior),pending.holds(prior),
        forall|i:int|0<=i<b.len() ==> concurrent(j,b[i]),
        0<=at<a.len(),a[at].workers[d].closed,a.last().workers.contains_key(w),
        lane_represents(*old(dst),a.last().workers[d],prior),
    ensures out.0==value,out.1==serial,out.2.holds(0),!out.2.armed(),
        out.3==pending.armed(),out.4==Some(final(dst).live),
        final(dst).closed,final(dst).live+prior+1==old(dst).live,
        final(dst).queue@==old(dst).queue@,({
            let retired=evolve(a.last(),j,Action::Release);
            &&& consistent(retired,cap) && !allowed(retired,cap,j,Action::Release)
            &&& lane_represents(*final(dst),retired.workers[d],0)
            &&& retired.workers[w]==a.last().workers[w]
            &&& retired.jobs[j].owner==d && retired.jobs[j].released
            &&& retired.jobs[j].rights==owner_retire(new_rights())
            &&& super::counter_history(a.push(retired),b.push((j,Action::Release)),cap,d,
                    counts.push((final(dst).live,0usize)),drains.push((prior+1) as usize))
        }),
{
    let packet=(true,Storage::create(value),serial);
    let ghost address=packet.1.ptr;
    let (entry,join,owner,thief)=issue_and_claim(packet,true,Ghost(w),Ghost(d),Ghost(cap));
    proof {
        assert(a[0]==installed(w,d,packet));
        assert(counts[0]==(thief,0usize));
        assert(held_for_callback(a[0],j,d));
    }
    let (token,cleared)=entry.1.clear(Ghost(value));
    assert(cleared.ptr==address);
    let (gate,armed,left)=super::append_callback_close(dst,pending,Ghost(prior),Ghost(a),Ghost(b),
        Ghost(cap),Ghost(j),Ghost(d),Ghost(at),Ghost(counts),Ghost(drains));
    proof {
        let retired=evolve(a.last(),j,Action::Release);
        assert(retired.workers[w]==a.last().workers[w]);
    }
    cleared.reclaim();
    (token,join,gate,armed,left)
}
}

// The returned live snapshot belongs to the original release, before
// this job's observer or another thread can refill the lane.
verus! {
#[verifier::spinoff_prover]
fn counted_overlap<T,B,O>(value:T,serial:u64,movable:bool,steal:bool,wake:B,observer:O,
        turns:Vec<(Option<B>,bool)>,busy:bool,requested:bool,count:usize,
        Ghost(w):Ghost<nat>,Ghost(d):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(other):Ghost<Job>,
        Ghost(a):Ghost<Seq<Fleet>>,Ghost(b):Ghost<Seq<(Job,Action)>>,
        Ghost(t):Ghost<super::CounterTrace>)
        ->(out:(u64,Option<B>,Option<B>,Option<O>,Option<T>,usize,Vec<Option<B>>))
    requires 0<cap<=usize::MAX,steal==(w!=d),steal ==> movable,
        j==identity(w,(movable,(),serial)),
        a.len()==b.len()+1,a[0]==installed(w,d,(movable,(),serial)),
        follows(a,b,cap),forall|i:int|0<=i<b.len() ==> concurrent(j,b[i]),
        !a.last().workers[d].closed,!a.last().jobs[j].aborted,
        count==a.last().workers[d].live,
        t.legal(d,cap),t.counts[0].1==0,t.states[0]==evolve(if busy {
            evolve(began(a.last(),j),j,Action::Request)
        } else {began(a.last(),j)},j,Action::Release),
        forall|i:int|0<=i<t.events.len() ==> #[trigger] super::release_action(t.states[i],j,t.events[i]),
        t.end().workers[d].held.contains(other),requested==t.end().jobs[j].aborted,
    ensures out.0==serial,out.3==Some(observer),out.4==Some(value),
        out.5==t.counts[0].0,out.5+1==count,out.6.len()==turns.len(),
        forall|i:int|0<=i<turns.len() ==> #[trigger] out.6@[i]==displaced_route(wake,turns@,i),
        if requested {out.1==Some(last_route(wake,turns@,turns@.len())) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(last_route(wake,turns@,turns@.len()))},({
            let done=super::settle_path(t,j);
            &&& done.legal(d,cap) && done.count()==t.count()
            &&& done.events.len()==t.events.len()+4
            &&& consistent(done.end(),cap) && done.end().workers==t.end().workers
            &&& done.end().workers[d].held.contains(other)
            &&& done.end().jobs[other]==t.end().jobs[other]
            &&& done.end().jobs[j].rights==taken_right()
            &&& !allowed(done.end(),cap,j,Action::Release)
        }),
{
    let result=boxed_overlap(value,serial,movable,steal,wake,observer,turns,busy,requested,count,
        Ghost(w),Ghost(d),Ghost(cap),Ghost(j),Ghost(other),Ghost(a),Ghost(b),Ghost(t.states),Ghost(t.events));
    proof {
        assert(t.states[0].workers[d].live+1==count);
        assert(t.counts[0].0+1==count);
        assert(t.end()==t.states[t.events.len() as int]);
        super::wake_interval(t.states,t.events,t.events.len(),j,d,cap);
        let right=resolution(t.end().jobs[j].rights);
        assert(queue_or_join(t.end().jobs[j].rights,right));
        super::append_wake(t,d,cap,j,right);
        let published=t.wake(j,right);
        super::append_consumption(published,d,cap,j);
    }
    result
}
}

// Start with real zero-initialized pending words, then exchange out
// every remaining return at the closing scan. The final physical
// counts now equal the jobs still owed by the abstract workers.
verus! {
spec fn idle_trace(w:nat,v:nat)->super::CounterTrace {
    super::CounterTrace{states:seq![boot(w,v)],events:Seq::empty(),
        counts:seq![(0usize,0usize)],drains:Seq::empty()}
}

#[verifier::spinoff_prover]
fn flush_lane(live:&mut usize,pending:crate::live::Closing,
        Ghost(t):Ghost<super::CounterTrace>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:crate::live::Closing)
    requires t.legal(w,cap),*old(live)==t.count().0,pending.holds(t.count().1),
    ensures *final(live)==t.end().workers[w].live,*final(live)<=cap,
        out.armed()==pending.armed(),out.holds(0),
{
    proof {
        let k=t.events.len();
        super::counter_prefix(t.states,t.events,cap,w,t.counts,t.drains,k);
        assert(t.end()==t.states[k as int] && t.count()==t.counts[k as int]);
    }
    pending.drain(live,Ghost(t.count().1))
}

#[verifier::spinoff_prover]
fn window_from_boot(steps:Vec<(bool,bool,super::CounterOp)>,first:bool,second:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(w):Ghost<nat>,Ghost(v):Ghost<nat>,Ghost(cap):Ghost<nat>,Ghost(scans):Ghost<Seq<bool>>)
        ->(out:(usize,usize,crate::live::Closing,crate::live::Closing,usize))
    requires w!=v,0<cap<=usize::MAX,states[0]==boot(w,v),
        states.len()==events.len()+1,super::follows(states,events,cap),
        scans.len()==events.len(),steps@==super::cut_ops(states,events,w,scans),
    ensures out.0==states.last().workers[w].live,out.1==states.last().workers[v].live,
        out.0<=cap,out.1<=cap,out.2.holds(0),out.3.holds(0),
        super::flags(out.2,out.3)+out.4==(if first {1nat}else{0nat})+(if second {1nat}else{0nat}),
{
    let mut left=0usize;
    let mut right=0usize;
    let l=crate::live::Closing::window(0,first);
    let r=crate::live::Closing::window(0,second);
    let ghost t=idle_trace(w,v);
    proof {
        initial(Set::<nat>::empty().insert(w).insert(v),cap);
        assert(consistent(boot(w,v),cap));
        super::route_pair(states,events,w,v,cap,scans);
        assert(t.legal(w,cap));
        assert(t.legal(v,cap));
    }
    let (a,b,n,Ghost(x),Ghost(y))=super::replay_fleet(&mut left,&mut right,l,r,steps,
        Ghost(t),Ghost(t),Ghost(states),Ghost(events),Ghost(w),Ghost(v),Ghost(cap));
    assert(y.end()==x.end());
    let p=flush_lane(&mut left,a,Ghost(x),Ghost(w),Ghost(cap));
    let q=flush_lane(&mut right,b,Ghost(y),Ghost(v),Ghost(cap));
    (left,right,p,q,n)
}
}

verus! {
// A nested install reuses the released index before the original
// reservation is returned. Only the retired block may be reclaimed.
#[verifier::spinoff_prover]
fn boxed_abort_reuse<T,H,O>(dst:&mut crate::Locked<T,H>,value:T,replacement:T,
        serial:u64,next:u64,index:usize,free:&mut Vec<usize>,
        ready:&mut super::ReadyCut,tasks:&mut super::VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut super::VecDeque<Option<(usize,u64)>>,
        movable:bool,early:bool,observer:O,withdrawn:bool,pending:crate::live::Closing,
        Ghost(t):Ghost<super::CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:((u64,Storage<T>),T,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool,Ghost<super::CounterTrace>))
    requires old(ready).root,old(ready).worker==w,old(tasks)@.len()+1 < usize::MAX,
        old(tasks)@.len()<old(arrivals)@.len(),serial!=next,
        !old(free)@.contains(index),old(free).len() < usize::MAX,
        j==identity(j.home,(movable,(),serial)),
        super::live_poll(t,cap,w,j,false),!t.end().jobs[j].aborted,
        lane_represents(*old(dst),t.end().workers[w],t.count().1),
        old(dst).live==t.count().0,pending.holds(t.count().1),
    ensures final(free)@==old(free)@,out.0.0==next,out.0.1.owns(Some(replacement)),
        out.1==value,out.5.holds(0),out.6==pending.armed(),
        out.7@.legal(w,cap),out.7@.count()==(final(dst).live,0usize),
        final(dst).live+t.count().1+1==old(dst).live,
        out.7@.end().jobs[j].rights.destroyed==1,out.7@.end().jobs[j].rights.written==1,
        super::represents(out.7@.end().jobs[j].rights,out.4),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(serial) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(serial)
        },
{
    let store=Storage::create(value);
    let ghost address=store.ptr;
    let seen=read_active(store.ptr,Tracked(store.block.borrow()),Tracked(store.contents.borrow()));
    assert(*seen==value);
    let mut slot=None;
    let mut state=super::State::Running;
    let mut control=Some(Some((index,serial)));
    let due=tasks.len();
    let Ghost(requeued)=super::interrupt_requeue(&mut slot,(serial,store),&mut state,tasks,
        index,free,&mut control,early,Ghost(t),Ghost(j),Ghost(w),Ghost(cap));
    assert(tasks@[due as int]==(index,serial));
    let plan=worker_plan(&control,false);
    assert(plan==Some(false));
    let (tag,retiring)=super::claim_cleanup(ready,tasks,misses,arrivals,due,index,
        &mut slot,free,&control,&mut state);
    assert(retiring.ptr==address && tag==serial);
    let (body,cleared)=retiring.clear(Ghost(value));
    assert(cleared.ptr==address);
    super::replace_after_release(&mut slot,free,index,tag,(next,Storage::create(replacement)));
    assert(free@ =~= old(free)@);
    let job=(movable,body,tag);
    assert(j==identity(j.home,job));
    let (_,retired,prior,result,receipt,rest,signal,_)=settle_interrupted(dst,&mut control,job,
        observer,withdrawn,pending,Ghost(t.count().1),None,Ghost(requeued.end()),Ghost(cap),Ghost(j),Ghost(w));
    cleared.reclaim();
    proof {super::append_cancel_sequence(requeued,w,cap,j,withdrawn,dst.live);}
    let survivor=slot.unwrap();
    assert(survivor.1.owns(Some(replacement)));
    (survivor,retired,prior,result,receipt,rest,signal,Ghost(super::cancel_path(requeued,j,withdrawn,dst.live)))
}
}
