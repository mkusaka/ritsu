// Extend the real packed FIFO and mask partition to an arbitrary
// collection of lanes across distinct workers.
#![allow(dead_code)]
include!("../../verus-memory/proofs/index_atomic.rs");
include!("../src/runtime/reply/transfer_steps.rs");
macro_rules! checked_credit {
    (fn transfer_credit<C>($x:ident:&mut C,mut $y:ident:C)->C $body:block)=>{
        verus! {
        fn transfer_credit<C>($x:&mut C,mut $y:C)->(out:C)
            ensures *final($x)==$y,out==*old($x),
        $body
        }
    }
}
transfer_steps!(checked_credit);

verus! {
#[derive(Clone,Copy)]
struct Row { worker:usize, lane:usize }
#[derive(Clone,Copy)]
struct Seat { row:Row, index:u8 }
struct Lane {
    capacity:u8,
    free:u8,
    word:[u8;8],
    phase:Map<u8,Phase>,
}
enum Mode { Staged, Installed, Polling, Discard, Recovering }
struct Job {
    serial:nat,
    mode:Mode,
    aborted:bool,
}

struct Pool {
    rows:Map<Row,Lane>,
    jobs:Map<Seat,Job>,
    issued:Set<nat>,
}

spec fn good(l:Lane)->bool {
    &&& 0<l.capacity<=7
    &&& live_word(l.free,l.word,l.phase)
    &&& forall|k:u8| l.capacity<=k<7 ==> #[trigger] l.phase[k]==Phase::Reserved
}
spec fn configured(p:Pool,s:Seat)->bool {
    p.rows.contains_key(s.row) && s.index<p.rows[s.row].capacity
}
spec fn phase(p:Pool,s:Seat)->Phase {
    p.rows[s.row].phase[s.index]
}
spec fn linked_job(p:Pool,s:Seat)->bool {
    &&& p.jobs.contains_key(s) ==> (
        configured(p,s) && p.issued.contains(p.jobs[s].serial)
        && if p.jobs[s].mode==Mode::Staged {resident(phase(p,s))}
           else {phase(p,s)==Phase::Returned})
    &&& configured(p,s) && resident(phase(p,s)) ==> p.jobs.contains_key(s)
}
spec fn unique(p:Pool,s:Seat,t:Seat)->bool {
    p.jobs.contains_key(s) && p.jobs.contains_key(t)
        && p.jobs[s].serial==p.jobs[t].serial ==> s==t
}
spec fn consistent(p:Pool)->bool {
    &&& forall|r:Row| #[trigger] p.rows.contains_key(r) ==> good(p.rows[r])
    &&& forall|s:Seat| #[trigger] linked_job(p,s)
    &&& forall|s:Seat,t:Seat| #[trigger] unique(p,s,t)
}

proof fn initial_lanes(rows:Map<Row,Lane>)
    requires forall|r:Row| #[trigger] rows.contains_key(r) ==> good(rows[r]),
        forall|s:Seat|rows.contains_key(s.row) && s.index<rows[s.row].capacity ==>
            #[trigger] phase(Pool{rows,jobs:Map::empty(),issued:Set::empty()},s)==Phase::Free,
    ensures consistent(Pool{rows,jobs:Map::empty(),issued:Set::empty()}),
{
    let p=Pool{rows,jobs:Map::empty(),issued:Set::empty()};
    assert forall|s:Seat| #[trigger] linked_job(p,s) by {
        if configured(p,s) {assert(phase(p,s)==Phase::Free);}
    }
}

// At a mask or FIFO cut only one position changes phase. Unchanged
// entries keep their exact identity, even when another lane reuses a bit.
spec fn cut(p:Pool,s:Seat,l:Lane)->Pool {Pool{rows:p.rows.insert(s.row,l),..p}}
spec fn alteration(p:Pool,s:Seat,l:Lane)->bool {
    &&& configured(p,s)
    &&& l.capacity==p.rows[s.row].capacity && good(l)
    &&& forall|k:u8| k<7 && k!=s.index ==> #[trigger] l.phase[k]==p.rows[s.row].phase[k]
}
spec fn jump(a:Phase,b:Phase)->bool {
    ||| a==Phase::Free && b==Phase::Reserved
    ||| a==Phase::Reserved && b==Phase::Returned
    ||| a==Phase::Initialized && b==Phase::Published
    ||| a==Phase::Published && b==Phase::Claimed
    ||| a==Phase::Returned && b==Phase::Free
}
proof fn linear(p:Pool,s:Seat,l:Lane)
    requires consistent(p),alteration(p,s,l),
        jump(phase(p,s),l.phase[s.index]),
        phase(p,s)==Phase::Returned ==> !p.jobs.contains_key(s),
    ensures consistent(cut(p,s,l)),
        l.phase[s.index]==Phase::Free ==> !p.jobs.contains_key(s),
{
    let q=cut(p,s,l);
    assert forall|a:Seat| #[trigger] linked_job(q,a) by {
        assert(linked_job(p,a));
        if a!=s && configured(p,a) {assert(phase(p,a)==phase(q,a));}
    }
    assert forall|a:Seat,b:Seat| #[trigger] unique(q,a,b) by {assert(unique(p,a,b));}
}

spec fn mark(p:Pool,s:Seat,next:Phase)->Lane {
    let l=p.rows[s.row];
    Lane{phase:l.phase.insert(s.index,next),..l}
}
proof fn relabel(p:Pool,s:Seat,next:Phase)
    requires consistent(p),configured(p,s),
        phase(p,s)!=Phase::Published,phase(p,s)!=Phase::Free,
        next!=Phase::Published,next!=Phase::Free,
    ensures alteration(p,s,mark(p,s,next)),
{
    let l=p.rows[s.row];
    preserve(l.free,plain(l.word),l.phase,l.free,plain(l.word),s.index,next);
}

spec fn stage(p:Pool,s:Seat,name:nat)->Pool {
    Pool{rows:p.rows.insert(s.row,mark(p,s,Phase::Initialized)),
        jobs:p.jobs.insert(s,Job{serial:name,mode:Mode::Staged,aborted:false}),
        issued:p.issued.insert(name)}
}
proof fn staging(p:Pool,s:Seat,name:nat)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Reserved,!p.issued.contains(name),
    ensures consistent(stage(p,s,name)),!p.jobs.contains_key(s),
{
    relabel(p,s,Phase::Initialized);
    assert(linked_job(p,s));
    let q=stage(p,s,name);
    assert forall|a:Seat| #[trigger] linked_job(q,a) by {
        assert(linked_job(p,a));
        if a!=s && configured(p,a) {assert(phase(p,a)==phase(q,a));}
    }
    assert forall|a:Seat,b:Seat| #[trigger] unique(q,a,b) by {
        assert(linked_job(p,a));assert(linked_job(p,b));assert(unique(p,a,b));
    }
}

spec fn can_install(p:Pool,s:Seat,t:Seat,rejected:bool)->bool {
    &&& configured(p,s) && configured(p,t)
    &&& if rejected {phase(p,s)==Phase::Initialized && closed(p.rows[s.row].word) && s==t}
        else {phase(p,s)==Phase::Claimed}
    &&& s==t || (s.row.worker!=t.row.worker && phase(p,t)==Phase::Reserved)
}

spec fn install(p:Pool,s:Seat,t:Seat,rejected:bool)->Pool {
    let rows=p.rows.insert(s.row,mark(p,s,Phase::Returned));
    let jobs=if cfg!(duplicate_lease_control) {p.jobs} else {p.jobs.remove(s)};
    let job=Job{mode:if rejected {Mode::Recovering} else {Mode::Installed},..p.jobs[s]};
    Pool{rows:if s==t {rows} else {rows.insert(t.row,mark(p,t,Phase::Returned))},
        jobs:jobs.insert(t,job),..p}
}
proof fn installation(p:Pool,s:Seat,t:Seat,rejected:bool)
    requires consistent(p),can_install(p,s,t,rejected),
    ensures ({
        let q=install(p,s,t,rejected);
        &&& consistent(q) && q.jobs.contains_key(t)
        &&& q.jobs[t].serial==p.jobs[s].serial && q.jobs[t].aborted==p.jobs[s].aborted
        &&& s!=t ==> !q.jobs.contains_key(s) && !p.jobs.contains_key(t)
        &&& phase(q,s)==Phase::Returned && phase(q,t)==Phase::Returned
    }),
{
    assert(linked_job(p,s));assert(linked_job(p,t));
    relabel(p,s,Phase::Returned);
    if s!=t {relabel(p,t,Phase::Returned);}
    let q=install(p,s,t,rejected);
    assert forall|a:Seat| #[trigger] linked_job(q,a) by {
        assert(linked_job(p,a));
        if a!=s && a!=t && configured(p,a) {assert(phase(p,a)==phase(q,a));}
    }
    assert forall|a:Seat,b:Seat| #[trigger] unique(q,a,b) by {
        assert(unique(p,a,b));assert(unique(p,s,b));assert(unique(p,a,s));
    }
}
}

verus! {
enum Operation { Abort, Begin, Suspend, Reject, Destroy, Recover }
spec fn runnable(p:Pool,s:Seat,name:nat,a:Operation)->bool {
    let j=p.jobs[s];
    &&& p.jobs.contains_key(s) && j.serial==name
    &&& match a {
        Operation::Abort=>true,
        Operation::Begin=>j.mode==Mode::Installed && !j.aborted,
        Operation::Reject=>j.mode==Mode::Installed,
        Operation::Suspend=>j.mode==Mode::Polling,
        Operation::Destroy=>phase(p,s)==Phase::Returned && j.mode!=Mode::Recovering,
        Operation::Recover=>phase(p,s)==Phase::Returned && j.mode==Mode::Recovering,
    }
}
spec fn lifecycle(p:Pool,s:Seat,a:Operation)->Pool {
    let j=p.jobs[s];
    Pool{jobs:match a {
        Operation::Abort=>p.jobs.insert(s,Job{aborted:true,..j}),
        Operation::Begin=>p.jobs.insert(s,Job{mode:Mode::Polling,..j}),
        Operation::Reject=>p.jobs.insert(s,Job{mode:Mode::Discard,..j}),
        Operation::Suspend=>p.jobs.insert(s,Job{mode:Mode::Installed,..j}),
        Operation::Destroy | Operation::Recover=>p.jobs.remove(s),
    },..p}
}
proof fn owner_operation(p:Pool,s:Seat,name:nat,a:Operation)
    requires consistent(p),runnable(p,s,name,a),
    ensures ({
        let q=lifecycle(p,s,a);
        &&& consistent(q)
        &&& q.issued.contains(name)
        &&& a==Operation::Destroy || a==Operation::Recover ==> !q.jobs.contains_key(s)
            && forall|k:Seat| #[trigger] q.jobs.contains_key(k) ==> q.jobs[k].serial!=name
        &&& a!=Operation::Destroy && a!=Operation::Recover ==> q.jobs.contains_key(s) && q.jobs[s].serial==name
        &&& a==Operation::Abort || a==Operation::Begin ==> !runnable(q,s,name,Operation::Begin)
        &&& a==Operation::Suspend && p.jobs[s].aborted ==> !runnable(q,s,name,Operation::Begin)
    }),
{
    assert(linked_job(p,s));
    let q=lifecycle(p,s,a);
    assert forall|k:Seat| #[trigger] linked_job(q,k) by {assert(linked_job(p,k));}
    assert forall|x:Seat,y:Seat| #[trigger] unique(q,x,y) by {assert(unique(p,x,y));}
    if a==Operation::Destroy || a==Operation::Recover {
        assert forall|k:Seat| #[trigger] q.jobs.contains_key(k) implies q.jobs[k].serial!=name by {
            assert(unique(p,k,s));
        }
    }
}

