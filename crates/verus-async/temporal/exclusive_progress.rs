// The sole consumer (SPSC/MPSC) and sole producer (SPSC) cannot
// compete with another call on their own direction. Use readiness,
// not ownership of a detached ticket, as the projection boundary.
verus! {
proof fn no_blocked_peer<P,W>(r:&Registry<P>,owners:Owners,key:nat,q:Map<u128,W>,
        next:u128,closed:bool,used:nat,limit:usize,send:bool)
    requires registered_ids(r,owners),r.live@.dom()==set![key],
        covers(q,owners.dom(),next,used as int,limit,closed,send),
        closed || if send {used<limit} else {used>0},
    ensures q.is_empty(),forall|k:u128| #[trigger] owners.contains_key(k) ==> r.live@[key].0==Some(k),
{
    assert forall|k:u128| #[trigger] owners.contains_key(k)
        implies r.live@[key].0==Some(k) by {
        assert(r.live@.contains_key(owners[k]));
        assert(owners[k]==key);
    }
    if !q.is_empty() {
        let target=choose|k:u128| q.contains_key(k);
        assert(owners.contains_key(target));
        assert(owners.dom() =~= q.dom()) by {
            assert forall|k:u128| #[trigger] owners.dom().contains(k) implies q.dom().contains(k) by {
                assert(owners.contains_key(k));
                assert(k==target);
            }
        }
        assert(owners.dom().difference(q.dom()) =~= Set::empty());
        assert(outstanding(q,owners.dom())==0);
        assert(false);
    }
}

proof fn no_predecessor(due:Set<u128>,m:Owners,t:Option<u128>)
    requires due.subset_of(m.dom()),forall|k:u128| #[trigger] m.contains_key(k) ==> t==Some(k),
    ensures if t.is_some() {rank::ahead(due,t.unwrap())==Set::empty()}else{due==Set::empty()},
{
    assert forall|k:u128| #[trigger] due.contains(k) implies t==Some(k) by {assert(m.contains_key(k));}
    if let Some(id)=t {assert(rank::ahead(due,id) =~= Set::empty());}
    else {assert(due =~= Set::empty());}
}

spec fn exclusive_stage<T,W>(q:&Channel<T,W>,send:bool)->Retry {
    if q.accessible(send) {Retry::Selected(0)} else {Retry::Waiting(0,0)}
}

// Each opposing queue operation, explicit close or group destructor
// establishes the premise in the shared FIFO history proof.
proof fn other_direction<T,W>(q:&Channel<T,W>,t:&Channel<T,W>,send:bool)
    requires q.accessible(send) ==> t.accessible(send),
    ensures super::retry_next()(exclusive_stage(q,send),exclusive_stage(t,send)),
        forall|last:bool| #[trigger] exclusive_next()(Attempt{stage:exclusive_stage(q,send),polled:last},
            Attempt{stage:exclusive_stage(t,send),polled:false}),
        !q.accessible(send) && t.accessible(send) ==>
            retry_step()(exclusive_stage(q,send),exclusive_stage(t,send)),
{}

