// Lift one packed ticket's progress to arbitrarily many finite
// cooperative returns. The budget here is a ghost bound on Pending
// results, independent of the thread-local charge counter.
include!("abort.rs");
include!("../../ritsu/proofs/shared/inline_steps.rs");
include!("../../ritsu/src/ticket_owned.rs");
macro_rules! check_owned {
    (fn take_job<T>($j:ident:&mut Option<T>,$p:ident:bool)->Option<T> $body:block) => {
        verus! {
            fn take_job<T>($j:&mut Option<T>,$p:bool)->(out:Option<T>)
                ensures $p ==> out.is_none() && *final($j)==*old($j),
                    !$p ==> out==*old($j) && final($j).is_none(),
            $body
        }
    };
}
owned_steps!(check_owned);
verus! {
struct Task {
    remaining:nat,
    phase:Abort,
}
spec fn task_rank(s:Task)->nat {
    if s.phase==Abort::Taken {0}
    else if s.phase==Abort::Resolved {1}
    else {12*s.remaining+rank(s.phase)}
}
spec fn waiting(n:nat)->StatePred<Task> {
    |s:Task| legal(s.phase) && task_rank(s)<=n
}
spec fn task_post()->ActionPred<Task> {
    |s:Task,t:Task| s.remaining==t.remaining && posting()(s.phase,t.phase)
}
spec fn task_parent()->ActionPred<Task> {
    |s:Task,t:Task| s.remaining==t.remaining && parent()(s.phase,t.phase)
}
// A wake can arrive before or after Pending. It may already have a
// packed byte by the time the owner returns to its next tick.
spec fn repoll(s:Task,t:Task)->bool {
    &&& s.phase==Abort::Claimed && s.remaining>0
    &&& t.remaining+(if cfg!(unbounded_pending_control) {0int} else {1int})==s.remaining
    &&& match t.phase {
        Abort::Captured|Abort::Owed=>true,
        Abort::Published(n)=>n<7,
        _=>false,
    }
}
spec fn task_owner()->ActionPred<Task> {
    |s:Task,t:Task| repoll(s,t)
        || (s.remaining==t.remaining && owner_service()(s.phase,t.phase))
}
spec fn step_task()->ActionPred<Task> {
    |s:Task,t:Task| s==t || task_post()(s,t) || task_owner()(s,t) || task_parent()(s,t)
}
spec fn selected_action(n:nat)->ActionPred<Task> {
    if n==1 {task_parent()}
    else if n%12==0 || n%12==11 {task_post()}
    else {task_owner()}
}

proof fn pending_reduces(s:Task,t:Task)
    requires repoll(s,t),
    ensures task_rank(t)<task_rank(s),legal(t.phase),
{}
proof fn task_decrease(s:Task,t:Task,n:nat)
    requires n>0,waiting(n)(s),step_task()(s,t),
    ensures waiting(n)(t),selected_action(n)(s,t) ==> waiting((n-1) as nat)(t),
{
    if repoll(s,t) {pending_reduces(s,t);}
    match s.phase {
        Abort::Published(i)=>{
            assert(task_rank(s)%12==i+4);
        }
        _=>{},
    }
}

proof fn selected_enabled(s:Task,n:nat)
    requires n>0,waiting(n)(s),
    ensures enabled(selected_action(n))(s),
{
    let p=if n==1 {Abort::Taken}
        else if n%12==0 || n%12==11 {
            match s.phase {
                Abort::Captured=>Abort::Owed,
                Abort::Owed=>Abort::Published(0),
                _=>s.phase,
            }
        } else {
            match s.phase {
                Abort::Published(i)=>if i==0 {Abort::Claimed} else {Abort::Published((i-1) as nat)},
                Abort::Claimed=>Abort::Cleaning,
                Abort::Cleaning=>Abort::Resolved,
                _=>s.phase,
            }
        };
    assert(selected_action(n)(s,Task{phase:p,..s}));
}
proof fn runnable_progress(model:TempPred<Task>,pending:nat)
    requires model.entails(always(lift_action(step_task()))),
        model.entails(weak_fairness(task_post())),
        model.entails(weak_fairness(task_owner())),
        model.entails(weak_fairness(task_parent())),
    ensures model.entails(lift_state(waiting(12*pending+12)).leads_to(lift_state(waiting(0)))),
        forall|s:Task| #[trigger] waiting(0)(s)==(s.phase==Abort::Taken),
        forall|s:Task|legal(s.phase) && s.remaining<=pending ==> #[trigger] waiting(12*pending+12)(s),
{
    let p=|n:nat|lift_state(waiting(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=waiting(n);
        let b=waiting((n-1) as nat);
        let action=selected_action(n);
        assert forall|s:Task| #[trigger] a(s) implies enabled(action)(s) by {
            selected_enabled(s,n);
        }
        assert forall|s:Task,t:Task|a(s) && #[trigger] step_task()(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {task_decrease(s,t,n);}
        wf1(model,step_task(),action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(12*pending+12).leads_to(p(0))));
}
}