// Actual production swap consumes the incoming seat and returns the old
// lease. Neither physical bit is free yet.
fn change_owner(current:&mut Seat,destination:Seat,Ghost(p):Ghost<Pool>)->(out:Seat)
    requires consistent(p),can_install(p,*old(current),destination,false),
        old(current).row.worker!=destination.row.worker,
    ensures out==*old(current),*final(current)==destination,
        ({
            let q=install(p,out,destination,false);
            &&& consistent(q) && !q.jobs.contains_key(out)
            &&& q.jobs[*final(current)].serial==p.jobs[out].serial
            &&& phase(q,out)==Phase::Returned
            &&& !free_bit(q.rows[out.row].free,out.index)
            &&& !free_bit(q.rows[destination.row].free,destination.index)
        }),
{
    proof {installation(p,*current,destination,false);}
    transfer_credit(current,destination)
}

spec fn updated(l:Lane,k:u8,after:Phase,bits:u8,word:[u8;8])->Lane {
    Lane{free:bits,word,phase:l.phase.insert(k,after),..l}
}
proof fn changed_lane(p:Pool,s:Seat,after:Phase,bits:u8,word:[u8;8])
    requires consistent(p),configured(p,s),jump(phase(p,s),after),
        phase(p,s)==Phase::Returned ==> !p.jobs.contains_key(s),
        live_word(bits,word,p.rows[s.row].phase.insert(s.index,after)),
    ensures consistent(cut(p,s,updated(p.rows[s.row],s.index,after,bits,word))),
{
    let l=updated(p.rows[s.row],s.index,after,bits,word);
    assert forall|k:u8| l.capacity<=k<7 implies #[trigger] l.phase[k]==Phase::Reserved by {
        assert(k!=s.index);
    }
    linear(p,s,l);
}

fn reserve_lane(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,seen:u8,
        Ghost(p):Ghost<Pool>,row:Row)->(out:Result<Option<u8>,u8>)
    requires consistent(p),p.rows.contains_key(row),seen<128,
        old(bits).id()==mask.id(),old(bits).value()==p.rows[row].free,
    ensures final(bits).id()==mask.id(),
        match out {
            Ok(Some(k))=>{
                let s=Seat{row,index:k};
                let l=updated(p.rows[row],k,Phase::Reserved,final(bits).value(),p.rows[row].word);
                &&& configured(p,s) && phase(p,s)==Phase::Free && !p.jobs.contains_key(s)
                &&& k==choose_slot(seen).0 && final(bits).value()==choose_slot(seen).1
                &&& consistent(cut(p,s,l))
            },
            _=>final(bits).value()==old(bits).value() && (seen==0 || seen!=old(bits).value()),
        },
{
    let ghost l=p.rows[row];
    let result=reserve_attempt(mask,Tracked(bits),seen,Ghost(l.word),Ghost(l.phase));
    proof {
        if let Ok(Some(k))=result {
            let s=Seat{row,index:k};
            assert(configured(p,s));
            assert(linked_job(p,s));
            changed_lane(p,s,Phase::Reserved,bits.value(),l.word);
        }
    }
    result
}

fn return_lane(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,s:Seat,
        Ghost(p):Ghost<Pool>)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Returned,!p.jobs.contains_key(s),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[s.row].free,
    ensures final(bits).id()==mask.id(),free_bit(final(bits).value(),s.index),
        final(bits).value()==old(bits).value() | (1u8 << s.index),
        consistent(cut(p,s,updated(p.rows[s.row],s.index,Phase::Free,
            final(bits).value(),p.rows[s.row].word))),
{
    let ghost l=p.rows[s.row];
    release_slot(mask,Tracked(bits),s.index,Ghost(l.word),Ghost(l.phase));
    proof {
        assert(l.phase.insert(s.index,Phase::Free)[s.index]==Phase::Free);
        changed_lane(p,s,Phase::Free,bits.value(),l.word);
    }
}
}

verus! {
spec fn changed_word(p:Pool,s:Seat,next:Phase,word:[u8;8])->Pool {
    cut(p,s,updated(p.rows[s.row],s.index,next,p.rows[s.row].free,word))
}

fn publish_lane(queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        s:Seat,seen:[u8;8],local:bool,Ghost(p):Ghost<Pool>,Ghost(before):Ghost<Lane>)
    ->(out:Result<bool,u64>)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Initialized,
        good(before),before.word==seen,before.phase[s.index]==Phase::Initialized,
        closed(seen) ==> closed(p.rows[s.row].word),
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[s.row].word),
    ensures final(word).id()==queue.id(),
        match out {
            Ok(true)=>!closed(p.rows[s.row].word) && exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
                && consistent(changed_word(p,s,Phase::Published,w))
                && contents(w)==contents(seen).push(if local {(s.index+128) as u8} else {s.index}),
            Ok(false)=>final(word).value()==old(word).value()
                && can_install(p,s,s,true) && consistent(install(p,s,s,true))
                && !runnable(install(p,s,s,true),s,p.jobs[s].serial,Operation::Begin),
            Err(actual)=>actual==old(word).value() && actual!=encoded(seen)
                && final(word).value()==old(word).value(),
        },
{
    let ghost l=p.rows[s.row];
    let result=publish_attempt(queue,Tracked(word),seen,s.index,local,
        Ghost((before.free,before.phase)),Ghost(l.word),Ghost(l.free),Ghost(l.phase));
    proof {
        if result==Ok::<bool,u64>(true) {
            let w=choose|w:[u8;8]| #[trigger] encoded(w)==word.value()
                && live_word(l.free,w,l.phase.insert(s.index,Phase::Published))
                && !closed(w) && (local || !blocked(w))
                && contents(w)==contents(l.word).push(if local {(s.index+128) as u8} else {s.index})
                && len(w)==len(l.word)+1;
            changed_lane(p,s,Phase::Published,l.free,w);
        } else if result==Ok::<bool,u64>(false) {
            installation(p,s,s,true);
        }
    }
    result
}

fn claim_lane(queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        row:Row,seen:[u8;8],steal:bool,priority:bool,Ghost(p):Ghost<Pool>)
    ->(out:Result<Option<u8>,u64>)
    requires consistent(p),p.rows.contains_key(row),valid(seen),priority ==> steal,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[row].word),
    ensures final(word).id()==queue.id(),
        match out {
            Ok(Some(k))=>{
                let s=Seat{row,index:k};
                &&& configured(p,s) && p.jobs.contains_key(s)
                &&& phase(p,s)==Phase::Published && seen==p.rows[row].word
                &&& exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
                    && consistent(changed_word(p,s,Phase::Claimed,w))
                    && if priority {matched_oldest(seen,w,k)} else {matched(seen,w,k,steal)}
            },
            _=>final(word).value()==old(word).value(),
        },
{
    let ghost l=p.rows[row];
    let result=if priority {
        oldest_attempt(queue,Tracked(word),seen,Ghost(l.word),Ghost(l.free),Ghost(l.phase))
    } else {
        claim_attempt(queue,Tracked(word),seen,steal,Ghost(l.word),Ghost(l.free),Ghost(l.phase))
    };
    proof {
        if let Ok(Some(k))=result {
            let s=Seat{row,index:k};
            assert(configured(p,s));
            assert(linked_job(p,s));
            let w=choose|w:[u8;8]| #[trigger] encoded(w)==word.value()
                && live_word(l.free,w,l.phase.insert(k,Phase::Claimed))
                && (if priority {matched_oldest(seen,w,k)} else {matched(seen,w,k,steal)})
                && len(w)+1==len(seen);
            changed_lane(p,s,Phase::Claimed,l.free,w);
        }
    }
    result
}

fn seal_lane(queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        row:Row,seen:[u8;8],Ghost(p):Ghost<Pool>,Ghost(before):Ghost<Lane>)
    ->(out:Result<bool,u64>)
    requires consistent(p),p.rows.contains_key(row),good(before),before.word==seen,
        closed(seen) ==> closed(p.rows[row].word),
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[row].word),
    ensures final(word).id()==queue.id(),
        out.is_ok() ==> exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
            && closed(w) && ids(w)==ids(p.rows[row].word)
            && consistent(Pool{rows:p.rows.insert(row,Lane{word:w,..p.rows[row]}),..p}),
        out.is_err() ==> final(word).value()==old(word).value(),
{
    let ghost l=p.rows[row];
    let result=close_attempt(queue,Tracked(word),seen,Ghost((before.free,before.phase)),
        Ghost(l.word),Ghost(l.free),Ghost(l.phase));
    proof {
        if let Ok(changed)=result {
            let w=if changed {
                choose|w:[u8;8]| #[trigger] encoded(w)==word.value()
                    && live_word(l.free,w,l.phase) && closed(w) && ids(w)==ids(l.word)
            } else {l.word};
            let q=Pool{rows:p.rows.insert(row,Lane{word:w,..l}),..p};
            assert forall|s:Seat| #[trigger] linked_job(q,s) by {assert(linked_job(p,s));}
            assert forall|s:Seat,t:Seat| #[trigger] unique(q,s,t) by {assert(unique(p,s,t));}
            assert(consistent(q));
        }
    }
    result
}
}

