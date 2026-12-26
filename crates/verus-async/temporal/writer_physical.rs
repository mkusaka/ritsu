// The gate is held, but the data mutex is not held across the return
// from Drain::poll. Preserve the ready state across that gap. Completion
// also requires the last reader's detached notification to have settled.
verus! {
enum Stage { Probe,Waiting,Ready,Reserved }
enum Operation<W> {
    Probe,
    Release(int),
    Report(int,Option<W>),
    Poll(W,Option<W>),
    Reserve,
    Wake(W),
    Other,
}
struct DrainState<T,W> {
    lock:Turnstile<T,W>,
    stage:Stage,
    callback:Option<W>,
    last:Operation<W>,
}

spec fn held<T,W>(m:Turnstile<T,W>)->bool {
    m.inv() && m.gate.owner()==Some(Turn::Write) && !m.returns@@.contains_key(())
}
spec fn draining<T,W>(s:DrainState<T,W>)->bool {
    &&& held(s.lock)
    &&& s.lock.writer.is_some()==(s.stage==Stage::Reserved)
    &&& s.stage==Stage::Probe ==> s.lock.observer.is_none()
    &&& s.stage==Stage::Ready || s.callback.is_some() ==> s.lock.refs==1
}

spec fn drain_step<T,W>()->ActionPred<DrainState<T,W>>{
    |s:DrainState<T,W>,t:DrainState<T,W>| {
        let m=s.lock;
        let n=t.lock;
        &&& draining(s) && draining(t)
        &&& n.data==m.data && n.readers@.id()==m.readers@.id()
        &&& match t.last {
            Operation::Release(id)=>{
                &&& s.stage==t.stage && t.callback==s.callback
                &&& m.readers@@.contains_key(id) && m.readers@@[id].0
                &&& n.readers@@==m.readers@@.insert(id,(false,m.readers@@[id].1))
                &&& n.observer==m.observer
            },
            Operation::Report(id,out)=>{
                &&& s.stage==t.stage && s.callback.is_none()
                &&& m.readers@@.contains_key(id) && !m.readers@@[id].0
                &&& n.readers@@==m.readers@@.remove(id)
                &&& t.callback==out
                &&& if n.refs==1 {out==m.observer && n.observer.is_none()}
                    else {out.is_none() && n.observer==m.observer}
            },
            Operation::Probe=>{
                &&& s.stage==Stage::Probe && t.stage==if m.refs==1 {Stage::Reserved}else{Stage::Waiting}
                &&& n.readers==m.readers && t.callback==s.callback && n.observer.is_none()
            },
            Operation::Poll(w,old)=>{
                &&& s.stage==Stage::Waiting && n.readers==m.readers && t.callback==s.callback
                &&& if m.refs==1 {
                    old==Some(w) && n.observer.is_none() && t.stage==Stage::Ready
                } else {old==m.observer && n.observer==Some(w) && t.stage==Stage::Waiting}
            },
            Operation::Reserve=>{
                &&& s.stage==Stage::Ready && t.stage==Stage::Reserved
                &&& n.readers==m.readers && t.callback==s.callback
            },
            Operation::Wake(w)=>{
                &&& s.callback==Some(w) && t.callback.is_none() && m==n && s.stage==t.stage
            },
            Operation::Other=>{
                &&& t.callback==s.callback && s.stage==t.stage
                &&& n.readers==m.readers && n.observer==m.observer
            },
        }
    }
}

enum Task { Probe,Release(int),Report(int),Wake,Poll,Reserve,Done }
spec fn responsible<T,W>(s:DrainState<T,W>)->Task {
    if s.callback.is_some() { Task::Wake }
    else if s.stage==Stage::Probe { Task::Probe }
    else if !s.lock.readers@@.is_empty() {
        let id=s.lock.readers@@.dom().choose();
        if s.lock.readers@@[id].0 {Task::Release(id)} else {Task::Report(id)}
    } else if s.stage==Stage::Waiting { Task::Poll }
    else if s.stage==Stage::Ready { Task::Reserve }
    else { Task::Done }
}
spec fn operation_role<W>(op:Operation<W>)->Task {
    match op {
        Operation::Release(id)=>Task::Release(id),
        Operation::Report(id,_)=>Task::Report(id),
        Operation::Probe=>Task::Probe,
        Operation::Poll(_,_)=>Task::Poll,
        Operation::Reserve=>Task::Reserve,
        Operation::Wake(_)=>Task::Wake,
        Operation::Other=>Task::Done,
    }
}
spec fn scheduled<T,W>()->ActionPred<DrainState<T,W>>{
    |s:DrainState<T,W>,t:DrainState<T,W>|responsible(s)==Task::Done || responsible(s)==operation_role(t.last)
}
spec fn outstanding<T,W>(s:DrainState<T,W>)->nat {
    2*(active(s.lock.readers@@).len()+s.lock.readers@@.dom().len())
        +(if s.callback.is_some() {1nat}else{0nat})
        +match s.stage {Stage::Probe=>3nat,Stage::Waiting=>2nat,Stage::Ready=>1nat,Stage::Reserved=>0nat}
}

proof fn drain_descent<T,W>(s:DrainState<T,W>,t:DrainState<T,W>)
    requires drain_step()(s,t),
    ensures outstanding(t)<=outstanding(s),
        scheduled()(s,t) && outstanding(s)>0 ==> outstanding(t)<outstanding(s),
        outstanding(t)==outstanding(s) ==> responsible(t)==responsible(s),
{
    match t.last {
        Operation::Release(id)=>{
            assert(active(s.lock.readers@@).contains(id));
            assert(active(t.lock.readers@@) =~= active(s.lock.readers@@).remove(id));
            assert(t.lock.readers@@.dom() =~= s.lock.readers@@.dom());
        },
        Operation::Report(id,_)=>{
            assert(active(t.lock.readers@@) =~= active(s.lock.readers@@));
            assert(t.lock.readers@@.dom() =~= s.lock.readers@@.dom().remove(id));
        },
        _=>{},
    }
}
}

