// Snapshot all outstanding calls when the queue seals. New calls after
// closure are unrestricted and cannot increase this cohort's rank.
verus! {
struct Cohort { reads:Set<nat>,writes:Set<nat> }
struct Cut { reads:nat,writes:nat }

spec fn population(s:Cohort)->nat { s.reads.len()+s.writes.len() }
// The label records which admitted poll or destructor ran. Fairness
// refers to that input, without testing a post-state count or result.
enum Turn { Read(nat), Write(nat), Other }
struct Sample { live:Cohort,last:Turn }
spec fn handled(c:Cohort,turn:Turn)->Cohort {
    match turn {
        Turn::Read(k)=>Cohort{reads:c.reads.remove(k),..c},
        Turn::Write(k)=>Cohort{writes:c.writes.remove(k),..c},
        Turn::Other=>c,
    }
}
spec fn below(n:nat)->StatePred<Sample>{|s:Sample|population(s.live)<=n}
spec fn retirements()->ActionPred<Cohort> {
    |s:Cohort,t:Cohort|t.reads.subset_of(s.reads) && t.writes.subset_of(s.writes)
}
spec fn sealed_step()->ActionPred<Sample> {
    |s:Sample,t:Sample|t.live==handled(s.live,t.last)
}
spec fn admitted()->ActionPred<Sample> {
    |s:Sample,t:Sample|population(s.live)==0 || match t.last {
        Turn::Read(k)=>s.live.reads.contains(k),
        Turn::Write(k)=>s.live.writes.contains(k),
        Turn::Other=>false,
    }
}

proof fn cohort_drains(model:TempPred<Sample>,n:nat)
    requires model.entails(always(lift_action(sealed_step()))),
        model.entails(weak_fairness(admitted())),
    ensures model.entails(lift_state(below(n)).leads_to(lift_state(below(0)))),
        forall|s:Sample| #[trigger] below(0)(s)==(s.live.reads.is_empty() && s.live.writes.is_empty()),
{
    assert forall|s:Sample,t:Sample| #[trigger] sealed_step()(s,t) implies
        population(t.live)<=population(s.live) &&
        (admitted()(s,t) && population(s.live)>0 ==> population(t.live)<population(s.live)) by {
        match t.last {
            Turn::Read(k)=>{},
            Turn::Write(k)=>{},
            Turn::Other=>{},
        }
    }
    let p=|k:nat|lift_state(below(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:Sample| #[trigger] below(k)(s) implies enabled(admitted())(s) by {
            let last=if !s.live.reads.is_empty() {Turn::Read(s.live.reads.choose())}
                else if !s.live.writes.is_empty() {Turn::Write(s.live.writes.choose())}
                else {Turn::Other};
            let t=Sample{last,live:handled(s.live,last)};
            assert(admitted()(s,t) && sealed_step()(s,t));
        }
        wf1(model,sealed_step(),admitted(),below(k),below((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(n).leads_to(p(0))));
}

spec fn old_calls(keys:Set<nat>,cut:nat)->Set<nat>{keys.filter(|id:nat|id<cut)}
spec fn cohort<T>(s:&Session<T>,cut:Cut)->Cohort{
    Cohort{reads:old_calls(s.reads.live@.dom(),cut.reads),writes:old_calls(s.writes.live@.dom(),cut.writes)}
}
spec fn started<T>(s:&Session<T>,cut:Cut)->bool {
    cut.reads<=s.reads.next && cut.writes<=s.writes.next
}

proof fn fresh_after(keys:Set<nat>,k:nat,cut:nat)
    requires k>=cut,
    ensures old_calls(keys.insert(k),cut)==old_calls(keys,cut),
{
    assert(old_calls(keys.insert(k),cut) =~= old_calls(keys,cut));
}
proof fn leave(keys:Set<nat>,k:nat,cut:nat)
    ensures old_calls(keys.remove(k),cut)==old_calls(keys,cut).remove(k),
{
    assert(old_calls(keys.remove(k),cut) =~= old_calls(keys,cut).remove(k));
}

proof fn left<T>(s:&Session<T>,t:&Session<T>,cut:Cut,k:nat,write:bool)
    requires started(s,cut),t.writes.next==s.writes.next,t.reads.next==s.reads.next,
        if write {
            t.writes.live@.dom()==s.writes.live@.dom().remove(k) && t.reads.live@.dom()==s.reads.live@.dom()
        } else {
            t.reads.live@.dom()==s.reads.live@.dom().remove(k) && t.writes.live@.dom()==s.writes.live@.dom()
        },
    ensures started(t,cut),retirements()(cohort(s,cut),cohort(t,cut)),
        cohort(t,cut)==handled(cohort(s,cut),if write {Turn::Write(k)}else{Turn::Read(k)}),
{
    let a=cohort(s,cut);
    let b=cohort(t,cut);
    if write {
        leave(s.writes.live@.dom(),k,cut.writes);
        assert(a.writes.contains(k) ==> b.writes==a.writes.remove(k));
    } else {
        leave(s.reads.live@.dom(),k,cut.reads);
        assert(a.reads.contains(k) ==> b.reads==a.reads.remove(k));
    }
}

fn snapshot<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,discard:bool)
    ->(out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<Vec<T>>,Ghost<Cut>))
    requires coupled(old(q),old(s)),
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),out.2@),
        if discard {out.1.is_some() && out.1.unwrap()@==view_values(old(s).rights.fifo)
                && final(s).rights.fifo.len()==0}
            else {out.1.is_none() && final(s).rights.fifo==old(s).rights.fifo},
        cohort(final(s),out.2@).reads==old(s).reads.live@.dom(),
        cohort(final(s),out.2@).writes==old(s).writes.live@.dom(),
        final(q).writers@.is_empty(),final(q).readers@.is_empty(),
        final(s).reads==old(s).reads,final(s).writes==old(s).writes,
{
    let ghost cut=Cut{reads:s.reads.next,writes:s.writes.next};
    let (wakes,retired)=close_session(q,Tracked(&mut *s),discard);
    proof {
        assert(cohort(s,cut).reads =~= old(s).reads.live@.dom());
        assert(cohort(s,cut).writes =~= old(s).writes.live@.dom());
    }
    (wakes,retired,Ghost(cut))
}