// No publication before returning the lease in the current row. A
// Pending poll preserves the body's permission and the entire row.
mod lifetime {include!("control.rs");}
mod finish {
use super::lifetime::{Control,Tail,request_after_reuse,drain_relay,finish_relay};
include!("../../verus-async/proofs/remote.rs");
include!("../../verus-async/proofs/shared/receipt.rs");
include!("shared/inline_steps.rs");
include!("shared/inline_exit.rs");
use super::{Pool,Seat,Operation,Mode,Phase,return_lane,owner_operation,
    lifecycle,runnable,consistent,linked_job,phase,cut,updated};
use vstd::atomic::{PAtomicU8, PermissionU8, PAtomicU64, PermissionU64};
use super::{Cut,steps,held_mode,transferred,touches,control_row,closed,encoded,callback_prefix,after_transfer};

verus! {
spec fn reclaimed(p:Pool,s:Seat,bits:u8)->Pool {
    let q=lifecycle(p,s,Operation::Destroy);
    let l=p.rows[s.row];
    cut(q,s,updated(l,s.index,Phase::Free,bits,l.word))
}
fn poll_exit<F,T,B,W>(state:&mut Exit<F,T,B,W>,credit:&mut Option<Seat>,
        poll:Option<Result<Poll<T>,()>>,clean:bool,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(p):Ghost<Pool>,Ghost(s):Ghost<Seat>,Ghost(name):Ghost<nat>)->(out:Poll<()>)
    requires old(state).owns(),old(state).locked,old(state).perm@.value().is_some(),
        old(state).returned.is_none(),old(state).sent.is_none(),old(state).rejected.is_none(),
        *old(credit)==Some(s),consistent(p),runnable(p,s,name,Operation::Destroy),
        poll.is_some() ==> p.jobs[s].mode==Mode::Polling,
        old(bits).id()==mask.id(),old(bits).value()==p.rows[s.row].free,
    ensures final(state).owns(),final(state).body==old(state).body,final(bits).id()==mask.id(),
        if poll==Some(Ok(Poll::<T>::Pending)) {
            &&& out==Poll::<()>::Pending
            &&& *final(credit)==*old(credit) && *final(state)==(Exit{locked:false,..*old(state)})
            &&& *final(bits)==*old(bits) && consistent(lifecycle(p,s,Operation::Suspend))
            &&& lifecycle(p,s,Operation::Suspend).jobs[s].serial==name
        } else {
            let q=reclaimed(p,s,final(bits).value());
            &&& consistent(q) && phase(q,s)==Phase::Free && !q.jobs.contains_key(s)
            &&& out==Poll::Ready(()) && final(credit).is_none()
            &&& final(bits).value()==old(bits).value() | (1u8 << s.index)
            &&& final(state).perm@.value().is_none() && !final(state).locked
            &&& final(state).returned==Some(s.index as usize)
            &&& final(state).worker.is_none() && final(state).sent.is_some()
            &&& final(state).sent.unwrap().0==match old(state).worker {Some(w)=>w,None=>None}
            &&& finished(old(state).slot,if clean {answer(poll)} else {Err(())},
                    final(state).slot,final(state).sent.unwrap().1)
            &&& final(state).rejected==if clean {None} else {Some(answer(poll))}
        },
{
    proof {
        assert(linked_job(p,s));
        owner_operation(p,s,name,Operation::Destroy);
        if poll.is_some() {owner_operation(p,s,name,Operation::Suspend);}
    }
    let permission=Tracked(bits);
    let destroyed=Ghost(lifecycle(p,s,Operation::Destroy));
    exit_steps!(credit,poll,(),
        destroy:state.destroy(clean),unlock:state.unlock(credit.is_some()),
        release:|c| {
            state.release(c.index as usize);
            return_lane(mask,permission,c,destroyed);
        },
        resolve:|r| state.publish(r),
        discard:|v| state.dispose(v),
    )
}
}

verus! {
#[verifier::spinoff_prover]
fn reject_callback<F,T,B,W>(job:(Seat,Ghost<nat>,Exit<F,T,B,W>),clean:bool,
        control:&PAtomicU64,Tracked(word):Tracked<&PermissionU64>,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(states):Ghost<Seq<Pool>>,Ghost(events):Ghost<Seq<Cut>>,Ghost(i):Ghost<int>)
        ->(out:Exit<F,T,B,W>)
    requires job.2.owns(),job.2.locked,job.2.perm@.value().is_some(),
        job.2.returned.is_none(),job.2.sent.is_none(),job.2.rejected.is_none(),
        states.len()==events.len()+1,steps(states,events),
        consistent(states[0]),transferred(states[0],job.0,job.1@),
        forall|k:int|0<=k<events.len() ==> !touches(#[trigger] events[k],job.0),
        0<=i<states.len(),closed(states[i].rows[control_row(job.0)].word),
        word.id()==control.id(),
        word.value()==encoded(states[events.len() as int].rows[control_row(job.0)].word),
        old(bits).id()==mask.id(),old(bits).value()==states[events.len() as int].rows[job.0.row].free,
    ensures out.owns(),out.body==job.2.body,out.perm@.value().is_none(),
        !out.locked,out.returned==Some(job.0.index as usize),out.worker.is_none(),
        out.sent.is_some(),finished(job.2.slot,Err(()),out.slot,out.sent.unwrap().1),
        out.rejected.is_none()==clean,final(bits).id()==mask.id(),
        ({
            let p=lifecycle(states[events.len() as int],job.0,Operation::Reject);
            let q=reclaimed(p,job.0,final(bits).value());
            &&& consistent(q) && phase(q,job.0)==Phase::Free && !q.jobs.contains_key(job.0)
            &&& q.issued.contains(job.1@)
            &&& forall|a:Seat| #[trigger] q.jobs.contains_key(a) ==> q.jobs[a].serial!=job.1@
        }),
{
    let ghost last=states[events.len() as int];
    let ghost seat=job.0;
    let ghost name=job.1@;
    let ghost rejected=lifecycle(last,seat,Operation::Reject);
    proof {
        callback_prefix(states,events,seat,name,Mode::Installed,events.len());
        assert(closed(last.rows[control_row(seat)].word));
        assert(linked_job(last,seat));
        owner_operation(last,seat,name,Operation::Reject);
        owner_operation(rejected,seat,name,Operation::Destroy);
    }
    let rejected_job=after_transfer(job,control,Tracked(word),Ghost(true),Ghost(states),Ghost(events));
    let (held,_,mut exit)=rejected_job.err().unwrap().unwrap();
    let mut credit=Some(held);
    let done=poll_exit(&mut exit,&mut credit,None,clean && !cfg!(fail_clean_cancel_control),
        mask,Tracked(bits),Ghost(rejected),Ghost(seat),Ghost(name));
    assert(done==Poll::Ready(()) && credit.is_none());
    assert(exit.rejected.is_none()==clean);
    exit
}

#[verifier::spinoff_prover]
fn suspend_aborted<F,T,B,W>(mut exit:Exit<F,T,B,W>,seat:Seat,Ghost(name):Ghost<nat>,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(states):Ghost<Seq<Pool>>,Ghost(events):Ghost<Seq<Cut>>,Ghost(i):Ghost<int>)
        ->(out:(Exit<F,T,B,W>,Option<Seat>,Option<B>))
    requires exit.owns(),exit.locked,exit.perm@.value().is_some(),
        exit.returned.is_none(),exit.sent.is_none(),exit.rejected.is_none(),
        exit.worker.is_some(),exit.worker.unwrap().is_some(),
        states.len()==events.len()+1,steps(states,events),
        consistent(states[0]),held_mode(states[0],seat,name,Mode::Polling),
        forall|k:int|0<=k<events.len() ==> !touches(#[trigger] events[k],seat),
        0<=i<events.len(),events[i]==Cut::Worker(seat,name,Operation::Abort),
        old(bits).id()==mask.id(),old(bits).value()==states[events.len() as int].rows[seat.row].free,
    ensures *final(bits)==*old(bits),out.1==Some(seat),out.2==exit.worker.unwrap(),
        out.0==(Exit{locked:false,worker:None,..exit}),
        ({
            let p=lifecycle(states[events.len() as int],seat,Operation::Suspend);
            &&& consistent(p) && transferred(p,seat,name) && p.jobs[seat].aborted
            &&& !runnable(p,seat,name,Operation::Begin)
            &&& runnable(p,seat,name,Operation::Destroy)
        }),
{
    let ghost last=states[events.len() as int];
    proof {
        callback_prefix(states,events,seat,name,Mode::Polling,events.len());
        assert(super::follows(states[i],states[i+1],events[i]));
        assert(states[i+1].jobs[seat].aborted);
        assert(last.jobs[seat].aborted);
        assert(linked_job(last,seat));
        owner_operation(last,seat,name,Operation::Suspend);
    }
    let selected=disarm(&mut exit.worker);
    let repeated=disarm(&mut exit.worker);
    assert(repeated.is_none());
    let mut credit=Some(seat);
    let poll=Some(Ok(Poll::<T>::Pending));
    let pending=poll_exit(&mut exit,&mut credit,poll,true,mask,Tracked(bits),
        Ghost(last),Ghost(seat),Ghost(name));
    assert(pending==Poll::<()>::Pending);
    (exit,credit,if cfg!(miss_abort_wake_control) {repeated} else {selected})
}

#[verifier::spinoff_prover]
fn cancel_turn<F,T,B,W,H>(mut exit:Exit<F,T,B,W>,mut credit:Option<Seat>,handle:H,
        clean:bool,same:bool,mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(seat):Ghost<Seat>,
        Ghost(parent):Ghost<Option<W>>)->(out:(Exit<F,T,B,W>,H,Result<T,()>))
    requires consistent(p),transferred(p,seat,name),p.jobs[seat].aborted,
        exit.owns(),!exit.locked,exit.perm@.value().is_some(),exit.worker.is_none(),
        exit.returned.is_none(),exit.sent.is_none(),exit.rejected.is_none(),
        exit.slot==Slot::<Result<T,()>,W>::Waiting(parent),credit==Some(seat),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[seat.row].free,
    ensures out.0.owns(),out.0.body==exit.body,out.0.perm@.value().is_none(),
        out.0.returned==Some(seat.index as usize),!out.0.locked,out.0.worker.is_none(),
        out.0.slot==Slot::<Result<T,()>,W>::Taken,out.0.sent==Some((None,Ok(parent))),
        out.0.rejected.is_none()==clean,out.1==handle,out.2==Err(()),
        final(bits).id()==mask.id(),super::retired_serial(reclaimed(p,seat,final(bits).value()),name),
        final(bits).value()==old(bits).value() | (1u8 << seat.index),
        consistent(reclaimed(p,seat,final(bits).value())),
{
    proof {
        assert(linked_job(p,seat));
        assert(!runnable(p,seat,name,Operation::Begin));
        owner_operation(p,seat,name,Operation::Destroy);
    }
    if cfg!(rearm_cancelled_control) {exit.worker=Some(None);}
    let plan=worker_plan(&exit.worker,same);
    assert(plan==Some(false));
    let Some(false)=plan else {unreachable!()};
    // Entry to this client supplies the owner's successful try_lock.
    exit.locked=true;
    let done=poll_exit(&mut exit,&mut credit,None,clean,mask,Tracked(bits),
        Ghost(p),Ghost(seat),Ghost(name));
    assert(done==Poll::Ready(()) && credit.is_none());
    let mut receipt=Some(handle);
    let (prior,unused)=observe(&mut exit.slot,None);
    let owner=release_receipt(&mut receipt,&prior).unwrap();
    assert(receipt.is_none() && unused.is_none());
    let Slot::Finished(result)=prior else {unreachable!()};
    (exit,owner,result)
}

proof fn singleton_credit(bits:u8,k:u8)
    requires k<7,bits==(0u8 | (1u8<<k)),
    ensures 0<bits<128,super::choose_slot(bits)==(k,0u8),bits==(1u8<<k),
{
    assert(0<bits<128 && bits==(1u8<<k)) by(bit_vector) requires k<7,bits==(0u8 | (1u8<<k));
    super::selection(bits);
    let i=super::choose_slot(bits).0;
    let rest=super::choose_slot(bits).1;
    assert(i==k && rest==0) by(bit_vector)
        requires i<7,k<7,bits==(0u8 | (1u8<<k)),
            rest & (1u8<<i)==0,rest | (1u8<<i)==bits;
}

#[verifier::spinoff_prover]
fn cancel_reuse<F,T,B,W,H,G>(exit:Exit<F,T,B,W>,seat:Seat,handle:H,
        clean:bool,same:bool,mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        cells:&mut Vec<super::AtomicSlot<(Seat,Ghost<nat>,super::Submission<(Control,G)>)>>,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,future:G,local:bool,
        old_owner:Control,replacement:Control,compact:usize,upgrade:bool,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(fresh):Ghost<nat>,
        Ghost(parent):Ghost<Option<W>>)
        ->(out:(Exit<F,T,B,W>,H,Result<T,()>,Option<G>,usize,Ghost<Pool>))
    requires consistent(p),transferred(p,seat,name),p.jobs[seat].aborted,
        exit.owns(),!exit.locked,exit.perm@.value().is_some(),exit.worker.is_none(),
        exit.returned.is_none(),exit.sent.is_none(),exit.rejected.is_none(),
        exit.slot==Slot::<Result<T,()>,W>::Waiting(parent),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[seat.row].free,old(bits).value()==0,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[seat.row].word),
        !p.issued.contains(fresh),name<=u64::MAX,fresh<=u64::MAX,
        old_owner.live(name as u64,1),replacement.live(fresh as u64,0),0<compact<usize::MAX,
        seat.row.lane as int*7+p.rows[seat.row].capacity<=old(cells)@.len(),
        ({
            let i=seat.row.lane as int*7+seat.index;
            i<old(cells)@.len() ==> old(cells)@[i].wf() && old(cells)@[i].value().is_none()
        }),
    ensures out.0.owns(),out.0.perm@.value().is_none(),out.0.worker.is_none(),
        out.0.slot==Slot::<Result<T,()>,W>::Taken,out.1==handle,out.2==Err(()),
        out.4==seat.row.lane as int*7+seat.index,name!=fresh,
        consistent(out.5@),super::retired_serial(out.5@,name),super::excluded(out.5@,name),
        out.5@.rows[seat.row].free==final(bits).value(),
        encoded(out.5@.rows[seat.row].word)==final(word).value(),
        closed(p.rows[seat.row].word) ==> super::retired_serial(out.5@,fresh),
        !closed(p.rows[seat.row].word) ==> out.5@.jobs.contains_key(seat)
            && out.5@.jobs[seat].serial==fresh,
        final(bits).id()==mask.id(),final(word).id()==queue.id(),
        final(cells)@.len()==old(cells)@.len(),final(cells)@[out.4 as int].wf(),
        if closed(p.rows[seat.row].word) {
            &&& out.3==Some(future) && final(cells)@[out.4 as int].value().is_none()
            &&& final(word).value()==old(word).value() && final(bits).value()==(1u8<<seat.index)
        } else {
            &&& out.3.is_none() && final(bits).value()==0
            &&& final(cells)@[out.4 as int].value()==Some((seat,Ghost(fresh),
                super::Submission{body:Some((replacement,future)),worker:Some(None)}))
        },
{
    let (done,owner,answer)=cancel_turn(exit,Some(seat),handle,clean,same,
        mask,Tracked(&mut *bits),Ghost(p),Ghost(name),Ghost(seat),Ghost(parent));
    let marker=old_owner.identity(Ghost(name as u64),1);
    let (target,relay)=drain_relay(old_owner,marker,1,compact,upgrade);
    let tail=Tail::drain(target,Ghost(name as u64));
    let ghost q=reclaimed(p,seat,bits.value());
    proof {
        assert(linked_job(p,seat));
        assert(super::good(p.rows[seat.row]));
        assert(seat.index<7);
        singleton_credit(bits.value(),seat.index);
        assert(q.rows[seat.row].free==bits.value());
        assert(q.rows[seat.row].word==p.rows[seat.row].word);
    }
    let (next,rejected,position,Ghost(after))=super::reserve_replacement(cells,seat.row,
        (replacement,future),queue,Tracked(word),
        mask,Tracked(bits),local,Ghost(q),Ghost(fresh),Ghost(name));
    assert(next==seat);
    proof {super::exclude_retired(after,name);}
    finish_relay(relay,compact);
    let (spent,callback)=request_after_reuse(tail,Ghost(name as u64));
    assert(spent!=fresh && callback.is_none());
    let recovered=match rejected {
        Some((control,body))=>{
            let marker=control.identity(Ghost(fresh as u64),0);
            let freed=control.retire(marker,0,false,false,0);
            assert(freed==fresh);
            Some(body)
        },
        None=>None,
    };
    (done,owner,answer,recovered,position,Ghost(after))
}

// A vacancy callback can synchronously submit before the old receipt
// is published. Use the actual exit sequence with a nonempty release hook.
#[verifier::spinoff_prover]
fn publish_in_gap<F,T,B,W,G>(state:&mut Exit<F,T,B,W>,seat:Seat,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        cells:&mut Vec<super::AtomicSlot<(Seat,Ghost<nat>,super::Submission<G>)>>,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,body:&mut Option<G>,local:bool,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(fresh):Ghost<nat>,
        Ghost(parent):Ghost<Option<W>>)
    requires consistent(p),transferred(p,seat,name),p.jobs[seat].aborted,
        old(state).owns(),!old(state).locked,old(state).perm@.value().is_none(),
        old(state).worker.is_none(),old(state).returned.is_none(),
        old(state).sent.is_none(),old(state).rejected.is_none(),
        old(state).slot==Slot::<Result<T,()>,W>::Waiting(parent),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[seat.row].free,old(bits).value()==0,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[seat.row].word),
        !p.issued.contains(fresh),old(body).is_some(),
        seat.row.lane as int*7+p.rows[seat.row].capacity<=old(cells)@.len(),
        ({
            let i=seat.row.lane as int*7+seat.index;
            i<old(cells)@.len() ==> old(cells)@[i].wf() && old(cells)@[i].value().is_none()
        }),
    ensures *final(state)==(Exit{returned:Some(seat.index as usize),..*old(state)}),
        final(bits).id()==mask.id(),final(word).id()==queue.id(),
        final(cells)@.len()==old(cells)@.len(),name!=fresh,
        ({
            let i=seat.row.lane as int*7+seat.index;
            if closed(p.rows[seat.row].word) {
                &&& *final(body)==*old(body) && final(cells)@[i].value().is_none()
                &&& final(word).value()==old(word).value() && final(bits).value()==(1u8<<seat.index)
            } else {
                &&& final(body).is_none() && final(bits).value()==0
                &&& final(cells)@[i].value()==Some((seat,Ghost(fresh),
                    super::Submission{body:*old(body),worker:Some(None)}))
            }
        }),
{
    proof {
        assert(linked_job(p,seat));
        assert(super::good(p.rows[seat.row]));
        assert(seat.index<7);
        owner_operation(p,seat,name,Operation::Destroy);
    }
    state.release(seat.index as usize);
    return_lane(mask,Tracked(&mut *bits),seat,Ghost(lifecycle(p,seat,Operation::Destroy)));
    let ghost q=reclaimed(p,seat,bits.value());
    proof {
        singleton_credit(bits.value(),seat.index);
        assert(q.rows[seat.row].free==bits.value());
        assert(q.rows[seat.row].word==p.rows[seat.row].word);
        assert(super::retired_serial(q,name));
    }
    if cfg!(early_receipt_control) {state.publish(Err(()));}
    let (next,rejected,_,Ghost(after))=super::reserve_replacement(cells,seat.row,
        body.take().unwrap(),queue,Tracked(word),mask,Tracked(bits),local,
        Ghost(q),Ghost(fresh),Ghost(name));
    assert(next==seat);
    assert(state.sent.is_none());
    assert(super::retired_serial(after,name));
    *body=rejected;
}

#[verifier::spinoff_prover]
fn callback_reuse<F,T,B,W,G>(state:&mut Exit<F,T,B,W>,seat:Seat,clean:bool,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        cells:&mut Vec<super::AtomicSlot<(Seat,Ghost<nat>,super::Submission<G>)>>,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,body:&mut Option<G>,local:bool,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(fresh):Ghost<nat>,
        Ghost(parent):Ghost<Option<W>>)->(out:Poll<()>)
    requires consistent(p),transferred(p,seat,name),p.jobs[seat].aborted,
        old(state).owns(),old(state).locked,old(state).perm@.value().is_some(),
        old(state).worker.is_none(),old(state).returned.is_none(),
        old(state).sent.is_none(),old(state).rejected.is_none(),
        old(state).slot==Slot::<Result<T,()>,W>::Waiting(parent),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[seat.row].free,old(bits).value()==0,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[seat.row].word),
        !p.issued.contains(fresh),old(body).is_some(),
        seat.row.lane as int*7+p.rows[seat.row].capacity<=old(cells)@.len(),
        ({
            let i=seat.row.lane as int*7+seat.index;
            i<old(cells)@.len() ==> old(cells)@[i].wf() && old(cells)@[i].value().is_none()
        }),
    ensures out==Poll::Ready(()),final(state).owns(),final(state).perm@.value().is_none(),
        !final(state).locked,final(state).returned==Some(seat.index as usize),
        final(state).slot==Slot::<Result<T,()>,W>::Finished(Err(())),final(state).sent==Some((None,Ok(parent))),
        final(state).rejected.is_none()==clean,final(state).worker.is_none(),
        final(bits).id()==mask.id(),final(word).id()==queue.id(),
        final(cells)@.len()==old(cells)@.len(),name!=fresh,
        ({
            let i=seat.row.lane as int*7+seat.index;
            if closed(p.rows[seat.row].word) {
                &&& *final(body)==*old(body) && final(cells)@[i].value().is_none()
                &&& final(word).value()==old(word).value() && final(bits).value()==(1u8<<seat.index)
            } else {
                &&& final(body).is_none() && final(bits).value()==0
                &&& final(cells)@[i].value()==Some((seat,Ghost(fresh),
                    super::Submission{body:*old(body),worker:Some(None)}))
            }
        }),
{
    proof {
        assert(linked_job(p,seat));
        assert(super::good(p.rows[seat.row]));
        assert(seat.index<7);
        owner_operation(p,seat,name,Operation::Destroy);
    }
    let mut credit=Some(seat);
    let poll=None::<Result<Poll<T>,()>>;
    let permission=Tracked(bits);
    let queue_word=Tracked(word);
    let prior=Ghost(p);
    let retired=Ghost(name);
    let next=Ghost(fresh);
    let observer=Ghost(parent);
    exit_steps!(&mut credit,poll,(),
        destroy:state.destroy(clean),unlock:state.unlock(credit.is_some()),
        release:|c| publish_in_gap(state,c,mask,permission,cells,queue,queue_word,
            body,local,prior,retired,next,observer),
        resolve:|r| state.publish(r),
        discard:|v| state.dispose(v),
    )
}

#[verifier::spinoff_prover]
fn suspend_then_cancel<F,T,B,W,H>(exit:Exit<F,T,B,W>,seat:Seat,handle:H,
        clean:bool,same:bool,mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(name):Ghost<nat>,Ghost(parent):Ghost<Option<W>>,
        Ghost(states):Ghost<Seq<Pool>>,Ghost(events):Ghost<Seq<Cut>>,Ghost(i):Ghost<int>,
        Ghost(wait):Ghost<Seq<Pool>>,Ghost(between):Ghost<Seq<Cut>>,attempts:Vec<u8>)
        ->(out:(Exit<F,T,B,W>,H,Result<T,()>,Option<B>,Vec<u8>,Ghost<Pool>))
    requires exit.owns(),exit.locked,exit.perm@.value().is_some(),
        exit.returned.is_none(),exit.sent.is_none(),exit.rejected.is_none(),
        exit.worker.is_some(),exit.worker.unwrap().is_some(),
        exit.slot==Slot::<Result<T,()>,W>::Waiting(parent),
        states.len()==events.len()+1,steps(states,events),
        consistent(states[0]),held_mode(states[0],seat,name,Mode::Polling),
        forall|k:int|0<=k<events.len() ==> !touches(#[trigger] events[k],seat),
        0<=i<events.len(),events[i]==Cut::Worker(seat,name,Operation::Abort),
        old(bits).id()==mask.id(),old(bits).value()==states[events.len() as int].rows[seat.row].free,
        wait.len()==between.len()+1,steps(wait,between),
        wait[0]==lifecycle(states[events.len() as int],seat,Operation::Suspend),
        forall|k:int|0<=k<between.len() ==> !touches(#[trigger] between[k],seat),
        wait[between.len() as int].rows[seat.row].free==old(bits).value(),
        forall|k:int|0<=k<attempts.len() ==> #[trigger] attempts@[k]<128,
    ensures out.0.owns(),out.0.body==exit.body,out.0.perm@.value().is_none(),
        out.0.returned==Some(seat.index as usize),!out.0.locked,out.0.worker.is_none(),
        out.0.slot==Slot::<Result<T,()>,W>::Taken,out.0.sent==Some((None,Ok(parent))),
        out.0.rejected.is_none()==clean,out.1==handle,out.2==Err(()),out.3==exit.worker.unwrap(),
        final(bits).id()==mask.id(),
        super::retired_serial(out.5@,name),consistent(out.5@),
        out.5@.rows[seat.row].free==final(bits).value(),phase(out.5@,seat)==Phase::Free,
        super::peer_credits(out.5@,seat,out.4@),out.4.len()<=attempts.len(),
{
    let (pending,credit,wake)=suspend_aborted(exit,seat,Ghost(name),mask,Tracked(&mut *bits),
        Ghost(states),Ghost(events),Ghost(i));
    let ghost last=wait[between.len() as int];
    proof {
        callback_prefix(wait,between,seat,name,Mode::Installed,between.len());
        assert(wait[0].jobs[seat].aborted);
        assert(last.jobs[seat].aborted);
    }
    let (peers,Ghost(now))=super::claim_siblings(mask,Tracked(&mut *bits),seat,attempts,Ghost(last),Ghost(name));
    let (cleared,owner,value)=cancel_turn(pending,credit,handle,clean,same,mask,Tracked(&mut *bits),
        Ghost(now),Ghost(name),Ghost(seat),Ghost(parent));
    let ghost after=reclaimed(now,seat,bits.value());
    proof {
        assert forall|k:int|0<=k<peers.len() implies super::peer_credit(after,seat,#[trigger] peers@[k]) by {
            let t=Seat{row:seat.row,index:peers@[k]};
            assert(super::peer_credit(now,seat,peers@[k]));
            assert(t.index!=seat.index);
            assert(phase(after,t)==phase(now,t));
        }
        assert(phase(after,seat)==Phase::Free);
    }
    (cleared,owner,value,wake,peers,Ghost(after))
}

#[verifier::spinoff_prover]
fn ready_after_abort<F,T,B,W,H>(mut exit:Exit<F,T,B,W>,seat:Seat,handle:H,
        value:T,clean:bool,withdrawn:bool,mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        Ghost(name):Ghost<nat>,Ghost(parent):Ghost<Option<W>>,
        Ghost(states):Ghost<Seq<Pool>>,Ghost(events):Ghost<Seq<Cut>>,Ghost(i):Ghost<int>)
        ->(out:(Exit<F,T,B,W>,H,Option<B>,Option<W>,Option<Result<T,()>>))
    requires exit.owns(),exit.locked,exit.perm@.value().is_some(),
        exit.returned.is_none(),exit.sent.is_none(),exit.rejected.is_none(),
        exit.worker.is_some(),exit.worker.unwrap().is_some(),
        exit.slot==Slot::<Result<T,()>,W>::Waiting(parent),
        states.len()==events.len()+1,steps(states,events),
        consistent(states[0]),held_mode(states[0],seat,name,Mode::Polling),
        forall|k:int|0<=k<events.len() ==> !touches(#[trigger] events[k],seat),
        0<=i<events.len(),events[i]==Cut::Worker(seat,name,Operation::Abort),
        old(bits).id()==mask.id(),old(bits).value()==states[events.len() as int].rows[seat.row].free,
    ensures out.0.owns(),out.0.body==exit.body,out.0.perm@.value().is_none(),
        out.0.returned==Some(seat.index as usize),!out.0.locked,out.0.worker.is_none(),
        out.0.slot==Slot::<Result<T,()>,W>::Taken,out.1==handle,out.2==exit.worker.unwrap(),
        out.0.rejected==if clean {None} else {Some(Ok(value))},
        ({
            let result=if clean {Ok(value)} else {Err(())};
            &&& out.0.sent==Some((None,if withdrawn {Err(result)} else {Ok(parent)}))
            &&& out.3==if withdrawn {parent} else {None}
            &&& out.4==if withdrawn {None} else {Some(result)}
        }),
        final(bits).id()==mask.id(),
        super::retired_serial(reclaimed(states[events.len() as int],seat,final(bits).value()),name),
        consistent(reclaimed(states[events.len() as int],seat,final(bits).value())),
{
    let ghost last=states[events.len() as int];
    proof {
        callback_prefix(states,events,seat,name,Mode::Polling,events.len());
        assert(super::follows(states[i],states[i+1],events[i]));
        assert(states[i+1].jobs[seat].aborted);
        assert(last.jobs[seat].aborted);
        assert(linked_job(last,seat));
        owner_operation(last,seat,name,Operation::Destroy);
    }
    let due=disarm(&mut exit.worker);
    let removed=if withdrawn {
        let (unused,prior)=withdraw_pair(&mut exit.worker,&mut exit.slot);
        assert(unused.is_none());
        let Slot::Waiting(w)=prior else {unreachable!()};
        w
    } else {None};
    let mut credit=Some(seat);
    let poll=Some(Ok(Poll::Ready(value)));
    let done=poll_exit(&mut exit,&mut credit,poll,clean,mask,Tracked(bits),
        Ghost(last),Ghost(seat),Ghost(name));
    assert(done==Poll::Ready(()) && credit.is_none());
    let mut receipt=Some(handle);
    let (owner,seen)=if withdrawn {
        (receipt.take().unwrap(),None)
    } else {
        let (prior,unused)=observe(&mut exit.slot,None);
        let owner=release_receipt(&mut receipt,&prior).unwrap();
        let Slot::Finished(result)=prior else {unreachable!()};
        let seen=if cfg!(lost_ready_after_abort_control) {None} else {Some(result)};
        assert(seen.is_some());
        (owner,seen)
    };
    assert(receipt.is_none());
    (exit,owner,due,removed,seen)
}
}
}

verus! {
// Failed CAS and probes stutter. Successful cell or mask actions use
// the single-row postconditions above. Transfer is the only two-row cut.
enum Cut {
    Stutter,
    Change(Seat,Lane),
    Stage(Seat,nat),
    Transfer(Seat,Seat,bool),
    Worker(Seat,nat,Operation),
    Seal(Row,[u8;8]),
}
spec fn follows(p:Pool,q:Pool,action:Cut)->bool {
    match action {
        Cut::Stutter=>q==p,
        Cut::Change(s,l)=>alteration(p,s,l) && jump(phase(p,s),l.phase[s.index])
            && closed(p.rows[s.row].word)==closed(l.word)
            && (phase(p,s)==Phase::Returned ==> !p.jobs.contains_key(s))
            && q==cut(p,s,l),
        Cut::Stage(s,id)=> configured(p,s) && phase(p,s)==Phase::Reserved
            && (cfg!(restage_retired_control) || !p.issued.contains(id)) && q==stage(p,s,id),
        Cut::Transfer(s,t,rejected)=>can_install(p,s,t,rejected) && q==install(p,s,t,rejected),
        Cut::Worker(s,id,a)=>runnable(p,s,id,a) && q==lifecycle(p,s,a),
        Cut::Seal(row,w)=>{
            let l=p.rows[row];
            &&& p.rows.contains_key(row) && closed(w) && ids(w)==ids(l.word)
            &&& live_word(l.free,w,l.phase)
            &&& q==Pool{rows:p.rows.insert(row,Lane{word:w,..l}),..p}
        },
    }
}
proof fn inductive(p:Pool,q:Pool,action:Cut)
    requires consistent(p),follows(p,q,action),
    ensures consistent(q),p.issued.subset_of(q.issued),
        forall|r:Row| #[trigger] p.rows.contains_key(r) ==>
            q.rows.contains_key(r) && p.rows[r].capacity==q.rows[r].capacity
                && (closed(p.rows[r].word) ==> closed(q.rows[r].word)),
{
    match action {
        Cut::Stutter=>{},
        Cut::Change(s,l)=>linear(p,s,l),
        Cut::Stage(s,id)=>staging(p,s,id),
        Cut::Transfer(s,t,rejected)=>installation(p,s,t,rejected),
        Cut::Worker(s,id,a)=>owner_operation(p,s,id,a),
        Cut::Seal(row,w)=>{
            assert forall|s:Seat| #[trigger] linked_job(q,s) by {assert(linked_job(p,s));}
            assert forall|s:Seat,t:Seat| #[trigger] unique(q,s,t) by {assert(unique(p,s,t));}
        },
    }
}

spec fn steps(states:Seq<Pool>,events:Seq<Cut>)->bool {
    forall|i:int|0<=i<events.len() ==> follows(states[i],states[i+1],#[trigger] events[i])
}
proof fn prefix(states:Seq<Pool>,events:Seq<Cut>,n:nat)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0]),steps(states,events),
    ensures consistent(states[n as int]),states[0].issued.subset_of(states[n as int].issued),
    decreases n,
{
    if n>0 {
        prefix(states,events,(n-1) as nat);
        inductive(states[n-1],states[n as int],events[n-1]);
    }
}
}

mod cell {include!("../../verus-memory/proofs/exclusive_slot.rs");}
use cell::AtomicSlot;
include!("support/slot_handoff.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
verus! {
type ClaimMap=Map<Seat,(nat,Seat)>;
type Authority=GhostMapAuth<Seat,(nat,Seat)>;
type Grant=GhostPointsTo<Seat,(nat,Seat)>;

spec fn authorized(p:Pool,m:ClaimMap)->bool {
    &&& consistent(p)
    &&& forall|s:Seat| #[trigger] m.contains_key(s) ==> (
        p.jobs.contains_key(s) && p.jobs[s].serial==m[s].0
        && can_install(p,s,m[s].1,false) && s.row.worker!=m[s].1.row.worker)
    &&& forall|s:Seat,t:Seat| m.contains_key(s) && m.contains_key(t)
        && #[trigger] m[s].1==#[trigger] m[t].1 ==> s==t
}

spec fn spare(p:Pool,m:ClaimMap,t:Seat)->bool {
    &&& configured(p,t) && phase(p,t)==Phase::Reserved
    &&& forall|a:Seat| #[trigger] m.contains_key(a) ==> m[a].1!=t
}

proof fn register_claim(tracked ledger:&mut Authority,p:Pool,s:Seat,t:Seat,w:[u8;8])
    ->(tracked g:Grant)
    requires authorized(p,old(ledger)@),spare(p,old(ledger)@,t),s.row.worker!=t.row.worker,
        configured(p,s),phase(p,s)==Phase::Published,
        consistent(changed_word(p,s,Phase::Claimed,w)),
    ensures final(ledger).id()==old(ledger).id(),g.id()==final(ledger).id(),
        g.key()==s,g.value()==(p.jobs[s].serial,t),
        final(ledger)@==old(ledger)@.insert(s,g.value()),
        authorized(changed_word(p,s,Phase::Claimed,w),final(ledger)@),
{
    let q=changed_word(p,s,Phase::Claimed,w);
    assert(linked_job(p,s));
    assert(!ledger@.contains_key(s));
    let tracked grant=ledger.insert(s,(p.jobs[s].serial,t));
    assert forall|a:Seat| #[trigger] ledger@.contains_key(a) implies (
        q.jobs.contains_key(a) && q.jobs[a].serial==ledger@[a].0
        && can_install(q,a,ledger@[a].1,false) && a.row.worker!=ledger@[a].1.row.worker) by {
        if a!=s {
            assert(old(ledger)@.contains_key(a));
            assert(phase(q,a)==phase(p,a));
            let b=ledger@[a].1;
            assert(b!=s);
            assert(phase(q,b)==phase(p,b));
        }
    }
    assert forall|a:Seat,b:Seat| ledger@.contains_key(a) && ledger@.contains_key(b)
        && #[trigger] ledger@[a].1==#[trigger] ledger@[b].1 implies a==b by {
        if a!=s {assert(old(ledger)@.contains_key(a));}
        if b!=s {assert(old(ledger)@.contains_key(b));}
    }
    grant
}