fn sole_send<T,W>(pair:&mut Pair<T,W>,side:&Side<true,true>,call:UniqueCall<PPtr<T>,true>,wake:W)
    ->(out:(Result<(),T>,Tracked<Member>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires old(pair).valid(),call.owns(&old(pair).session@.writes,side),
        side.rights@.destructor.id()==old(pair).groups@.id(),
        old(pair).channel.accessible(true),
    ensures final(pair).valid(),out.1==call.member,final(pair).session@.writes.live@.is_empty(),
        retry_step()(exclusive_stage(&old(pair).channel,true),Retry::Finished),
        forall|last:bool| #[trigger] exclusive_next()(
            Attempt{stage:exclusive_stage(&old(pair).channel,true),polled:last},
            Attempt{stage:Retry::Finished,polled:true}),
        match out.0 {
            Ok(())=>final(pair).session@.rights.fifo==old(pair).session@.rights.fifo.push(
                old(pair).session@.rights.private[call.token@.key()]),
            Err(v)=>old(pair).channel.closed && v==old(pair).session@.rights.private[call.token@.key()].value(),
        },
{
    proof {
        side.rights.borrow().destructor.agree(pair.groups.borrow());
        let q=&pair.channel;
        no_blocked_peer(&pair.session@.writes,q.log@.wl,call.token@.key(),q.writers@,q.wn,
            q.closed,q.fifo@.len(),q.limit,true);
        valid_role(&pair.session.borrow().writes,call.token.borrow(),&call.state,q.log@.wl);
        no_predecessor(q.wd@,q.log@.wl,call.state.role.ticket);
    }
    let UniqueCall{mut state,token,member}=call;
    let (result,_,old_wake,reader,writer)=write_poll(&mut pair.channel,
        Tracked(pair.session.borrow_mut()),&mut state,token,wake,true);
    assert(pair.session@.writes.live@.dom() =~= Set::empty());
    (result.unwrap(),member,old_wake,reader,writer)
}

fn sole_receive<T,W>(pair:&mut Pair<T,W>,side:&Side<false,true>,call:UniqueCall<(),false>,wake:W)
    ->(out:(Option<T>,Tracked<Member>,Option<W>,Option<(u128,W)>))
    requires old(pair).valid(),call.owns(&old(pair).session@.reads,side),
        side.rights@.destructor.id()==old(pair).groups@.id(),
        old(pair).channel.accessible(false),
    ensures final(pair).valid(),out.1==call.member,final(pair).session@.reads.live@.is_empty(),
        retry_step()(exclusive_stage(&old(pair).channel,false),Retry::Finished),
        forall|last:bool| #[trigger] exclusive_next()(
            Attempt{stage:exclusive_stage(&old(pair).channel,false),polled:last},
            Attempt{stage:Retry::Finished,polled:true}),
        out.0==if old(pair).session@.rights.fifo.len()>0 {
            Some(old(pair).session@.rights.fifo[0].value())
        } else {None},
{
    proof {
        side.rights.borrow().destructor.agree(pair.groups.borrow());
        let q=&pair.channel;
        no_blocked_peer(&pair.session@.reads,q.log@.rl,call.token@.key(),q.readers@,q.rn,
            q.closed,q.fifo@.len(),q.limit,false);
        valid_role(&pair.session.borrow().reads,call.token.borrow(),&call.state,q.log@.rl);
        no_predecessor(q.rd@,q.log@.rl,call.state.role.ticket);
    }
    let UniqueCall{mut state,token,member}=call;
    let (result,_,old_wake,writer)=read_poll(&mut pair.channel,
        Tracked(pair.session.borrow_mut()),&mut state,token,wake);
    assert(pair.session@.reads.live@.dom() =~= Set::empty());
    (result.unwrap(),member,old_wake,writer)
}
}

verus! {
// Scheduling fairness is phrased in terms of a poll attempt. The
// scheduler does not need to predict the result of that poll.
struct Attempt { stage:Retry,polled:bool }
spec fn exclusive_next()->ActionPred<Attempt> {
    |s:Attempt,t:Attempt| {
        &&& super::retry_next()(s.stage,t.stage)
        &&& s.stage==Retry::Selected(0) && t.polled ==> retry_step()(s.stage,t.stage)
    }
}
spec fn poll_turn()->ActionPred<Attempt> { |s:Attempt,t:Attempt| s.stage==Retry::Selected(0) && t.polled }
spec fn blocked_call()->StatePred<Attempt> { |s:Attempt| s.stage==Retry::Waiting(0,0) }
spec fn eligible_retry()->StatePred<Attempt> { |s:Attempt| s.stage==Retry::Selected(0) }
spec fn complete_turn()->StatePred<Attempt> { |s:Attempt| s.stage==Retry::Finished }

proof fn exclusive_service(model:TempPred<Attempt>)
    requires model.entails(always(lift_action(exclusive_next()))),
        model.entails(weak_fairness(poll_turn())),
    ensures model.entails(lift_state(eligible_retry()).leads_to(lift_state(complete_turn()))),
        model.entails(lift_state(blocked_call()).leads_to(lift_state(eligible_retry()))) ==>
            model.entails(lift_state(blocked_call()).leads_to(lift_state(complete_turn()))),
{
    let p=eligible_retry();
    let q=complete_turn();
    assert forall|s:Attempt| #[trigger] p(s) implies enabled(poll_turn())(s) by {
        assert(poll_turn()(s,Attempt{stage:Retry::Finished,polled:true}));
    }
    assert forall|s:Attempt,t:Attempt| p(s) && #[trigger] exclusive_next()(s,t)
        implies (p(t) || q(t)) && (poll_turn()(s,t) ==> q(t)) by {
        match t.stage { Retry::Waiting(_,_)=>{assert(false);}, _=>{} }
    }
    wf1(model,exclusive_next(),poll_turn(),p,q);
    if model.entails(lift_state(blocked_call()).leads_to(lift_state(p))) {
        leads_to_trans(model,lift_state(blocked_call()),lift_state(p),lift_state(q));
    }
}
}