fn sealed_writer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,wake:W,Ghost(cut):Ghost<Cut>)
    ->(out:T)
    requires coupled(old(q),old(s)),bound_token(&old(s).writes,&h,old(state)),
        old(q).closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Send(h.key())),
        coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        retirements()(cohort(old(s),cut),cohort(final(s),cut)),
        cohort(final(s),cut)==handled(cohort(old(s),cut),Turn::Write(h.key())),
        out==old(s).rights.private[h.key()].value(),
{
    let (done,Tracked(token),_,_,_)=write_poll(q,Tracked(&mut *s),state,Tracked(h),wake,true);
    assert(token.is_none());
    proof {left(old(s),s,cut,h.key(),true);}
    done.unwrap().unwrap_err()
}

fn sealed_reader<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<(),false>,Tracked(h):Tracked<Token<()>>,wake:W,Ghost(cut):Ghost<Cut>)
    ->(out:Option<T>)
    requires coupled(old(q),old(s)),bound_token(&old(s).reads,&h,old(state)),
        old(q).closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Read(h.key(),out)),
        coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        retirements()(cohort(old(s),cut),cohort(final(s),cut)),
        cohort(final(s),cut)==handled(cohort(old(s),cut),Turn::Read(h.key())),
        if old(s).rights.fifo.len()==0 {out.is_none()}
        else {out==Some(old(s).rights.fifo[0].value())},
{
    let (done,Tracked(token),_,_)=read_poll(q,Tracked(&mut *s),state,Tracked(h),wake);
    assert(token.is_none());
    proof {left(old(s),s,cut,h.key(),false);}
    done.unwrap()
}

fn later_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    value:T,Ghost(cut):Ghost<Cut>)->(out:(Suspended<PPtr<T>,true>,Tracked<Token<PPtr<T>>>))
    requires coupled(old(q),old(s)),old(q).closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Fresh),
        coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        bound_token(&final(s).writes,&out.1@,&out.0),
        cohort(old(s),cut)==cohort(final(s),cut),
{
    proof {fresh_after(s.writes.live@.dom(),s.writes.next,cut.writes);}
    begin_writer(q,Tracked(&mut *s),value)
}

fn later_receive<T,W>(q:&Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,Ghost(cut):Ghost<Cut>)
    ->(out:(Suspended<(),false>,Tracked<Token<()>>))
    requires coupled(q,old(s)),q.closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Fresh),
        coupled(q,final(s)),started(final(s),cut),
        bound_token(&final(s).reads,&out.1@,&out.0),
        cohort(old(s),cut)==cohort(final(s),cut),
{
    proof {fresh_after(s.reads.live@.dom(),s.reads.next,cut.reads);}
    begin_reader(q,Tracked(&mut *s))
}