verus! {
// The packet client in abort.rs checks the gate, packed FIFO CAS,
// predecessor removal and coalescing for one service turn. Lift any
// such action to the same turn budget.
proof fn packet_refines(p:Abort,q:Abort,n:nat)
    requires next()(p,q),
    ensures step_task()(Task{remaining:n,phase:p},Task{remaining:n,phase:q}),
        posting()(p,q) ==> task_post()(Task{remaining:n,phase:p},Task{remaining:n,phase:q}),
        owner_service()(p,q) ==> task_owner()(Task{remaining:n,phase:p},Task{remaining:n,phase:q}),
        parent()(p,q) ==> task_parent()(Task{remaining:n,phase:p},Task{remaining:n,phase:q}),
{}

fn keep_pending<C,J>(job:&mut Option<J>,credit:&mut Option<C>,worker:&mut Option<Option<u8>>,
        gate:&PAtomicU8,Tracked(g):Tracked<&mut PermissionU8>,byte:u8,wake:bool,Ghost(n):Ghost<nat>)
        ->(post:bool)
    requires old(job).is_some(),old(credit).is_some(),old(worker).is_some(),n>0,
        old(g).id()==gate.id(),old(g).value()==0,
    ensures *final(job)==*old(job),*final(credit)==*old(credit),*final(worker)==Some(Some(byte)),
        post==wake,final(g).id()==gate.id(),final(g).value()==if wake {1u8} else {0u8},
        task_owner()(Task{remaining:n,phase:Abort::Claimed},
            Task{remaining:(n-1) as nat,phase:if post {Abort::Owed} else {Abort::Captured}}),
{
    let same=matches!(*worker,Some(Some(w)) if w==byte);
    let run=match worker_plan(worker,same) {
        Some(active)=>active,
        None=>arm(worker,byte).0,
    };
    assert(run);
    let post=if wake {packet::notify(gate,Tracked(g))} else {false};
    let ready=settle_poll(credit,Some(Ok(Poll::<()>::Pending)),());
    let retired=take_job(job,ready.is_none());
    assert(retired.is_none());
    post
}

fn terminal<C,T>(credit:&mut Option<C>,payload:Option<T>,Ghost(n):Ghost<nat>)
        ->(out:(C,Option<T>))
    requires old(credit).is_some(),
    ensures final(credit).is_none(),out==(old(credit).unwrap(),payload),
        task_owner()(Task{remaining:n,phase:Abort::Claimed},
            Task{remaining:n,phase:if final(credit).is_none() {Abort::Cleaning} else {Abort::Claimed}}),
{
    terminal_inline(credit,payload,true)
}

fn publish_result<T,W>(worker:&mut Option<Option<u8>>,slot:&mut Slot<Option<T>,W>,
        payload:Option<T>,clean:bool,mask:&PAtomicU8,Tracked(lease):Tracked<&mut PermissionU8>,
        index:u8,Ghost(n):Ghost<nat>)->(out:(Option<W>,Option<T>))
    requires matches!(*old(slot),Slot::Waiting(_)),index<7,
        old(lease).id()==mask.id(),old(lease).value()&(1u8<<index)==0,
    ensures final(worker).is_none(),final(lease).id()==mask.id(),
        final(lease).value()==old(lease).value() | (1u8<<index),
        *old(slot)==Slot::<Option<T>,W>::Waiting(out.0),
        *final(slot)==Slot::<Option<T>,W>::Finished(if clean {payload} else {None}),
        out.1==if clean {None} else {payload},
        task_owner()(Task{remaining:n,phase:Abort::Cleaning},
            Task{remaining:n,phase:if (*final(slot) is Finished)
                && final(lease).value()!=old(lease).value() {Abort::Resolved} else {Abort::Cleaning}}),
{
    let old=mask.fetch_or(Tracked(lease),1u8<<index);
    assert(old!=(old | (1u8<<index))) by(bit_vector)
        requires index<7u8,old & (1u8<<index)==0u8;
    let (deliver,reject)=after_cleanup(payload,None,clean);
    let (_,outcome)=resolve_pair(worker,slot,deliver);
    let Ok(waiter)=outcome else {assert(false);unreachable!()};
    (waiter,if clean {None} else {reject.unwrap()})
}

fn observe_result<T,H,W>(slot:&mut Slot<T,W>,receipt:&mut Option<H>,Ghost(n):Ghost<nat>)
        ->(out:(T,H))
    requires matches!(*old(slot),Slot::Finished(_)),old(receipt).is_some(),
    ensures *final(slot)==Slot::<T,W>::Taken,final(receipt).is_none(),
        *old(slot)==Slot::<T,W>::Finished(out.0),*old(receipt)==Some(out.1),
        task_parent()(Task{remaining:n,phase:Abort::Resolved},
            Task{remaining:n,phase:if final(receipt).is_none() && *final(slot)==Slot::<T,W>::Taken {
                Abort::Taken
            } else {Abort::Resolved}}),
{
    let (previous,_)=observe(slot,None);
    let handle=release_receipt(receipt,&previous).unwrap();
    match previous {
        Slot::Finished(v)=>(v,handle),
        _=>{assert(false);unreachable!()}
    }
}
}
