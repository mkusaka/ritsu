// Semaphore and auto-reset signals differ in accounting, but both send
// a single notification per selection. Keep this detached obligation
// until its adapter has run, including when a spurious poll wins.
use super::role_progress::Duties;

verus! {
enum Transfer<P> { Waiting, Armed(Staged<P>), Returned(bool) }
enum Change<W> {
    Offer(Option<W>),
    Withdraw(u128,Option<W>,Option<W>),
    Poll(W,Option<W>),
    Resolve(W),
    Return(bool,Option<W>),
    Peer,
}
struct Grant<P,W> {
    key:u128,
    source:P,
    queue:WakeRights<W>,
    transfer:Transfer<P>,
    debt:Option<W>,
    last:Change<W>,
}

spec fn valid_grant<P,W>(s:Grant<P,W>)->bool {
    &&& forall|i:u128| #[trigger] s.queue.contains_key(i) ==> s.queue[i].is_init()
    &&& s.queue.contains_key(s.key) ==> s.transfer==Transfer::Waiting && s.debt.is_none()
    &&& if let Transfer::Armed(d)=s.transfer {
        d.pool==Some(s.source) && d.grant@.value()==s.source
    } else {true}
}
spec fn phase<P,W>(s:Grant<P,W>)->Phase {
    match s.transfer {
        Transfer::Waiting=>position(s.queue,s.key),
        Transfer::Armed(_)=>Phase::Delivering,
        Transfer::Returned(ok)=>Phase::Complete(ok),
    }
}
spec fn sent<W>(call:Change<W>)->Option<W> {
    match call {
        Change::Offer(w)|Change::Withdraw(_,_,w)|Change::Return(_,w)=>w,
        _=>None,
    }
}
spec fn grant_step<P,W>()->ActionPred<Grant<P,W>>{
    |s:Grant<P,W>,t:Grant<P,W>| {
        &&& valid_grant(s) && valid_grant(t) && t.key==s.key && t.source==s.source
        &&& match t.last {
            Change::Offer(n)=>dispatches(s.queue,t.queue,n) && s.transfer==t.transfer,
            Change::Withdraw(id,retired,n)=>{
                &&& id!=s.key && s.transfer==t.transfer
                &&& cancelled_observer(s.queue,t.queue,id,retired,n)
            },
            Change::Poll(w,old)=>{
                &&& s.transfer==Transfer::Waiting
                &&& if s.queue.contains_key(s.key) {
                    &&& t.queue.contains_key(s.key) && t.queue[s.key].value()==w
                    &&& t.queue.remove(s.key)==s.queue.remove(s.key)
                    &&& old==Some(s.queue[s.key].value())
                } else {
                    &&& t.queue==s.queue && old==Some(w)
                    &&& match t.transfer {Transfer::Armed(_)=>true,_=>false}
                }
            },
            Change::Resolve(w)=>s.debt==Some(w) && t.queue==s.queue && t.transfer==s.transfer,
            Change::Return(ok,n)=>{
                &&& match s.transfer {Transfer::Armed(_)=>true,_=>false}
                &&& t.transfer==Transfer::Returned(ok)
                &&& if ok {t.queue==s.queue && n.is_none()} else {dispatches(s.queue,t.queue,n)}
            },
            Change::Peer=>{
                &&& t.transfer==s.transfer
                &&& right_at(s.queue,s.key)==right_at(t.queue,s.key)
                &&& forall|i:u128| #[trigger] s.queue.contains_key(i) && i<s.key ==> t.queue.contains_key(i)
                &&& forall|i:u128| #[trigger] t.queue.contains_key(i)
                    && !s.queue.contains_key(i) ==> s.key<i
            },
        }
        &&& t.debt==if let Change::Resolve(_)=t.last {None}
            else if s.queue.contains_key(s.key) && !t.queue.contains_key(s.key) {sent(t.last)}
            else {s.debt}
    }
}

spec fn grant_label<P,W>(s:Grant<P,W>,c:Change<W>)->Input {
    match c {
        Change::Offer(_)=>Input::Offer,
        Change::Withdraw(id,_,_)=>withdraw_input(s.queue,id,s.key),
        Change::Poll(_,_)=>Input::Poll,
        Change::Return(ok,_)=>Input::Return(ok),
        _=>Input::Other,
    }
}
proof fn grant_projection<P,W>(s:Grant<P,W>,t:Grant<P,W>)
    requires grant_step()(s,t),
    ensures phase(t)==transition(phase(s),grant_label(s,t.last)),
        s.queue.contains_key(s.key) && !t.queue.contains_key(t.key) ==> t.debt==Some(s.queue[s.key].value()),
{
    match t.last {
        Change::Withdraw(id,_,_)=>{
            if s.queue.contains_key(id) && s.queue.contains_key(s.key) {
                rank_after_removal(s.queue,id,s.key);
            }
        },
        Change::Poll(_,_)=>{
            assert(s.queue.remove(s.key)==t.queue.remove(s.key));
            assert(ahead(s.queue,s.key) =~= ahead(s.queue.remove(s.key),s.key));
            assert(ahead(t.queue,s.key) =~= ahead(t.queue.remove(s.key),s.key));
        },
        Change::Peer=>{
            assert forall|i:u128| i<s.key implies s.queue.contains_key(i)==t.queue.contains_key(i) by {}
            assert(ahead(s.queue,s.key) =~= ahead(t.queue,s.key));
        },
        _=>{},
    }
}
}