fn drop_writer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,Ghost(cut):Ghost<Cut>)
    ->(out:(T,Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).writes,&h,&state),
        old(q).closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Send(h.key())),
        coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        retirements()(cohort(old(s),cut),cohort(final(s),cut)),
        cohort(final(s),cut)==handled(cohort(old(s),cut),Turn::Write(h.key())),
        out.0==old(s).rights.private[h.key()].value(),
{
    let out=withdraw_writer(q,Tracked(&mut *s),state,Tracked(h));
    proof {left(old(s),s,cut,h.key(),true);}
    out
}

fn drop_reader<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:Suspended<(),false>,Tracked(h):Tracked<Token<()>>,Ghost(cut):Ghost<Cut>)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).reads,&h,&state),
        old(q).closed,started(old(s),cut),
    ensures shifted(old(s),final(s),cut,Exit::Cancel(h.key())),
        coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        retirements()(cohort(old(s),cut),cohort(final(s),cut)),
        cohort(final(s),cut)==handled(cohort(old(s),cut),Turn::Read(h.key())),
        final(s).rights==old(s).rights,
{
    let out=withdraw_reader(q,Tracked(&mut *s),state,Tracked(h));
    proof {left(old(s),s,cut,h.key(),false);}
    out
}
}

// The call set is frozen at closure. Later reads may drain the same
// payload sequence, even after every pre-close call has gone away.
use super::role_progress::Duties as ExitDuties;
verus! {
enum Exit<T> { Read(nat,Option<T>), Cancel(nat), Send(nat), Batch(Seq<T>), Discard(Seq<T>), Fresh }
struct Inventory<T> {
    calls:Cohort,
    fifo:Seq<PointsTo<T>>,
    last:Exit<T>,
}

spec fn shift<T>()->ActionPred<Inventory<T>> {
    |s:Inventory<T>,t:Inventory<T>|match t.last {
        Exit::Read(k,v)=>{
            &&& t.calls==handled(s.calls,Turn::Read(k))
            &&& if s.fifo.len()>0 {
                t.fifo==s.fifo.drop_first() && v==Some(s.fifo[0].value())
            } else {t.fifo==s.fifo && v.is_none()}
        },
        Exit::Cancel(k)=>t.calls==handled(s.calls,Turn::Read(k)) && t.fifo==s.fifo,
        Exit::Send(k)=>t.calls==handled(s.calls,Turn::Write(k)) && t.fifo==s.fifo,
        Exit::Batch(v)|Exit::Discard(v)=>t.calls==s.calls && t.fifo.len()==0 && v==view_values(s.fifo),
        Exit::Fresh=>t.calls==s.calls && t.fifo==s.fifo,
    }
}
spec fn inventory<T>(s:&Session<T>,cut:Cut,last:Exit<T>)->Inventory<T> {
    Inventory{calls:cohort(s,cut),fifo:s.rights.fifo,last}
}
spec fn shifted<T>(s:&Session<T>,t:&Session<T>,cut:Cut,last:Exit<T>)->bool {
    shift()(inventory(s,cut,Exit::Fresh),inventory(t,cut,last))
}
fn drain_closed<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    Ghost(cut):Ghost<Cut>,discard:bool)->(out:Vec<T>)
    requires coupled(old(q),old(s)),old(q).closed,started(old(s),cut),
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        shifted(old(s),final(s),cut,if discard {Exit::Discard(out@)} else {Exit::Batch(out@)}),
        out@==view_values(old(s).rights.fifo),final(s).rights.fifo.len()==0,
{
    if discard {
        let (callbacks,remaining)=close_session(q,Tracked(&mut *s),true);
        assert(callbacks.is_none());
        remaining.unwrap()
    } else {
        let (values,wake)=drain_session(q,Tracked(&mut *s));
        assert(wake.is_none());
        values
    }
}
}