proof fn winner_distinct(tracked first:&mut Grant,tracked other:&Grant)
    requires old(first).id()==other.id(),
    ensures final(first).id()==old(first).id(),final(first)@==old(first)@,
        final(first).key()!=other.key(),
{first.disjoint(other);}

fn win_steal(queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        row:Row,seen:[u8;8],priority:bool,t:Seat,
        Ghost(p):Ghost<Pool>,Tracked(ledger):Tracked<&mut Authority>)
    ->(out:(Result<Option<u8>,u64>,Tracked<Option<Grant>>))
    requires authorized(p,old(ledger)@),spare(p,old(ledger)@,t),
        row.worker!=t.row.worker,p.rows.contains_key(row),valid(seen),
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[row].word),
    ensures final(word).id()==queue.id(),final(ledger).id()==old(ledger).id(),
        match out.0 {
            Ok(Some(k))=>{
                let s=Seat{row,index:k};
                let g=out.1@.unwrap();
                &&& out.1@.is_some() && g.id()==final(ledger).id()
                &&& g.key()==s && g.value()==(p.jobs[s].serial,t)
                &&& !closed(seen) && seen==p.rows[row].word
                &&& exists|i:usize| #[trigger] selected(seen,i,priority)
                    && seen[i as int]==k && k<128
                &&& exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
                    && authorized(changed_word(p,s,Phase::Claimed,w),final(ledger)@)
            },
            _=>out.1@.is_none() && final(word).value()==old(word).value()
                && final(ledger)@==old(ledger)@,
        },
{
    let result=claim_lane(queue,Tracked(word),row,seen,true,priority,Ghost(p));
    let tracked mut token=None;
    proof {
        if let Ok(Some(k))=result {
            let s=Seat{row,index:k};
            let w=choose|w:[u8;8]| #[trigger] encoded(w)==word.value()
                && consistent(changed_word(p,s,Phase::Claimed,w))
                && if priority {matched_oldest(seen,w,k)} else {matched(seen,w,k,true)};
            token=Some(register_claim(ledger,p,s,t,w));
            if priority {
                let i=choose|i:usize| #[trigger] oldest_chosen(seen,i) && seen[i as int]==k
                    && contents(w)==contents(seen).remove(i as int);
                assert(selected(seen,i,priority));
            } else {
                let i=choose|i:usize| #[trigger] chosen(seen,i) && seen[i as int]==k
                    && contents(w)==contents(seen).remove(i as int);
                assert(selected(seen,i,priority));
            }
        }
    }
    (result,Tracked(token))
}
}

