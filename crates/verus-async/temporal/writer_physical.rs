// The gate remains held while a writer clones or retires an observer.
// A later poll can directly reserve before cloning again. Completion
// also requires the last reader's detached notification to have settled.
verus! {
enum Stage { Probe,Waiting,Ready,Reserved }
enum Operation<W> {
    Probe,
    Repoll,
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
            Operation::Repoll=>{
                &&& s.stage==Stage::Waiting && t.stage==if m.refs==1 {Stage::Reserved}else{Stage::Waiting}
                &&& n.readers==m.readers && t.callback==s.callback && n.observer==m.observer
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
        Operation::Repoll=>Task::Poll,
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
        forall|s:DrainState<T,W>| #[trigger] enabled(scheduled())(s),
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
    assert forall|s:DrainState<T,W>,t:DrainState<T,W>| #[trigger] drain_step()(s,t) implies
        writer_settled()(s)==(outstanding(s)==0) && writer_settled()(t)==(outstanding(t)==0)
        by {settled(s); settled(t);}
    d.settle(model,|s:DrainState<T,W>|s.stage==Stage::Probe,writer_settled());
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

// Before cloning, a hit transfers the sole payload. A miss preserves
// the old registration, including a will_wake hit that skips cloning.
fn repoll_cut<T,W>(m:&mut Turnstile<T,W>,Ghost(s):Ghost<DrainState<T,W>>)->(ready:bool)
    requires draining(s),s.lock==*old(m),s.stage==Stage::Waiting,
    ensures drain_step()(s,DrainState{lock:*final(m),last:Operation::Repoll,
        stage:if ready {Stage::Reserved}else{Stage::Waiting},..s}),
        ready==old(m).readers@@.is_empty(),!ready ==> *final(m)==*old(m),
        ready ==> final(m).writer==old(m).slot && final(m).slot.is_none(),
{
    m.writer=reserve(&mut m.slot,m.refs);
    m.writer.is_some()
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

// A final departure racing a refresh selects the old observer. Either
// the writer reserves directly or it must retire a separate, unused clone
// before reservation. The selected callback remains independently owed.
fn delayed_settlement<T,W>(m:&mut Turnstile<T,PPtr<W>>,reader:Tracked<Reader<T>>,wake:W,
    fresh:W,during_clone:bool)->(out:(W,W))
    requires draining(after_admission(*old(m))),old(m).refs==2,old(m).issued(reader@,true),
    ensures out==(wake,fresh),final(m).writer==old(m).slot,final(m).refs==1,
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
    if during_clone {
        let hit=repoll_cut(m,Ghost(queued));
        assert(!hit);
    }
    let debt=release_cut(m,reader,Ghost(queued));
    let ghost released=DrainState{lock:*m,last:Operation::Release(reader@.key()),..queued};
    let detached=report_cut(m,debt,Ghost(released)).unwrap();
    assert(detached==ptr);
    let ghost reported=DrainState{lock:*m,last:Operation::Report(debt@.key(),Some(ptr)),
        callback:Some(ptr),..released};
    let unused=if during_clone {
        let (next,Tracked(right))=PPtr::new(fresh);
        let (ready,old)=recheck_cut(m,next,Ghost(reported));
        assert(ready && old==Some(next));
        let ghost passed=DrainState{lock:*m,last:Operation::Poll(next,Some(next)),stage:Stage::Ready,..reported};
        let value=old.unwrap().into_inner(Tracked(right));
        gate_interference(m,Ghost(passed),Ok(Turn::Read),0,Some(Turn::Read),None);
        let ghost held=DrainState{lock:*m,last:Operation::Other,..passed};
        reserve_cut(m,Ghost(held));
        value
    } else {
        let hit=repoll_cut(m,Ghost(reported));
        assert(hit);
        fresh
    };
    let ghost last:Operation<PPtr<W>>=if during_clone {Operation::Reserve}else{Operation::Repoll};
    let ghost reserved=DrainState{lock:*m,last,stage:Stage::Reserved,..reported};
    let retired=detached.into_inner(Tracked(ownership));
    proof {
        callback_cut(reserved,ptr);
        assert(writer_settled()(DrainState{last:Operation::Wake(ptr),callback:None,..reserved}));
    }
    (retired,unused)
}
}

// Before admission, rank the live calls up to and including the target,
// not just the queued wake records. Selecting a call transfers a duty
// from the current owner to that exact future. The future can accept or
// cancel. A later arrival cannot replace it by changing a waker.
verus! {
enum GateEvent { Release, Claim(u128), Cancel(u128), Enqueue(u128), Other }
enum WriterDuty { Holder, Recipient(u128), Drain(Task) }
struct Session<T,W> {
    frame:DrainState<T,W>,
    target:u128,
    admitted:bool,
    event:GateEvent,
}

spec fn session_ok<T,W>(s:Session<T,W>)->bool {
    if s.admitted {draining(s.frame)}
    else {s.frame.lock.inv() && s.frame.lock.gate.calls().contains_pair(s.target,Turn::Write)}
}

spec fn entry<T,W>(m:Turnstile<T,W>,key:u128)->Session<T,W> {
    Session{frame:after_admission(m),target:key,admitted:true,event:GateEvent::Claim(key)}
}

spec fn gate_transition(old:Gate,new:Gate,target:u128,e:GateEvent)->bool {
    match e {
        GateEvent::Release=>old.owner().is_some() && new.owner().is_none() && new.calls()==old.calls(),
        GateEvent::Claim(i)=>{
            &&& old.calls().contains_key(i) && !old.queue().contains_key(i)
            &&& new.calls()==old.calls().remove(i)
            &&& new.owner()==Some(old.calls()[i])
        },
        GateEvent::Cancel(i)=>i!=target && old.calls().contains_key(i)
            && new.calls()==old.calls().remove(i) && new.owner()==old.owner(),
        GateEvent::Enqueue(i)=>i==old.fresh() && new.owner()==old.owner()
            && new.calls().dom()==old.calls().dom().insert(i),
        GateEvent::Other=>new.owner()==old.owner() && new.calls()==old.calls(),
    }
}

spec fn session_step<T,W>()->ActionPred<Session<T,W>>{
    |s:Session<T,W>,t:Session<T,W>|{
        &&& s.target==t.target && session_ok(s) && session_ok(t)
        &&& if s.admitted {
            t.admitted && drain_step()(s.frame,t.frame)
        } else {
            &&& gate_transition(s.frame.lock.gate,t.frame.lock.gate,s.target,t.event)
            &&& t.admitted==(t.event==GateEvent::Claim(s.target))
            &&& t.admitted ==> t==entry(t.frame.lock,s.target)
        }
    }
}
spec fn waiting_prefix(g:Gate,key:u128)->Set<u128> {
    g.calls().dom().filter(|i:u128|i<=key)
}
spec fn session_work<T,W>(s:Session<T,W>)->nat {
    let g=s.frame.lock.gate;
    if s.admitted {outstanding(s.frame)}
    else {4*(usize::MAX as nat)+4+2*waiting_prefix(g,s.target).len()+
        if g.owner().is_some() {1nat}else{0nat}}
}
spec fn session_role<T,W>(s:Session<T,W>)->WriterDuty {
    let g=s.frame.lock.gate;
    if s.admitted {WriterDuty::Drain(responsible(s.frame))}
    else if g.owner().is_some() {WriterDuty::Holder}
    else {WriterDuty::Recipient(g.recipient())}
}
spec fn service_writer<T,W>()->ActionPred<Session<T,W>>{
    |s:Session<T,W>,t:Session<T,W>|match session_role(s) {
        WriterDuty::Holder=>t.event==GateEvent::Release,
        WriterDuty::Recipient(id)=>t.event==GateEvent::Claim(id) || t.event==GateEvent::Cancel(id),
        WriterDuty::Drain(_)=>scheduled()(s.frame,t.frame),
    }
}
spec fn session_protocol<T,W>()->reader_service::Duties<Session<T,W>,WriterDuty>{
    reader_service::Duties{next:session_step(),service:service_writer(),
        role:|s:Session<T,W>|session_role(s),rank:|s:Session<T,W>|session_work(s)}
}

proof fn admission_descent<T,W>(s:Session<T,W>,t:Session<T,W>)
    requires session_step()(s,t),
    ensures session_work(t)<=session_work(s),
        service_writer()(s,t) && session_work(s)>0 ==> session_work(t)<session_work(s),
        session_work(t)==session_work(s) ==> session_role(t)==session_role(s),
{
    let g=s.frame.lock.gate;
    let h=t.frame.lock.gate;
    let key=s.target;
    if s.admitted {
        drain_descent(s.frame,t.frame);
    } else if t.admitted {
        assert(t.frame.lock.refs<=usize::MAX);
        assert(t.frame.lock.strong@.value()<=usize::MAX);
    } else {
        g.pending_turn(key);
        h.pending_turn(key);
        let a=waiting_prefix(g,key);
        let b=waiting_prefix(h,key);
        match t.event {
            GateEvent::Claim(id)=>{
                g.pending_turn(id);
                assert(id<=key);
                assert(a.contains(id));
                assert(b =~= a.remove(id));
            },
            GateEvent::Cancel(id)=>{
                if id<=key {
                    assert(a.contains(id));
                    assert(b =~= a.remove(id));
                } else {assert(a =~= b);}
            },
            _=>{assert(a =~= b);}
        }
        if session_work(t)==session_work(s) && g.owner().is_none() {
            assert(h.owner().is_none());
            assert(a =~= b);
            assert(a.contains(g.recipient()) && b.contains(h.recipient()));
            assert(h.calls().contains_key(g.recipient()));
            assert(g.calls().contains_key(h.recipient()));
            assert(g.recipient()==h.recipient());
        }
    }
}
}

verus! {
spec fn writer_waiting<T,W>()->StatePred<Session<T,W>> {
    |s:Session<T,W>|!s.admitted && s.frame.lock.gate.queue().contains_key(s.target)
}
spec fn writer_completed<T,W>()->StatePred<Session<T,W>> {
    |s:Session<T,W>|s.admitted && writer_settled()(s.frame)
}
proof fn ticket_to_reservation<T,W>(model:TempPred<Session<T,W>>)
    requires model.entails(always(lift_action(session_step()))),
        forall|r:WriterDuty| #[trigger] model.entails(weak_fairness(session_protocol().duty(r))),
    ensures model.entails(lift_state(writer_waiting()).leads_to(always(lift_state(writer_completed())))),
{
    let d=session_protocol::<T,W>();
    drain_obligations::<T,W>();
    assert forall|s:Session<T,W>| #[trigger] enabled(service_writer())(s) by {
        match session_role(s) {
            WriterDuty::Holder=>{assert(service_writer()(s,Session{event:GateEvent::Release,..s}));},
            WriterDuty::Recipient(k)=>{assert(service_writer()(s,Session{event:GateEvent::Claim(k),..s}));},
            WriterDuty::Drain(_)=>{
                assert(enabled(scheduled())(s.frame));
                let frame=choose|f:DrainState<T,W>| #[trigger] scheduled()(s.frame,f);
                assert(service_writer()(s,Session{frame,..s}));
            },
        }
    }
    assert forall|s:Session<T,W>,t:Session<T,W>| #[trigger] session_step()(s,t) implies {
        &&& session_work(t)<=session_work(s)
        &&& service_writer()(s,t) && session_work(s)>0 ==> session_work(t)<session_work(s)
        &&& session_work(s)==session_work(t) ==> session_role(s)==session_role(t)
        &&& writer_completed()(s)==(session_work(s)==0)
        &&& writer_completed()(t)==(session_work(t)==0)
    } by {
        admission_descent(s,t);
        if s.admitted {settled(s.frame);}
        if t.admitted {settled(t.frame);}
    }
    d.settle(model,writer_waiting(),writer_completed());
}
}