// A callback may reenter a sealed channel. Call removal and payload
// consumption proceed independently of the outstanding dispatch.
verus! {
enum Cleanup { Queue, Visit, Return(bool) }
struct Closing<T> {
    items:Inventory<T>,
    dispatch:Dispatch,
    last:Cleanup,
}
enum ExitRole { Iterator, Callback, Reader(nat), Writer(nat), Consumer, Done }

spec fn close_next<T>()->ActionPred<Closing<T>> {
    |s:Closing<T>,t:Closing<T>|match t.last {
        Cleanup::Queue=>s.dispatch==t.dispatch && shift()(s.items,t.items),
        Cleanup::Visit=>s.items==t.items && !s.dispatch.calling && work(s.dispatch)>0
            && t.dispatch==advance_dispatch(s.dispatch,false,true),
        Cleanup::Return(fail)=>s.items==t.items && s.dispatch.calling
            && t.dispatch==advance_dispatch(s.dispatch,fail,false),
    }
}
spec fn close_work<T>(s:Closing<T>)->nat {
    population(s.items.calls)+s.items.fifo.len()+work(s.dispatch)
}
spec fn close_role<T>(s:Closing<T>)->ExitRole {
    let c=s.items.calls;
    if s.dispatch.calling {ExitRole::Callback}
    else if work(s.dispatch)>0 {ExitRole::Iterator}
    else if !c.reads.is_empty() {ExitRole::Reader(c.reads.choose())}
    else if !c.writes.is_empty() {ExitRole::Writer(c.writes.choose())}
    else if s.items.fifo.len()>0 {ExitRole::Consumer}
    else {ExitRole::Done}
}
spec fn close_service<T>()->ActionPred<Closing<T>> {
    |s:Closing<T>,t:Closing<T>|match close_role(s) {
        ExitRole::Iterator=>t.last==Cleanup::Visit,
        ExitRole::Callback=>t.last is Return,
        ExitRole::Reader(k)=>t.last==Cleanup::Queue && match t.items.last {
            Exit::Read(id,_)|Exit::Cancel(id)=>id==k,
            _=>false,
        },
        ExitRole::Writer(k)=>t.last==Cleanup::Queue && t.items.last==Exit::Send(k),
        ExitRole::Consumer=>t.last==Cleanup::Queue &&
            (t.items.last is Read || t.items.last is Batch || t.items.last is Discard),
        ExitRole::Done=>true,
    }
}
spec fn clean<T>()->StatePred<Closing<T>> {
    |s:Closing<T>|s.items.fifo.len()==0 && s.items.calls.reads.is_empty()
        && s.items.calls.writes.is_empty() && !s.dispatch.calling
        && s.dispatch.reads==0 && s.dispatch.writes==0
}
spec fn close_duties<T>()->ExitDuties<Closing<T>,ExitRole> {
    ExitDuties{next:close_next(),role:|s:Closing<T>|close_role(s),
        rank:|s:Closing<T>|close_work(s),service:close_service()}
}

proof fn close_descent<T>(s:Closing<T>,t:Closing<T>)
    requires close_next()(s,t),
    ensures close_work(t)<=close_work(s),
        close_work(s)>0 && close_service()(s,t) ==> close_work(t)<close_work(s),
        close_work(s)==close_work(t) ==> close_role(s)==close_role(t),
        clean()(s)==(close_work(s)==0),clean()(t)==(close_work(t)==0),
{
    let c=s.items.calls;
    if !c.reads.is_empty() {assert(c.reads.contains(c.reads.choose()));}
    if !c.writes.is_empty() {assert(c.writes.contains(c.writes.choose()));}
    match t.last {
        Cleanup::Visit=>{if s.dispatch.reads>0 {}else{assert(s.dispatch.writes>0);}},
        Cleanup::Return(_)=>{},
        Cleanup::Queue=>{
            match t.items.last {
                Exit::Read(k,_)|Exit::Cancel(k)=>{
                    if !c.reads.contains(k) {assert(c.reads.remove(k) =~= c.reads);}
                },
                Exit::Send(k)=>{
                    if !c.writes.contains(k) {assert(c.writes.remove(k) =~= c.writes);}
                },
                _=>{},
            }
        },
    }
}

proof fn close_progress<T>(model:TempPred<Closing<T>>)
    requires model.entails(always(lift_action(close_next()))),
        forall|r:ExitRole| #[trigger] model.entails(weak_fairness(close_duties().duty(r))),
    ensures model.entails(lift_state(|_:Closing<T>|true).leads_to(always(lift_state(clean())))),
{
    assert forall|s:Closing<T>| #[trigger] enabled(close_service())(s) by {
        let (last,event)=match close_role(s) {
            ExitRole::Iterator=>(Cleanup::Visit,Exit::Fresh),
            ExitRole::Callback=>(Cleanup::Return(false),Exit::Fresh),
            ExitRole::Reader(k)=>(Cleanup::Queue,Exit::Cancel(k)),
            ExitRole::Writer(k)=>(Cleanup::Queue,Exit::Send(k)),
            ExitRole::Consumer=>(Cleanup::Queue,Exit::Discard(view_values(s.items.fifo))),
            ExitRole::Done=>(Cleanup::Queue,Exit::Fresh),
        };
        assert(close_service()(s,Closing{last,items:Inventory{last:event,..s.items},..s}));
    }
    assert forall|s:Closing<T>,t:Closing<T>| #[trigger] close_next()(s,t) implies {
        &&& close_work(t)<=close_work(s)
        &&& close_work(s)>0 && close_service()(s,t) ==> close_work(t)<close_work(s)
        &&& close_work(s)==close_work(t) ==> close_role(s)==close_role(t)
        &&& clean()(s)==(close_work(s)==0) && clean()(t)==(close_work(t)==0)
    } by {close_descent(s,t);}
    close_duties().settle(model,|_:Closing<T>|true,clean());
}
}