verus! {
spec fn moved(p:Pool,s:Seat,t:Seat,free:u8,stopped:bool)->Pool {
    let x=install(p,s,t,false);
    let y=cut(x,s,updated(x.rows[s.row],s.index,Phase::Free,free,x.rows[s.row].word));
    if stopped {lifecycle(y,t,Operation::Reject)} else {y}
}
proof fn consume_claim(tracked ledger:&mut Authority,tracked g:Grant,p:Pool,q:Pool,s:Seat,t:Seat)
    requires authorized(p,old(ledger)@),old(ledger).id()==g.id(),g.key()==s,g.value().1==t,
        consistent(q),
        forall|a:Seat| a!=s && a!=t ==> (#[trigger] phase(q,a)==phase(p,a)
            && configured(p,a)==configured(q,a) && p.jobs.contains_key(a)==q.jobs.contains_key(a)
            && (p.jobs.contains_key(a) ==> p.jobs[a]==q.jobs[a])),
    ensures final(ledger).id()==old(ledger).id(),final(ledger)@==old(ledger)@.remove(s),
        authorized(q,final(ledger)@),!final(ledger)@.contains_key(s),
{
    g.agree(ledger);
    ledger.delete_points_to(g);
    assert forall|a:Seat| #[trigger] ledger@.contains_key(a) implies (
        q.jobs.contains_key(a) && q.jobs[a].serial==ledger@[a].0
        && can_install(q,a,ledger@[a].1,false) && a.row.worker!=ledger@[a].1.row.worker) by {
        assert(old(ledger)@.contains_key(a));
        let b=ledger@[a].1;
        assert(b!=t);
        assert(a!=t && b!=s);
        assert(phase(q,a)==phase(p,a));
        assert(phase(q,b)==phase(p,b));
    }
}

