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