// Label changes by the operation that ran, including selected-ticket
// cancellation. Derive the temporal step from the actual before and
// after maps even when a queued peer replaces its wake callback.
verus! {
spec fn waiting<T,W>(m:Turnstile<T,W>,key:u128,e:GateEvent)->Session<T,W> {
    Session{frame:after_admission(m),target:key,admitted:false,event:e}
}
spec fn watches<T,W>(m:Turnstile<T,W>,key:u128)->bool {
    m.inv() && m.gate.calls().contains_pair(key,Turn::Write)
}
spec fn project<T,W>(m:Turnstile<T,W>,n:Turnstile<T,W>,key:u128,e:GateEvent)->bool {
    session_step()(waiting(m,key,GateEvent::Other),waiting(n,key,e))
}
fn enter_session<T,W>(m:&mut Turnstile<T,W>,key:u128,wake:u128)->(out:u128)
    requires watches(*old(m),key),!old(m).gate.queue().contains_key(key),
    ensures session_step()(waiting(*old(m),key,GateEvent::Other),entry(*final(m),key)),out==wake,
{
    m.accept_writer(key,wake)
}
fn peer_claim<T,W>(m:&mut Turnstile<T,W>,key:u128,id:u128,turn:Turn,wake:u128)->(out:u128)
    requires watches(*old(m),key),id!=key,old(m).gate.calls().contains_pair(id,turn),
        !old(m).gate.queue().contains_key(id),
    ensures project(*old(m),*final(m),key,GateEvent::Claim(id)),out==wake,
{
    m.gate.selected_turn(turn,id,wake)
}
fn peer_cancel<T,W>(m:&mut Turnstile<T,W>,key:u128,id:u128)
    ->(out:(Option<u128>,Option<(u128,u128)>))
    requires watches(*old(m),key),id!=key,old(m).gate.calls().contains_key(id),
    ensures project(*old(m),*final(m),key,GateEvent::Cancel(id)),
        old(m).gate.queue().contains_key(key) && !final(m).gate.queue().contains_key(key)
            ==> out.1==Some((key,old(m).gate.queue()[key])),
{
    m.withdraw_gate(id)
}
fn writer_refresh<T,W>(m:&mut Turnstile<T,W>,key:u128,wake:u128)->(out:u128)
    requires watches(*old(m),key),old(m).gate.queue().contains_key(key),
    ensures project(*old(m),*final(m),key,GateEvent::Other),
        out==old(m).gate.queue()[key],final(m).gate.queue()[key]==wake,
{
    m.refresh_waiting_writer(key,wake)
}
fn new_writer<T,W>(m:&mut Turnstile<T,W>,wake:u128)->(out:u128)
    requires old(m).inv(),old(m).gate.owner().is_some() || old(m).gate.calls().dom().len()>0,
        old(m).gate.fresh()<u128::MAX,
    ensures session_ok(waiting(*final(m),out,GateEvent::Other)),
        writer_waiting()(waiting(*final(m),out,GateEvent::Other)),
{
    m.join_turn(Turn::Write,wake)
}
fn peer_arrival<T,W>(m:&mut Turnstile<T,W>,key:u128,turn:Turn,wake:u128)->(out:u128)
    requires watches(*old(m),key),old(m).gate.fresh()<u128::MAX,
    ensures project(*old(m),*final(m),key,GateEvent::Enqueue(out)),key<out,
{
    proof {m.gate.pending_turn(key);}
    assert(m.gate.calls().dom().len()>0);
    m.join_turn(turn,wake)
}
fn release_reader_turn<T,W>(m:&mut Turnstile<T,W>,key:u128)
    ->(out:(Tracked<Reader<T>>,Option<(u128,u128)>))
    requires watches(*old(m),key),old(m).gate.owner()==Some(Turn::Read),old(m).refs<usize::MAX,
    ensures project(*old(m),*final(m),key,GateEvent::Release),
        final(m).issued(out.0@,true),gate_step(old(m).gate,final(m).gate,out.1),
{
    m.reader_handoff()
}
fn release_writer_turn<T,W>(m:&mut Turnstile<T,W>,key:u128,permit:Tracked<GhostPointsTo<(),()>>)
    ->(out:Option<(u128,u128)>)
    requires watches(*old(m),key),old(m).returns@.id()==permit@.id(),
        old(m).gate.owner()==Some(Turn::Write),
    ensures project(*old(m),*final(m),key,GateEvent::Release),
        gate_step(old(m).gate,final(m).gate,out),
{
    m.writer_handoff(permit)
}
}