mod reader_service { include!("role_progress.rs"); }

verus! {
spec fn drain_duties<T,W>()->reader_service::Duties<DrainState<T,W>,Task>{
    reader_service::Duties {
        next:drain_step(),
        service:scheduled(),
        role:|s:DrainState<T,W>|responsible(s),
        rank:|s:DrainState<T,W>|outstanding(s),
    }
}

// These are labels of scheduled inputs. Only drain_step constrains the
// outcome of an input. Fairness never requires a successful poll.
proof fn drain_obligations<T,W>()
    ensures drain_duties::<T,W>().valid(),
{
    assert forall|s:DrainState<T,W>| #[trigger] enabled(scheduled())(s) by {
        let last=match responsible(s) {
            Task::Probe=>Operation::Probe,
            Task::Release(id)=>Operation::Release(id),
            Task::Report(id)=>Operation::Report(id,None),
            Task::Poll=>Operation::Poll(arbitrary(),None),
            Task::Reserve=>Operation::Reserve,
            Task::Wake=>Operation::Wake(arbitrary()),
            Task::Done=>Operation::Other,
        };
        assert(scheduled()(s,DrainState{last,..s}));
    }
    assert forall|s:DrainState<T,W>,t:DrainState<T,W>| #[trigger] drain_step()(s,t) implies {
        &&& outstanding(t)<=outstanding(s)
        &&& scheduled()(s,t) && outstanding(s)>0 ==> outstanding(t)<outstanding(s)
        &&& outstanding(s)==outstanding(t) ==> responsible(t)==responsible(s)
    } by {drain_descent(s,t);}
}

spec fn writer_settled<T,W>()->StatePred<DrainState<T,W>> {
    |s:DrainState<T,W>| {
        &&& s.stage==Stage::Reserved && s.lock.writer==Some(s.lock.data@.pptr())
        &&& s.lock.readers@@.is_empty() && s.lock.strong@.value()==1 && s.lock.refs==1
        &&& s.lock.observer.is_none() && s.callback.is_none()
    }
}

proof fn settled<T,W>(s:DrainState<T,W>)
    requires draining(s),
    ensures (outstanding(s)==0)==writer_settled()(s),
{
    if s.stage==Stage::Reserved {
        assert(s.lock.refs==1);
        assert(s.lock.readers@@.dom().len()==0);
        assert(s.lock.readers@@.is_empty());
    }
}