verus! {
enum GrantRole { Source,Callback,Recipient,Disposal }

spec fn grant_role<P,W>(s:Grant<P,W>)->GrantRole {
    if s.debt.is_some() {GrantRole::Callback}
    else {match phase(s) {
        Phase::Queued(_)=>GrantRole::Source,
        Phase::Selected=>GrantRole::Recipient,
        _=>GrantRole::Disposal,
    }}
}
spec fn grant_input<P,W>()->ActionPred<Grant<P,W>>{
    |s:Grant<P,W>,t:Grant<P,W>| if let Some(w)=s.debt {t.last==Change::Resolve(w)}
    else {match phase(s) {
        Phase::Queued(_)=>grant_label(s,t.last)==Input::Offer,
        Phase::Selected=>grant_label(s,t.last)==Input::Poll,
        Phase::Delivering=>match t.last {Change::Return(_,_)=>true,_=>false},
        Phase::Complete(_)=>true,
    }}
}
spec fn grant_work<P,W>(s:Grant<P,W>)->nat {
    remaining(phase(s)) + if s.queue.contains_key(s.key) || s.debt.is_some() {1nat} else {0nat}
}
spec fn protocol<P,W>()->Duties<Grant<P,W>,GrantRole>{
    Duties{next:grant_step(),service:grant_input(),role:|s:Grant<P,W>|grant_role(s),
        rank:|s:Grant<P,W>|grant_work(s)}
}

proof fn service_step<P,W>(s:Grant<P,W>,t:Grant<P,W>)
    requires grant_step()(s,t),
    ensures grant_work(t)<=grant_work(s),
        grant_input()(s,t) && grant_work(s)>0 ==> grant_work(t)<grant_work(s),
        !grant_input()(s,t) ==> grant_role(s)==grant_role(t),
{
    grant_projection(s,t);
    match phase(s) {
        Phase::Queued(_)=>{},
        Phase::Selected=>{},
        Phase::Delivering=>{},
        Phase::Complete(_)=>{},
    }
}

proof fn obligations<P,W>()
    ensures protocol::<P,W>().valid(),
{
    assert forall|s:Grant<P,W>,t:Grant<P,W>| #[trigger] grant_step()(s,t) implies {
        &&& grant_work(t)<=grant_work(s)
        &&& grant_input()(s,t) && grant_work(s)>0 ==> grant_work(t)<grant_work(s)
        &&& !grant_input()(s,t) ==> grant_role(s)==grant_role(t)
    } by {service_step(s,t);}
    assert forall|s:Grant<P,W>| #[trigger] enabled(grant_input())(s) by {
        let last=if let Some(w)=s.debt {Change::Resolve(w)}
        else {match phase(s) {
            Phase::Queued(_)=>Change::Offer(None),
            Phase::Selected=>Change::Poll(arbitrary(),None),
            Phase::Delivering=>Change::Return(true,None),
            _=>Change::Peer,
        }};
        assert(grant_input()(s,Grant{last,..s}));
    }
}
}

verus! {
spec fn active_grant<P,W>()->StatePred<Grant<P,W>>{
    |s:Grant<P,W>|s.transfer==Transfer::Waiting
}
spec fn grant_done<P,W>()->StatePred<Grant<P,W>>{
    |s:Grant<P,W>|s.debt.is_none() && !s.queue.contains_key(s.key)
        && match s.transfer {Transfer::Returned(_)=>true,_=>false}
}

proof fn delivered_credit<P,W>(model:TempPred<Grant<P,W>>)
    requires model.entails(always(lift_action(grant_step()))),
        forall|r:GrantRole| #[trigger] model.entails(weak_fairness(protocol().duty(r))),
    ensures model.entails(lift_state(active_grant()).leads_to(always(lift_state(grant_done())))),
{
    let d=protocol::<P,W>();
    obligations::<P,W>();
    let p=|k:nat|lift_state(d.below(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        d.serve_current(model,k);
    }
    leads_to_rank_step_one(model,p);
    let live=lift_state(active_grant::<P,W>());
    let done=lift_state(grant_done::<P,W>());
    assert(d.below(0) =~= grant_done());
    assert forall|n:nat| #[trigger] model.entails(p(n).leads_to(done)) by {
        assert(model.entails(p(n).leads_to(p(0))));
    }
    leads_to_exists_intro(model,p,done);
    assert forall|ex:Execution<Grant<P,W>>| #[trigger] live.satisfied_by(ex) implies
        tla_exists(p).satisfied_by(ex) by {assert(p(grant_work(ex.head())).satisfied_by(ex));}
    entails_implies_leads_to(model,live,tla_exists(p));
    leads_to_trans(model,live,tla_exists(p),done);
    let next=lift_action(grant_step::<P,W>());
    assert forall|e:Execution<Grant<P,W>>| #[trigger] next.satisfied_by(e) implies
        done.and(next).implies(later(done)).satisfied_by(e) by {
        service_step(e.head(),e.head_next());
    }
    always_weaken(model,next,done.and(next).implies(later(done)));
    leads_to_stable(model,next,live,done);
}
}