fn stage_physical<T>(slot:&mut AtomicSlot<(Seat,Ghost<nat>,T)>,s:Seat,payload:T,
    Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Reserved,!p.issued.contains(name),
        old(slot).wf(),old(slot).value().is_none(),
    ensures final(slot).wf(),final(slot).value()==Some((s,Ghost(name),payload)),
        consistent(stage(p,s,name)),stage(p,s,name).jobs[s].serial==name,
{
    proof {staging(p,s,name);}
    stage_slot(slot,(s,Ghost(name),payload));
}

// A delayed winner supplies the actual token from win_steal. The source
// may already be closed. The destination can independently reject at
// its post-transfer close check, retaining cleanup but no permission to poll.
fn install_steal<T>(slot:&mut AtomicSlot<(Seat,Ghost<nat>,T)>,destination:Seat,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        stopped:bool,Ghost(p):Ghost<Pool>,Tracked(ledger):Tracked<&mut Authority>,
        Tracked(g):Tracked<Grant>)
    ->(out:Result<Option<(Seat,Ghost<nat>,T)>,Option<(Seat,Ghost<nat>,T)>>)
    requires authorized(p,old(ledger)@),old(ledger).id()==g.id(),g.value().1==destination,
        old(slot).wf(),old(slot).value().is_some(),old(slot).value().unwrap().0==g.key(),
        old(slot).value().unwrap().1@==g.value().0,
        old(bits).id()==mask.id(),old(bits).value()==p.rows[g.key().row].free,
        p.rows.contains_key(Row{worker:destination.row.worker,lane:0}),
        stopped==closed(p.rows[Row{worker:destination.row.worker,lane:0}].word),
    ensures final(slot).wf(),final(slot).value().is_none(),final(bits).id()==mask.id(),
        final(ledger).id()==old(ledger).id(),final(ledger)@==old(ledger)@.remove(g.key()),
        ({
            let q=moved(p,g.key(),destination,final(bits).value(),stopped);
            let prior=old(slot).value().unwrap();
            let delivered=Some((destination,prior.1,prior.2));
            &&& out==if stopped {Err(delivered)} else {Ok(delivered)}
            &&& authorized(q,final(ledger)@)
            &&& phase(q,g.key())==Phase::Free && !q.jobs.contains_key(g.key())
            &&& q.jobs[destination].serial==g.value().0
            &&& runnable(q,destination,g.value().0,Operation::Begin)==(!stopped && !p.jobs[g.key()].aborted)
        }),
{
    proof {g.agree(ledger);}
    let (mut current,name,body)=take_slot(slot);
    let source=change_owner(&mut current,destination,Ghost(p));
    let ghost x=install(p,source,destination,false);
    return_lane(mask,Tracked(bits),source,Ghost(x));
    proof {
        let y=moved(p,source,destination,bits.value(),false);
        if stopped {owner_operation(y,destination,name@,Operation::Reject);}
        let q=moved(p,source,destination,bits.value(),stopped);
        assert forall|a:Seat| a!=source && a!=destination implies (#[trigger] phase(q,a)==phase(p,a)
            && configured(p,a)==configured(q,a) && p.jobs.contains_key(a)==q.jobs.contains_key(a)
            && (p.jobs.contains_key(a) ==> p.jobs[a]==q.jobs[a])) by {}
        consume_claim(ledger,g,p,q,source,destination);
    }
    accept_claim(Some((current,name,body)),stopped && !cfg!(ignore_destination_close_control))
}
}

verus! {
spec fn touches(action:Cut,s:Seat)->bool {
    match action {
        Cut::Change(a,_) | Cut::Stage(a,_)=>a==s,
        Cut::Transfer(a,b,_)=>a==s || b==s,
        Cut::Worker(a,_,op)=>a==s && op!=Operation::Abort,
        _=>false,
    }
}

spec fn independent(m:ClaimMap,action:Cut)->bool {
    forall|a:Seat| #[trigger] m.contains_key(a) ==> !touches(action,a) && !touches(action,m[a].1)
}

proof fn preserve_grant(p:Pool,q:Pool,action:Cut,m:ClaimMap)
    requires authorized(p,m),follows(p,q,action),independent(m,action),
    ensures authorized(q,m),forall|a:Seat| #[trigger] m.contains_key(a) ==>
        (p.jobs[a].aborted ==> q.jobs[a].aborted),
{
    inductive(p,q,action);
    assert forall|a:Seat| #[trigger] m.contains_key(a) implies (
        q.jobs.contains_key(a) && q.jobs[a].serial==m[a].0
        && can_install(q,a,m[a].1,false) && a.row.worker!=m[a].1.row.worker
        && (p.jobs[a].aborted ==> q.jobs[a].aborted)) by {
        let b=m[a].1;
        match action {
            Cut::Change(s,l)=>{assert(phase(q,a)==phase(p,a));assert(phase(q,b)==phase(p,b));},
            Cut::Worker(_,_,_)=>{},
            Cut::Transfer(_,_,_)=>{},
            Cut::Seal(_,_)=>{},
            _=>{},
        }
    }
}

proof fn delayed(states:Seq<Pool>,events:Seq<Cut>,n:nat,
    tracked ledger:&Authority,tracked grant:&Grant)
    requires states.len()==events.len()+1,n<=events.len(),authorized(states[0],ledger@),
        steps(states,events),ledger.id()==grant.id(),
        forall|i:int|0<=i<events.len() ==> independent(ledger@,#[trigger] events[i]),
    ensures ({
        let q=states[n as int];
        let s=grant.key();
        &&& authorized(q,ledger@)
        &&& can_install(q,s,grant.value().1,false)
        &&& q.jobs[s].serial==grant.value().0
        &&& states[0].jobs[s].aborted ==> q.jobs[s].aborted
        &&& forall|r:Row| #[trigger] states[0].rows.contains_key(r) ==>
            q.rows.contains_key(r) && (closed(states[0].rows[r].word) ==> closed(q.rows[r].word))
    }),
    decreases n,
{
    grant.agree(ledger);
    if n>0 {
        delayed(states,events,(n-1) as nat,ledger,grant);
        preserve_grant(states[n-1],states[n as int],events[n-1],ledger@);
        inductive(states[n-1],states[n as int],events[n-1]);
    }
}
}

verus! {
// The payload is owned by the cell across CAS retries. On closure only
// this producer can extract it. Recovery is separate from disposing
// of an accepted job at a closed destination.
fn offer_physical<T>(slot:&mut AtomicSlot<(Seat,Ghost<nat>,T)>,s:Seat,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        seen:[u8;8],local:bool,Ghost(p):Ghost<Pool>,Ghost(before):Ghost<Lane>)
    ->(out:Result<Option<(Seat,Ghost<nat>,T)>,u64>)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Initialized,
        good(before),before.word==seen,before.phase[s.index]==Phase::Initialized,
        closed(seen) ==> closed(p.rows[s.row].word),
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[s.row].word),
        old(slot).wf(),old(slot).value().is_some(),old(slot).value().unwrap().0==s,
        p.jobs.contains_key(s),old(slot).value().unwrap().1@==p.jobs[s].serial,
    ensures final(word).id()==queue.id(),final(slot).wf(),
        match out {
            Ok(Some(payload))=>{
                let q=install(p,s,s,true);
                let name=payload.1@;
                &&& old(slot).value()==Some(payload) && final(slot).value().is_none()
                &&& final(word).value()==old(word).value() && closed(p.rows[s.row].word)
                &&& consistent(q) && q.rows[s.row].free==p.rows[s.row].free
                &&& runnable(q,s,name,Operation::Recover)
                &&& !runnable(q,s,name,Operation::Destroy)
                &&& !runnable(q,s,name,Operation::Begin) && q.jobs[s].mode==Mode::Recovering
            },
            Ok(None)=>!closed(p.rows[s.row].word) && final(slot).value()==old(slot).value()
                && exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
                    && consistent(changed_word(p,s,Phase::Published,w))
                    && contents(w)==contents(seen).push(if local {(s.index+128) as u8} else {s.index}),
            Err(actual)=>actual==old(word).value() && actual!=encoded(seen)
                && final(slot).value()==old(slot).value() && final(word).value()==old(word).value(),
        },
{
    match publish_lane(queue,Tracked(word),s,seen,local,Ghost(p),Ghost(before)) {
        Ok(false)=>{
            proof {installation(p,s,s,true);}
            Ok(Some(take_slot(slot)))
        },
        Ok(true)=>Ok(None),
        Err(new)=>Err(new),
    }
}
}