proof fn physical_exclusivity<T,W>(model:TempPred<DrainState<T,W>>)
    requires model.entails(always(lift_action(drain_step()))),
        forall|r:Task| #[trigger] model.entails(weak_fairness(drain_duties().duty(r))),
    ensures model.entails(lift_state(|s:DrainState<T,W>|s.stage==Stage::Probe)
        .leads_to(always(lift_state(writer_settled())))),
{
    let d=drain_duties::<T,W>();
    drain_obligations::<T,W>();
    let p=|n:nat|lift_state(d.below(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        d.serve_current(model,n);
    }
    leads_to_rank_step_one(model,p);
    let live=lift_state(|s:DrainState<T,W>|s.stage==Stage::Probe);
    let done=lift_state(writer_settled::<T,W>());
    let step=lift_action(drain_step::<T,W>());
    assert forall|e:Execution<DrainState<T,W>>| #[trigger] step.satisfied_by(e) implies
        p(0).implies(done).satisfied_by(e) by {settled(e.head());}
    always_weaken(model,step,p(0).implies(done));
    always_implies_to_leads_to(model,p(0),done);
    assert forall|n:nat| #[trigger] model.entails(p(n).leads_to(done)) by {
        assert(model.entails(p(n).leads_to(p(0))));
        leads_to_trans(model,p(n),p(0),done);
    }
    leads_to_exists_intro(model,p,done);
    assert forall|e:Execution<DrainState<T,W>>| #[trigger] live.satisfied_by(e) implies
        tla_exists(p).satisfied_by(e) by {assert(p(outstanding(e.head())).satisfied_by(e));}
    entails_implies_leads_to(model,live,tla_exists(p));
    leads_to_trans(model,live,tla_exists(p),done);
    assert forall|e:Execution<DrainState<T,W>>| #[trigger] step.satisfied_by(e) implies
        done.and(step).implies(later(done)).satisfied_by(e) by {
        settled(e.head());
        settled(e.head_next());
        drain_descent(e.head(),e.head_next());
    }
    always_weaken(model,step,done.and(step).implies(later(done)));
    leads_to_stable(model,step,live,done);
}
}

// Replay an individual serialized cut. The history label is built from
// the actual argument and the returned right, never supplied by a caller.
verus! {
fn release_cut<T,W>(m:&mut Turnstile<T,W>,reader:Tracked<Reader<T>>,Ghost(s):Ghost<DrainState<T,W>>)
    ->(debt:Tracked<Reader<T>>)
    requires draining(s),s.lock==*old(m),old(m).issued(reader@,true),
    ensures final(m).issued(debt@,false),debt@.key()==reader@.key(),
        drain_step()(s,DrainState{lock:*final(m),last:Operation::Release(reader@.key()),..s}),
{
    proof {reader.borrow().agree(m.readers.borrow());}
    m.release(reader)
}

fn report_cut<T,W>(m:&mut Turnstile<T,W>,debt:Tracked<Reader<T>>,Ghost(s):Ghost<DrainState<T,W>>)
    ->(wake:Option<W>)
    requires draining(s),s.lock==*old(m),old(m).issued(debt@,false),
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Report(debt@.key(),wake),callback:wake,..s}),
{
    proof {
        debt.borrow().agree(m.readers.borrow());
        assert(m.readers@@.dom().contains(debt@.key()));
        assert(m.readers@@.dom().len()>0);
    }
    m.finish(debt)
}

fn initial_cut<T,W>(m:&mut Turnstile<T,W>,Ghost(s):Ghost<DrainState<T,W>>)->(ready:bool)
    requires draining(s),s.lock==*old(m),s.stage==Stage::Probe,
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Probe,
        stage:if ready {Stage::Reserved}else{Stage::Waiting},..s}),
{
    let ready=m.first_probe();
    assert(ready==(m.refs==1));
    ready
}

fn recheck_cut<T,W>(m:&mut Turnstile<T,W>,next:W,Ghost(s):Ghost<DrainState<T,W>>)
    ->(out:(bool,Option<W>))
    requires draining(s),s.lock==*old(m),s.stage==Stage::Waiting,
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Poll(next,out.1),
        stage:if out.0 {Stage::Ready}else{Stage::Waiting},..s}),
        out.0==old(m).readers@@.is_empty(), final(m).slot==old(m).slot,
{
    let result=wait_writer(m.refs,&mut m.observer,next);
    assert(result.0==m.readers@@.is_empty());
    result
}