verus! {
fn dispatch_closed<T,W>(r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    Ghost(s):Ghost<Closing<T>>)->(out:(u128,W))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        s.dispatch==dispatch_view(old(r),old(w),false,s.dispatch.failed,s.dispatch.guarded),
        work(s.dispatch)>0,
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),witnesses(final(r)@,*final(rr)),witnesses(final(w)@,*final(wr)),
        close_next()(s,Closing{last:Cleanup::Visit,items:s.items,
            dispatch:dispatch_view(final(r),final(w),true,s.dispatch.failed,s.dispatch.guarded)}),
        if old(r)@.is_empty() {
            old(wr).contains_key(out.0) && out.1==old(wr)[out.0].value() && *final(wr)==old(wr).remove(out.0)
        } else {
            old(rr).contains_key(out.0) && out.1==old(rr)[out.0].value() && *final(rr)==old(rr).remove(out.0)
        },
{
    pull(r,w,Tracked(rr),Tracked(wr),Ghost(s.dispatch.failed),Ghost(s.dispatch.guarded))
}

fn return_closed<T,F>(saved:&mut Option<F>,fault:Option<F>,guarded:bool,Ghost(s):Ghost<Closing<T>>)
    ->(out:Option<F>)
    requires s.dispatch.calling,s.dispatch.failed==old(saved).is_some(),s.dispatch.guarded==guarded,
    ensures close_next()(s,Closing{last:Cleanup::Return(fault.is_some()),items:s.items,
        dispatch:Dispatch{calling:false,failed:final(saved).is_some(),..s.dispatch}}),
        if guarded || old(saved).is_some() {out==fault && *final(saved)==*old(saved)}
            else {out.is_none() && *final(saved)==fault},
{
    callback_return(saved,fault,guarded,Ghost(s.dispatch))
}

proof fn empty_at_cut<T,W,U>(q:&Channel<PPtr<T>,U>,s:&Session<T>,cut:Cut,
    r:&Callbacks<W>,w:&Callbacks<W>,rr:WakeRights<W>,wr:WakeRights<W>,calling:bool,failed:bool,guarded:bool)
    requires coupled(q,s),q.closed,started(s,cut),witnesses(r@,rr),witnesses(w@,wr),
        clean()(Closing{last:Cleanup::Queue,items:inventory(s,cut,Exit::Fresh),
            dispatch:dispatch_view(r,w,calling,failed,guarded)}),
    ensures rr.is_empty(),wr.is_empty(),!calling,r@.is_empty(),w@.is_empty(),
        q.fifo@.len()==0,s.rights.fifo.len()==0,
        forall|k:nat| k<cut.writes ==> !(#[trigger] s.rights.private.contains_key(k)),
        forall|k:nat| k<cut.reads ==> !(#[trigger] s.reads.live@.contains_key(k)),
{
    no_wake_rights(r,w,rr,wr,calling,failed,guarded);
    assert forall|k:nat| k<cut.writes implies !(#[trigger] s.rights.private.contains_key(k)) by {
        assert(!cohort(s,cut).writes.contains(k));
    }
    assert forall|k:nat| k<cut.reads implies !(#[trigger] s.reads.live@.contains_key(k)) by {
        assert(!cohort(s,cut).reads.contains(k));
    }
}
}