include!("support/unstarted.rs");
verus! {
struct Submission<F> {
    body:Option<F>,
    worker:Option<Option<u8>>,
}

spec fn recovered(p:Pool,s:Seat,bits:u8)->Pool {
    let q=lifecycle(install(p,s,s,true),s,Operation::Recover);
    let l=q.rows[s.row];
    cut(q,s,updated(l,s.index,Phase::Free,bits,l.word))
}

// Compose the sealed-lane outcome with the producer's recovery branch.
// A successful push or CAS retry still leaves the bit unavailable.
fn submit_cut<F>(slot:&mut AtomicSlot<(Seat,Ghost<nat>,Submission<F>)>,s:Seat,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        seen:[u8;8],local:bool,Ghost(p):Ghost<Pool>,Ghost(before):Ghost<Lane>)
    ->(out:Result<Option<F>,u64>)
    requires consistent(p),configured(p,s),phase(p,s)==Phase::Initialized,
        good(before),before.word==seen,before.phase[s.index]==Phase::Initialized,
        closed(seen) ==> closed(p.rows[s.row].word),
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[s.row].word),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[s.row].free,
        old(slot).wf(),old(slot).value().is_some(),old(slot).value().unwrap().0==s,
        p.jobs.contains_key(s),old(slot).value().unwrap().1@==p.jobs[s].serial,
        old(slot).value().unwrap().2.body.is_some(),
        old(slot).value().unwrap().2.worker==Some(None),
    ensures final(slot).wf(),final(bits).id()==mask.id(),final(word).id()==queue.id(),
        match out {
            Ok(Some(f))=>{
                let q=recovered(p,s,final(bits).value());
                &&& Some(f)==old(slot).value().unwrap().2.body
                &&& final(slot).value().is_none() && final(word).value()==old(word).value()
                &&& closed(p.rows[s.row].word)
                &&& final(bits).value()==old(bits).value() | (1u8 << s.index)
                &&& consistent(q) && phase(q,s)==Phase::Free && free_bit(final(bits).value(),s.index)
                &&& !q.jobs.contains_key(s) && q.issued.contains(p.jobs[s].serial)
                &&& forall|a:Seat| #[trigger] q.jobs.contains_key(a) ==> q.jobs[a].serial!=p.jobs[s].serial
            },
            Ok(None)=>!closed(p.rows[s.row].word) && *final(bits)==*old(bits) && final(slot).value()==old(slot).value()
                && exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value()
                    && consistent(changed_word(p,s,Phase::Published,w))
                    && contents(w)==contents(seen).push(if local {(s.index+128) as u8} else {s.index}),
            Err(actual)=>actual==old(word).value() && actual!=encoded(seen)
                && *final(bits)==*old(bits) && final(slot).value()==old(slot).value()
                && final(word).value()==old(word).value(),
        },
{
    match offer_physical(slot,s,queue,Tracked(word),seen,local,Ghost(p),Ghost(before)) {
        Ok(Some((seat,name,mut job)))=>{
            let fresh=never_started(&job.worker);
            let result=reclaim_body(fresh,&mut job.body);
            assert(job.body.is_none());
            let ghost x=install(p,s,s,true);
            proof {owner_operation(x,s,name@,Operation::Recover);}
            return_lane(mask,Tracked(bits),seat,Ghost(lifecycle(x,s,Operation::Recover)));
            Ok(result)
        },
        Ok(None)=>Ok(None),
        Err(w)=>Err(w),
    }
}
}