fn reserve_cut<T,W>(m:&mut Turnstile<T,W>,Ghost(s):Ghost<DrainState<T,W>>)
    requires draining(s),s.lock==*old(m),s.stage==Stage::Ready,
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Reserve,stage:Stage::Reserved,..s}),
        final(m).writer==old(m).slot,final(m).writer.is_some(),final(m).slot.is_none(),
{
    m.writer=reserve(&mut m.slot,m.refs);
}

proof fn callback_cut<T,W>(s:DrainState<T,W>,wake:W)
    requires draining(s),s.callback==Some(wake),
    ensures drain_step()(s,DrainState{last:Operation::Wake(wake),callback:None,..s}),
{}
}

verus! {
spec fn after_admission<T,W>(m:Turnstile<T,W>)->DrainState<T,W> {
    DrainState{lock:m,stage:Stage::Probe,last:Operation::Other,callback:None}
}

fn selected_writer<T,W>(m:&mut Turnstile<T,W>,ticket:u128,wake:u128)->(out:u128)
    requires old(m).inv(),old(m).gate.calls().contains_pair(ticket,Turn::Write),
        !old(m).gate.queue().contains_key(ticket),
    ensures draining(after_admission(*final(m))),out==wake,
        final(m).data==old(m).data,final(m).readers==old(m).readers,
{
    m.accept_writer(ticket,wake)
}

// Calls arriving at the held gate may queue, refresh, cancel or probe.
// They cannot change the observer, the callback or the protected payload.
fn gate_interference<T,W>(m:&mut Turnstile<T,W>,Ghost(s):Ghost<DrainState<T,W>>,
    request:Result<Turn,u128>,wake:u128,probe:Option<Turn>,cancel:Option<u128>)
    requires draining(s),s.lock==*old(m),
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Other,..s}),
{
    if let Some(id)=cancel {
        m.cancel_gate(id);
    } else if let Some(turn)=probe {
        let ok=m.try_gate(turn);
        assert(!ok);
    } else {
        m.poll_gate(request,wake);
    }
}

// The pending writer wakes independently before the detached observer
// returns. An unrelated gate admission attempt occurs between Drain::poll
// and reservation. Reclaim the selected observer once outside that gap.
fn delayed_settlement<T,W>(m:&mut Turnstile<T,PPtr<W>>,reader:Tracked<Reader<T>>,wake:W)
    ->(out:W)
    requires draining(after_admission(*old(m))),old(m).refs==2,old(m).issued(reader@,true),
    ensures out==wake,final(m).writer==old(m).slot,final(m).refs==1,
        final(m).readers@@.is_empty(),final(m).observer.is_none(),final(m).inv(),
{
    let (ptr,Tracked(ownership))=PPtr::new(wake);
    let ghost initial=after_admission(*m);
    let fast=initial_cut(m,Ghost(initial));
    assert(!fast);
    let ghost probe=DrainState{lock:*m,last:Operation::Probe,stage:Stage::Waiting,..initial};
    let (early,old)=recheck_cut(m,ptr,Ghost(probe));
    assert(!early && old.is_none());
    let ghost queued=DrainState{lock:*m,last:Operation::Poll(ptr,None),..probe};
    let debt=release_cut(m,reader,Ghost(queued));
    let ghost released=DrainState{lock:*m,last:Operation::Release(reader@.key()),..queued};
    let detached=report_cut(m,debt,Ghost(released)).unwrap();
    assert(detached==ptr);
    let ghost reported=DrainState{lock:*m,last:Operation::Report(debt@.key(),Some(ptr)),
        callback:Some(ptr),..released};
    let (ready,unused)=recheck_cut(m,ptr,Ghost(reported));
    assert(ready && unused==Some(ptr));
    let ghost passed=DrainState{lock:*m,last:Operation::Poll(ptr,Some(ptr)),stage:Stage::Ready,..reported};
    gate_interference(m,Ghost(passed),Ok(Turn::Read),0,Some(Turn::Read),None);
    let ghost held=DrainState{lock:*m,last:Operation::Other,..passed};
    reserve_cut(m,Ghost(held));
    let ghost reserved=DrainState{lock:*m,last:Operation::Reserve,stage:Stage::Reserved,..held};
    let retired=detached.into_inner(Tracked(ownership));
    proof {
        callback_cut(reserved,ptr);
        assert(writer_settled()(DrainState{last:Operation::Wake(ptr),callback:None,..reserved}));
    }
    retired
}
}
