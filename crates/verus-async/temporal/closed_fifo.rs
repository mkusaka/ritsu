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
        old(q).closed,old(q).wn<u128::MAX,started(old(s),cut),
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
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
        old(q).closed,old(q).rn<u128::MAX,started(old(s),cut),
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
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
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        bound_token(&final(s).writes,&out.1@,&out.0),
        cohort(old(s),cut)==cohort(final(s),cut),
{
    proof {fresh_after(s.writes.live@.dom(),s.writes.next,cut.writes);}
    begin_writer(q,Tracked(&mut *s),value)
}

fn later_receive<T,W>(q:&Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,Ghost(cut):Ghost<Cut>)
    ->(out:(Suspended<(),false>,Tracked<Token<()>>))
    requires coupled(q,old(s)),q.closed,started(old(s),cut),
    ensures coupled(q,final(s)),started(final(s),cut),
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
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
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
    ensures coupled(final(q),final(s)),final(q).closed,started(final(s),cut),
        retirements()(cohort(old(s),cut),cohort(final(s),cut)),
        cohort(final(s),cut)==handled(cohort(old(s),cut),Turn::Read(h.key())),
        final(s).rights==old(s).rights,
{
    let out=withdraw_reader(q,Tracked(&mut *s),state,Tracked(h));
    proof {left(old(s),s,cut,h.key(),false);}
    out
}
}