verus! {
spec fn control_row(s:Seat)->Row { Row{worker:s.row.worker,lane:0} }

spec fn held_mode(p:Pool,s:Seat,name:nat,mode:Mode)->bool {
    &&& p.rows.contains_key(control_row(s))
    &&& p.jobs.contains_key(s)
    &&& p.jobs[s].serial==name
    &&& p.jobs[s].mode==mode
}
spec fn transferred(p:Pool,s:Seat,name:nat)->bool {held_mode(p,s,name,Mode::Installed)}

// The destination is inaccessible to other installers while a returning
// reservation runs callback code. Its old source is already reusable.
#[verifier::spinoff_prover]
proof fn callback_prefix(states:Seq<Pool>,events:Seq<Cut>,s:Seat,name:nat,mode:Mode,n:nat)
    requires states.len()==events.len()+1,n<=events.len(),steps(states,events),
        consistent(states[0]),held_mode(states[0],s,name,mode),
        forall|i:int|0<=i<n ==> !touches(#[trigger] events[i],s),
    ensures consistent(states[n as int]),held_mode(states[n as int],s,name,mode),
        (forall|i:int|0<=i<=n && (#[trigger] states[i]).jobs[s].aborted
            ==> states[n as int].jobs[s].aborted),
        (forall|i:int|0<=i<=n && closed((#[trigger] states[i]).rows[control_row(s)].word)
            ==> closed(states[n as int].rows[control_row(s)].word)),
    decreases n,
{
    if n>0 {
        callback_prefix(states,events,s,name,mode,(n-1) as nat);
        let i=n-1;
        let a=states[i];
        let b=states[i+1];
        let r=control_row(s);
        let step=events[i];
        inductive(a,b,step);
        assert(!touches(step,s));
        match step {
            Cut::Worker(_,_,_)=>{},
            Cut::Transfer(_,_,_)=>{},
            Cut::Stage(_,_)=>{},
            _=>{},
        }
        assert(held_mode(b,s,name,mode));
        assert(a.jobs[s].aborted ==> b.jobs[s].aborted);
        assert(closed(a.rows[r].word) ==> closed(b.rows[r].word));
        assert forall|k:int|0<=k<=n && (#[trigger] states[k]).jobs[s].aborted
            implies b.jobs[s].aborted by {
            if k<=i {assert(a.jobs[s].aborted);}
        }
        assert forall|k:int|0<=k<=n && closed((#[trigger] states[k]).rows[r].word)
            implies closed(b.rows[r].word) by {
            if k<=i {assert(closed(a.rows[r].word));}
        }
    }
}

#[verifier::spinoff_prover]
fn after_transfer<T>(job:(Seat,Ghost<nat>,T),control:&PAtomicU64,
        Tracked(word):Tracked<&PermissionU64>,Ghost(stopped):Ghost<bool>,
        Ghost(states):Ghost<Seq<Pool>>,Ghost(events):Ghost<Seq<Cut>>)
    ->(out:Result<Option<(Seat,Ghost<nat>,T)>,Option<(Seat,Ghost<nat>,T)>>)
    requires states.len()==events.len()+1,steps(states,events),
        consistent(states[0]),transferred(states[0],job.0,job.1@),
        forall|i:int|0<=i<events.len() ==> !touches(#[trigger] events[i],job.0),
        word.id()==control.id(),
        word.value()==encoded(states[events.len() as int].rows[control_row(job.0)].word),
        stopped==closed(states[events.len() as int].rows[control_row(job.0)].word),
    ensures out==if stopped {Err(Some(job))} else {Ok(Some(job))},
        ({
            let last=states[events.len() as int];
            let s=job.0;
            let q=if stopped {lifecycle(last,s,Operation::Reject)} else {last};
            &&& consistent(q) && q.jobs.contains_key(s) && q.jobs[s].serial==job.1@
            &&& runnable(q,s,job.1@,Operation::Begin)==(!stopped && !last.jobs[s].aborted)
            &&& forall|i:int|0<=i<states.len() && closed((#[trigger] states[i]).rows[control_row(s)].word)
                    ==> out.is_err()
            &&& forall|i:int|0<=i<states.len() && (#[trigger] states[i]).jobs[s].aborted
                    ==> !runnable(q,s,job.1@,Operation::Begin)
        }),
{
    proof {
        callback_prefix(states,events,job.0,job.1@,Mode::Installed,events.len());
        let last=states[events.len() as int];
        if stopped {owner_operation(last,job.0,job.1@,Operation::Reject);}
    }
    let read=control.load(Tracked(word));
    let bytes=u64_to_le_bytes(read);
    let observed=bytes[7]>=8;
    proof {
        let b=states[events.len() as int].rows[control_row(job.0)].word;
        word_roundtrip(read,b);
        assert(bytes@==b@);
        assert(observed==stopped);
    }
    accept_claim(Some(job),observed && !cfg!(lose_callback_close_control))
}
}

verus! {
spec fn retired_serial(p:Pool,name:nat)->bool {
    &&& p.issued.contains(name)
    &&& forall|s:Seat| #[trigger] p.jobs.contains_key(s) ==> p.jobs[s].serial!=name
}

// Seat reuse is unrestricted once Destroy or Recover has removed the
// identity. No future step can give an old observer a fresh poll right.
#[verifier::spinoff_prover]
proof fn preserve_retired(p:Pool,q:Pool,action:Cut,name:nat)
    requires consistent(p),retired_serial(p,name),follows(p,q,action),
    ensures consistent(q),retired_serial(q,name),
{
    inductive(p,q,action);
    match action {
        Cut::Stage(_,id)=>{assert(id!=name);},
        Cut::Transfer(from,_,_)=>{
            assert(linked_job(p,from));
            assert(p.jobs.contains_key(from));
            assert(p.jobs[from].serial!=name);
        },
        Cut::Worker(s,_,_)=>{assert(p.jobs[s].serial!=name);},
        _=>{},
    }
    assert forall|s:Seat| #[trigger] q.jobs.contains_key(s) implies q.jobs[s].serial!=name by {
        if p.jobs.contains_key(s) {assert(p.jobs[s].serial!=name);}
        match action {
            Cut::Transfer(from,_,_)=>{assert(p.jobs[from].serial!=name);},
            Cut::Worker(a,_,op)=>{
                assert(p.jobs[a].serial!=name);
                match op {
                    Operation::Abort=>{},
                    Operation::Begin=>{},
                    Operation::Reject=>{},
                    Operation::Suspend=>{},
                    Operation::Destroy | Operation::Recover=>{},
                }
            },
            _=>{},
        }
    }
}

proof fn never_restaged(states:Seq<Pool>,events:Seq<Cut>,name:nat,n:nat)
    requires states.len()==events.len()+1,n<=events.len(),steps(states,events),
        consistent(states[0]),retired_serial(states[0],name),
    ensures consistent(states[n as int]),retired_serial(states[n as int],name),
        forall|s:Seat,op:Operation| !(#[trigger] runnable(states[n as int],s,name,op)),
    decreases n,
{
    if n>0 {
        never_restaged(states,events,name,(n-1) as nat);
        preserve_retired(states[n-1],states[n as int],events[n-1],name);
    }
}
}

verus! {
spec fn peer_credit(p:Pool,s:Seat,k:u8)->bool {
    let t=Seat{row:s.row,index:k};
    &&& t!=s && configured(p,t)
    &&& phase(p,t)==Phase::Reserved && !p.jobs.contains_key(t)
}
spec fn peer_credits(p:Pool,s:Seat,won:Seq<u8>)->bool {
    &&& forall|i:int|0<=i<won.len() ==> peer_credit(p,s,#[trigger] won[i])
    &&& forall|i:int,j:int|#![trigger won[i],won[j]] 0<=i<j<won.len() ==> won[i]!=won[j]
}

#[verifier::spinoff_prover]
fn claim_siblings(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,
        seat:Seat,mut attempts:Vec<u8>,Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>)
        ->(out:(Vec<u8>,Ghost<Pool>))
    requires consistent(p),transferred(p,seat,name),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[seat.row].free,
        forall|i:int|0<=i<attempts.len() ==> #[trigger] attempts@[i]<128,
    ensures final(bits).id()==mask.id(),final(bits).value()==out.1@.rows[seat.row].free,
        consistent(out.1@),transferred(out.1@,seat,name),out.1@.jobs==p.jobs,
        out.0.len()<=attempts.len(),peer_credits(out.1@,seat,out.0@),
    decreases attempts.len(),
{
    if attempts.len()==0 {return (Vec::new(),Ghost(p));}
    let ghost calls=attempts@;
    let seen=attempts.pop().unwrap();
    assert(calls[attempts.len() as int]==seen);
    assert forall|i:int|0<=i<attempts.len() implies #[trigger] attempts@[i]<128 by {
        assert(calls[i]==attempts@[i]);
    }
    let (mut won,Ghost(now))=claim_siblings(mask,Tracked(&mut *bits),seat,attempts,Ghost(p),Ghost(name));
    proof {assert(linked_job(now,seat));}
    let result=reserve_lane(mask,Tracked(&mut *bits),seen,Ghost(now),seat.row);
    let Ok(Some(k))=result else {return (won,Ghost(now));};
    let ghost t=Seat{row:seat.row,index:k};
    let ghost l=now.rows[seat.row];
    let ghost after=cut(now,t,updated(l,k,Phase::Reserved,bits.value(),l.word));
    let ghost prior=won@;
    won.push(if cfg!(duplicate_running_credit_control) {seat.index} else {k});
    proof {
        assert(t!=seat);
        assert(won@[prior.len() as int]!=seat.index);
        assert(transferred(after,seat,name));
        assert forall|i:int|0<=i<won.len() implies peer_credit(after,seat,#[trigger] won@[i]) by {
            if i<prior.len() {
                let a=Seat{row:seat.row,index:prior[i]};
                assert(peer_credit(now,seat,prior[i]));
                assert(phase(now,a)==Phase::Reserved);
                assert(a!=t);
            } else {assert(won@[i]==k);}
        }
        assert forall|i:int,j:int|#![trigger won@[i],won@[j]] 0<=i<j<won.len() implies won@[i]!=won@[j] by {
            if j==prior.len() {
                let a=Seat{row:seat.row,index:prior[i]};
                assert(peer_credit(now,seat,prior[i]));
                assert(phase(now,a)==Phase::Reserved);
                assert(prior[i]!=k);
            } else {assert(prior[i]!=prior[j]);}
        }
    }
    (won,Ghost(after))
}
}

verus! {
spec fn excluded(p:Pool,name:nat)->bool {
    forall|states:Seq<Pool>,events:Seq<Cut>| #[trigger] steps(states,events)
        && states.len()==events.len()+1 && states[0]==p ==>
        forall|s:Seat,op:Operation| !(#[trigger] runnable(states[events.len() as int],s,name,op))
}
proof fn exclude_retired(p:Pool,name:nat)
    requires consistent(p),retired_serial(p,name),
    ensures excluded(p,name),
{
    assert forall|states:Seq<Pool>,events:Seq<Cut>| #[trigger] steps(states,events)
        && states.len()==events.len()+1 && states[0]==p implies
        forall|s:Seat,op:Operation| !(#[trigger] runnable(states[events.len() as int],s,name,op)) by {
        never_restaged(states,events,name,events.len());
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn stage_replacement<F>(slot:&mut AtomicSlot<(Seat,Ghost<nat>,Submission<F>)>,s:Seat,future:F,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,local:bool,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(retired):Ghost<nat>)
        ->(out:(Option<F>,Ghost<Pool>))
    requires consistent(p),retired_serial(p,retired),!p.issued.contains(name),
        configured(p,s),phase(p,s)==Phase::Reserved,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[s.row].word),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[s.row].free,
        old(slot).wf(),old(slot).value().is_none(),
    ensures final(slot).wf(),final(bits).id()==mask.id(),final(word).id()==queue.id(),
        if closed(p.rows[s.row].word) {
            let q=recovered(stage(p,s,name),s,final(bits).value());
            &&& out.1@==q && out.0==Some(future) && final(slot).value().is_none()
            &&& final(bits).value()==old(bits).value() | (1u8 << s.index)
            &&& final(word).value()==old(word).value() && free_bit(final(bits).value(),s.index)
            &&& consistent(q) && retired_serial(q,retired) && retired_serial(q,name)
        } else {
            &&& out.0.is_none() && *final(bits)==*old(bits)
            &&& final(slot).value()==Some((s,Ghost(name),Submission{body:Some(future),worker:Some(None)}))
            &&& exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value() && ({
                let q=changed_word(stage(p,s,name),s,Phase::Published,w);
                &&& out.1@==q && consistent(q) && q.jobs[s].serial==name && retired_serial(q,retired)
                &&& contents(w)==contents(p.rows[s.row].word).push(if local {(s.index+128) as u8} else {s.index})
            })
        },
{
    let ghost staged=stage(p,s,name);
    let packet=Submission{body:Some(future),worker:Some(None)};
    stage_physical(slot,s,packet,Ghost(p),Ghost(name));
    let raw=queue.load(Tracked(&*word));
    let bytes=u64_to_le_bytes(raw);
    let seen=[bytes[0],bytes[1],bytes[2],bytes[3],bytes[4],bytes[5],bytes[6],bytes[7]];
    proof {
        preserve_retired(p,staged,Cut::Stage(s,name),retired);
        assert(staged.rows.contains_key(s.row));
        assert(good(staged.rows[s.row]));
        word_roundtrip(raw,p.rows[s.row].word);
        assert(bytes@==p.rows[s.row].word@);
        assert(seen =~= staged.rows[s.row].word);
    }
    let result=submit_cut(slot,s,queue,Tracked(&mut *word),mask,Tracked(&mut *bits),seen,local,
        Ghost(staged),Ghost(staged.rows[s.row]));
    let mut outcome=result.unwrap();
    if cfg!(drop_recovered_replacement_control) {outcome=None;}
    assert(!closed(p.rows[s.row].word) || outcome.is_some());
    let ghost after:Pool;
    proof {
        if outcome.is_some() {
            let q=recovered(staged,s,bits.value());
            after=q;
            assert(q.jobs =~= staged.jobs.remove(s));
            assert forall|a:Seat| #[trigger] q.jobs.contains_key(a) implies q.jobs[a].serial!=retired by {
                assert(staged.jobs.contains_key(a));
            }
        } else {
            let w=choose|w:[u8;8]| #[trigger] encoded(w)==word.value()
                && consistent(changed_word(staged,s,Phase::Published,w))
                && contents(w)==contents(seen).push(if local {(s.index+128) as u8} else {s.index});
            let q=changed_word(staged,s,Phase::Published,w);
            after=q;
            assert(q.jobs==staged.jobs);
            assert(q.jobs[s].serial==name);
            assert(retired_serial(q,retired));
            assert(contents(w)==contents(p.rows[s.row].word).push(if local {(s.index+128) as u8} else {s.index}));
        }
    }
    (outcome,Ghost(after))
}
}

mod route {include!("ticket_route.rs");}
verus! {
// The mask selects a seat. Project exactly this slot from the flat
// inbox and frame every unselected element across the exchange.
#[verifier::spinoff_prover]
fn reserve_replacement<F>(cells:&mut Vec<AtomicSlot<(Seat,Ghost<nat>,Submission<F>)>>,row:Row,future:F,
        queue:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
        mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,local:bool,
        Ghost(p):Ghost<Pool>,Ghost(name):Ghost<nat>,Ghost(retired):Ghost<nat>)
        ->(out:(Seat,Option<F>,usize,Ghost<Pool>))
    requires consistent(p),retired_serial(p,retired),!p.issued.contains(name),
        p.rows.contains_key(row),0<p.rows[row].free<128,
        old(word).id()==queue.id(),old(word).value()==encoded(p.rows[row].word),
        old(bits).id()==mask.id(),old(bits).value()==p.rows[row].free,
        row.lane as int*7+p.rows[row].capacity<=old(cells)@.len(),
        ({
            let i=row.lane as int*7+choose_slot(p.rows[row].free).0;
            i<old(cells)@.len() ==> old(cells)@[i].wf() && old(cells)@[i].value().is_none()
        }),
    ensures final(cells)@.len()==old(cells)@.len(),
        out.2==row.lane as int*7+out.0.index,out.2<final(cells)@.len(),
        final(cells)@[out.2 as int].wf(),
        forall|i:int| 0<=i<old(cells)@.len() && i!=out.2 ==>
            #[trigger] final(cells)@[i]==old(cells)@[i],
        final(bits).id()==mask.id(),final(word).id()==queue.id(),
        out.0.row==row,out.0.index==choose_slot(p.rows[row].free).0,
        configured(p,out.0),phase(p,out.0)==Phase::Free,name!=retired,
        consistent(out.3@),retired_serial(out.3@,retired),
        out.3@.rows[row].free==final(bits).value(),
        encoded(out.3@.rows[row].word)==final(word).value(),
        closed(p.rows[row].word) ==> retired_serial(out.3@,name),
        !closed(p.rows[row].word) ==> out.3@.jobs.contains_key(out.0) && out.3@.jobs[out.0].serial==name,
        ({
            let s=out.0;
            let l=p.rows[row];
            let remaining=choose_slot(l.free).1;
            let reserved=cut(p,s,updated(l,s.index,Phase::Reserved,remaining,l.word));
            let staged=stage(reserved,s,name);
            if closed(l.word) {
                let q=recovered(staged,s,final(bits).value());
                &&& out.1==Some(future) && final(cells)@[out.2 as int].value().is_none()
                &&& final(bits).value()==old(bits).value()
                &&& final(word).value()==old(word).value() && free_bit(final(bits).value(),s.index)
                &&& consistent(q) && retired_serial(q,retired) && retired_serial(q,name)
            } else {
                &&& out.1.is_none() && final(bits).value()==remaining
                &&& final(cells)@[out.2 as int].value()==Some((s,Ghost(name),Submission{body:Some(future),worker:Some(None)}))
                &&& exists|w:[u8;8]| #[trigger] encoded(w)==final(word).value() && ({
                    let q=changed_word(staged,s,Phase::Published,w);
                    &&& consistent(q) && q.jobs[s].serial==name && retired_serial(q,retired)
                    &&& contents(w)==contents(l.word).push(if local {(s.index+128) as u8} else {s.index})
                })
            }
        }),
{
    let seen=mask.load(Tracked(&*bits));
    let claim=reserve_lane(mask,Tracked(&mut *bits),seen,Ghost(p),row);
    let k=claim.unwrap().unwrap();
    let s=Seat{row,index:k};
    let ghost l=p.rows[row];
    let ghost reserved=cut(p,s,updated(l,k,Phase::Reserved,bits.value(),l.word));
    proof {
        selection(l.free);
        assert(bits.value() | (1u8 << k)==l.free);
        assert(reserved.jobs==p.jobs);
        assert(retired_serial(reserved,retired));
        assert(phase(reserved,s)==Phase::Reserved);
    }
    let capacity=cells.len();
    assert(row.lane as int*7+k<capacity);
    let position=route::restore(row.lane,k);
    let (lane,index)=route::locate(position);
    assert(lane==row.lane && index==k);
    let target=if cfg!(wrong_flat_slot_control) {0usize} else {position};
    assert(target==position);
    let slot=vstd::std_specs::vec::vec_index_mut(cells,target);
    let (result,Ghost(after))=stage_replacement(slot,s,future,queue,Tracked(word),mask,Tracked(bits),
        local,Ghost(reserved),Ghost(name),Ghost(retired));
    (s,result,position,Ghost(after))
}
}
