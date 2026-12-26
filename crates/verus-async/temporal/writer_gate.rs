// Couple the actual capacity-one holder registry to the reader ledger.
// The target is identified by its live writer ticket through admission.
verus! {
spec fn at_gate(g:Gate,k:u128)->Writer {
    let ahead=g.queue().dom().filter(|i:u128|i<k);
    Writer::Gate(if g.queue().contains_key(k) {Wait::Queued(ahead.len())} else {Wait::Selected})
}
spec fn gate_step(g:Gate,t:Gate,notice:Option<(u128,u128)>)->bool {
    &&& t.calls()==g.calls()
    &&& t.queue().dom().subset_of(g.queue().dom())
    &&& forall|k:u128| #[trigger] t.queue().contains_key(k) ==> t.queue()[k]==g.queue()[k]
    &&& forall|k:u128| #[trigger] g.queue().contains_key(k) ==>
        writer_service()(at_gate(g,k),at_gate(t,k))
        && event(at_gate(g,k),at_gate(t,k),Input::GateRelease)
        && (!t.queue().contains_key(k) ==> notice==Some((k,g.queue()[k])))
}

fn release_to_next(g:&mut Gate)->(out:Option<(u128,u128)>)
    requires old(g).ok(),old(g).owner().is_some(),
    ensures final(g).ok(),final(g).owner().is_none(),gate_step(*old(g),*final(g),out),
{
    let out=g.release_notice();
    proof {
        assert forall|k:u128| #[trigger] g.queue().contains_key(k) implies g.queue()[k]==old(g).queue()[k] by {}
        assert forall|k:u128| #[trigger] old(g).queue().contains_key(k) implies
            writer_service()(at_gate(*old(g),k),at_gate(*g,k))
            && (!g.queue().contains_key(k) ==> out==Some((k,old(g).queue()[k]))) by {
            let (id,_)=out.unwrap();
            let ahead=old(g).queue().dom().filter(|i:u128|i<k);
            let now=g.queue().dom().filter(|i:u128|i<k);
            assert(now =~= ahead.remove(id));
            if id==k {
                assert(ahead =~= Set::empty());
            } else {
                assert(ahead.contains(id));
            }
        }
    }
    out
}

impl<T,W> Turnstile<T,W> {
    fn join_turn(&mut self,turn:Turn,wake:u128)->(ticket:u128)
        requires old(self).inv(),old(self).gate.owner().is_some() || old(self).gate.calls().dom().len()>0,
            old(self).gate.fresh()<u128::MAX,
        ensures final(self).inv(),final(self).returns==old(self).returns,
            final(self).refs==old(self).refs,final(self).data==old(self).data,
            final(self).gate.owner()==old(self).gate.owner(),
            final(self).gate.calls().contains_pair(ticket,turn),
            ticket==old(self).gate.fresh(),final(self).gate.fresh()==ticket+1,
            final(self).writer==old(self).writer,final(self).observer==old(self).observer,
            final(self).gate.calls()==old(self).gate.calls().insert(ticket,turn),
            final(self).gate.queue()==old(self).gate.queue().insert(ticket,wake),
            at_gate(final(self).gate,ticket)==Writer::Gate(Wait::Queued(old(self).gate.queue().dom().len())),
            final(self).readers==old(self).readers,final(self).progress()==old(self).progress(),
    {
        let ticket=self.gate.enqueue_turn(turn,wake);
        assert(self.gate.queue().dom().filter(|i:u128|i<ticket) =~= old(self).gate.queue().dom());
        ticket
    }

    fn reader_handoff(&mut self)->(out:(Tracked<Reader<T>>,Option<(u128,u128)>))
        requires old(self).inv(),old(self).gate.owner()==Some(Turn::Read),old(self).refs<usize::MAX,
        ensures final(self).inv(),final(self).gate.owner().is_none(),
            final(self).data==old(self).data,final(self).issued(out.0@,true),out.0@.value().1==old(self).data@.value(),
            final(self).refs==old(self).refs+1,gate_step(old(self).gate,final(self).gate,out.1),
    {
        let reader=self.admit();
        let notice=release_to_next(&mut self.gate);
        (reader,notice)
    }

    fn writer_handoff(&mut self,Tracked(permit):Tracked<GhostPointsTo<(),()>>)->(out:Option<(u128,u128)>)
        requires old(self).inv(),old(self).returns@.id()==permit.id(),
        ensures final(self).inv(),final(self).gate.owner().is_none(),final(self).observer.is_none(),
            final(self).readers==old(self).readers,final(self).data==old(self).data,
            !final(self).returns@@.contains_key(()),gate_step(old(self).gate,final(self).gate,out),
    {
        proof {
            permit.agree(self.returns.borrow());
            self.returns.borrow_mut().delete_points_to(permit);
        }
        release_to_next(&mut self.gate)
    }

    fn accept_writer(&mut self,k:u128,wake:u128)->(retired:u128)
        requires old(self).inv(),old(self).gate.calls().contains_pair(k,Turn::Write),
            !old(self).gate.queue().contains_key(k),
        ensures final(self).inv(),final(self).gate.owner()==Some(Turn::Write),retired==wake,
            final(self).refs==old(self).refs,final(self).data==old(self).data,
            !final(self).gate.calls().contains_key(k),final(self).writer.is_none(),
            final(self).gate.calls()==old(self).gate.calls().remove(k),
            !final(self).returns@@.contains_key(()),final(self).observer.is_none(),
            final(self).readers==old(self).readers,final(self).data==old(self).data,
            writer_service()(at_gate(old(self).gate,k),Writer::Gate(Wait::Observed)),
            event(at_gate(old(self).gate,k),Writer::Gate(Wait::Observed),Input::PollTicket),
    {
        self.gate.selected_turn(Turn::Write,k,wake)
    }
}
}

verus! {
impl<T,W> Turnstile<T,W> {
    fn refresh_waiting_writer(&mut self,k:u128,wake:u128)->(retired:u128)
        requires old(self).inv(),old(self).gate.calls().contains_pair(k,Turn::Write),
            old(self).gate.queue().contains_key(k),
        ensures final(self).inv(),final(self).gate.owner()==old(self).gate.owner(),
            final(self).refs==old(self).refs,final(self).data==old(self).data,
            final(self).readers==old(self).readers,final(self).returns==old(self).returns,
            final(self).gate.calls()==old(self).gate.calls(),
            final(self).gate.queue()==old(self).gate.queue().insert(k,wake),
            retired==old(self).gate.queue()[k],
            forall|i:u128| #[trigger] at_gate(final(self).gate,i)==at_gate(old(self).gate,i),
    {
        let old_wake=self.gate.refresh_turn(Turn::Write,k,wake);
        assert(self.gate.queue().dom() =~= old(self).gate.queue().dom());
        old_wake
    }

    fn withdraw_gate(&mut self,id:u128)->(out:(Option<u128>,Option<(u128,u128)>))
        requires old(self).inv(),old(self).gate.calls().contains_key(id),
        ensures final(self).inv(),final(self).gate.owner()==old(self).gate.owner(),
            final(self).refs==old(self).refs,final(self).data==old(self).data,
            final(self).readers==old(self).readers,final(self).returns==old(self).returns,
            final(self).gate.calls()==old(self).gate.calls().remove(id),
            out.0.is_some()==old(self).gate.queue().contains_key(id),
            out.0.is_some() ==> out.1.is_none() && out.0==Some(old(self).gate.queue()[id]),
            forall|k:u128| k!=id && #[trigger] old(self).gate.queue().contains_key(k) ==> {
                &&& writer_next()(at_gate(old(self).gate,k),at_gate(final(self).gate,k))
                &&& event(at_gate(old(self).gate,k),at_gate(final(self).gate,k),
                    if out.0.is_none() {Input::ForwardSelected} else {Input::Other})
                &&& out.0.is_none() ==> writer_service()(at_gate(old(self).gate,k),at_gate(final(self).gate,k))
                &&& !final(self).gate.queue().contains_key(k) ==> out.1==Some((k,old(self).gate.queue()[k]))
            },
    {
        let out=self.gate.cancel_notice(id);
        proof {
            let q=old(self).gate.queue();
            let after=self.gate.queue();
            assert forall|k:u128| k!=id && #[trigger] q.contains_key(k) implies {
                &&& writer_next()(at_gate(old(self).gate,k),at_gate(self.gate,k))
                &&& out.0.is_none() ==> writer_service()(at_gate(old(self).gate,k),at_gate(self.gate,k))
                &&& !after.contains_key(k) ==> out.1==Some((k,q[k]))
            } by {
                let key=if out.0.is_some() {id} else {out.1.unwrap().0};
                let before=q.dom().filter(|i:u128|i<k);
                let now=after.dom().filter(|i:u128|i<k);
                assert(after==q.remove(key));
                assert(now =~= before.remove(key));
                if key==k {assert(before =~= Set::empty());}
                else if key<k {assert(before.contains(key));}
                else {assert(after.contains_key(k) && now =~= before);}
            }
        }
        out
    }
}
}

verus! {
// A reader with the turn admits its snapshot. The first selected writer
// cancels. The second receives the refreshed wake and the turn, then
// must still wait for the reader's separate physical and logical drops.
fn forward_writer<T,W>(t:&mut Turnstile<T,W>,first:u128,stale:u128,fresh:u128)
    ->(out:Tracked<Reader<T>>)
    requires old(t).inv(),old(t).gate.owner()==Some(Turn::Read),old(t).refs==1,
        old(t).gate.fresh()<u128::MAX-1,old(t).gate.queue().is_empty(),
    ensures final(t).inv(),final(t).issued(out@,true),final(t).refs==2,
        final(t).gate.owner()==Some(Turn::Write),final(t).writer.is_none(),
        final(t).observer.is_none(),!final(t).returns@@.contains_key(()),
        final(t).data==old(t).data,
{
    let a=t.join_turn(Turn::Write,first);
    let b=t.join_turn(Turn::Write,stale);
    let prior=t.refresh_waiting_writer(b,fresh);
    assert(prior==stale && a<b);
    assert(t.gate.queue().dom().filter(|k:u128|k<a) =~= Set::empty());
    assert(t.gate.queue().dom().filter(|k:u128|k<b) =~= set![a]);
    assert(at_gate(t.gate,a)==Writer::Gate(Wait::Queued(0)));
    assert(at_gate(t.gate,b)==Writer::Gate(Wait::Queued(1)));
    let (reader,head)=t.reader_handoff();
    assert(head==Some((a,first)));
    assert(!t.gate.queue().contains_key(a));
    assert(t.gate.queue().contains_key(b));
    assert(at_gate(t.gate,b)==Writer::Gate(Wait::Queued(0)));
    let (old,forward)=t.withdraw_gate(a);
    assert(old.is_none() && forward==Some((b,fresh)));
    let _=t.accept_writer(b,fresh);
    reader
}

fn delayed_report<T,W>(t:&mut Turnstile<T,W>,reader:Tracked<Reader<T>>,wake:W,replacement:W,final_wake:W)
    ->(out:(W,W,W))
    requires old(t).inv(),old(t).issued(reader@,true),old(t).refs==2,
        old(t).gate.owner()==Some(Turn::Write),old(t).writer.is_none(),
        old(t).observer.is_none(),!old(t).returns@@.contains_key(()),
    ensures final(t).inv(),final(t).writer.is_some(),out==(wake,replacement,final_wake),
        final(t).gate.owner()==Some(Turn::Write),final(t).data==old(t).data,
        final(t).refs==1 && final(t).strong@.value()==1,
        final(t).readers@@.is_empty(),final(t).progress()==Writer::Readers(Wait::Observed),
{
    let ready=t.first_probe();
    assert(!ready);
    let (ready,_)=t.poll_writer(wake);
    assert(!ready);
    let debt=t.release(reader);
    let (ready,prior)=t.poll_writer(replacement);
    assert(!ready);
    let notice=t.finish(debt);
    assert(t.readers@@.is_empty());
    let (ready,unused)=t.poll_writer(final_wake);
    assert(ready);
    (prior.unwrap(),notice.unwrap(),unused.unwrap())
}
}

verus! {
fn gate_to_payload<T,W>(mut t:Turnstile<T,W>,old_wake:W,refresh:W,last:W,new_value:T)
    ->(out:(T,T,W,W,W))
    requires t.inv(),t.gate.owner()==Some(Turn::Read),t.refs==1,
        t.gate.fresh()<u128::MAX-1,t.gate.queue().is_empty(),
    ensures out==(t.data@.value(),new_value,old_wake,refresh,last),
{
    let reader=forward_writer(&mut t,1,2,3);
    let (a,b,c)=delayed_report(&mut t,reader,old_wake,refresh,last);
    let previous=t.replace(new_value);
    let (observer,permit)=t.clean_writer();
    assert(observer.is_none());
    let _=t.writer_handoff(permit);
    (previous,t.consume(),a,b,c)
}
}

verus! {
// The last reader has already detached the writer's observer. Its
// callback destroys the waiting writer and polls the successor before
// returning. The detached observer remains independently owned.
fn cancel_in_notice<T,W>(mut t:Turnstile<T,PPtr<W>>,reader:Tracked<Reader<T>>,
        wake:W,new_value:T)->(out:(W,T,T))
    requires t.inv(),t.issued(reader@,true),t.refs==2,
        t.gate.owner()==Some(Turn::Write),t.writer.is_none(),t.observer.is_none(),
        !t.returns@@.contains_key(()),t.gate.queue().is_empty(),t.gate.fresh()<u128::MAX,
    ensures out==(wake,t.data@.value(),new_value),
{
    let (ptr,owner)=PPtr::new(wake);
    let (ready,prior)=t.poll_writer(ptr);
    assert(!ready && prior.is_none());
    let next=t.join_turn(Turn::Write,71);
    let debt=t.release(reader);
    let detached=t.finish(debt).unwrap();
    assert(detached==ptr && t.readers@@.is_empty());
    let (removed,permit)=t.clean_writer();
    assert(removed.is_none());
    assert(at_gate(t.gate,next)==Writer::Gate(Wait::Queued(0)));
    let selected=t.writer_handoff(permit);
    assert(selected==Some((next,71)));
    let _=t.accept_writer(next,72);
    let granted=t.first_probe();
    assert(granted);
    let previous=t.replace(new_value);
    let (removed,permit)=t.clean_writer();
    assert(removed.is_none());
    let _=t.writer_handoff(permit);
    let current=t.consume();
    (detached.into_inner(owner),previous,current)
}
}

verus! {
// One cut of an arbitrary reader prefix. A reader can abandon a
// selected grant or take a snapshot and immediately hand back its
// turn. Neither path may select anyone behind the waiting writer.
fn reader_prefix<T,W>(t:&mut Turnstile<T,W>,id:u128,target:u128,recheck:Option<u128>)
    ->(out:(Option<Tracked<Reader<T>>>,(u128,u128)))
    requires old(t).inv(),old(t).gate.calls().contains_pair(id,Turn::Read),
        !old(t).gate.queue().contains_key(id),
        old(t).gate.calls().contains_pair(target,Turn::Write),
        old(t).gate.queue().contains_key(target),
        recheck.is_some() ==> old(t).refs<usize::MAX,
    ensures final(t).inv(),id<out.1.0<=target,
        final(t).gate.calls()==old(t).gate.calls().remove(id),
        final(t).gate.queue()==old(t).gate.queue().remove(out.1.0),
        old(t).gate.queue().contains_pair(out.1.0,out.1.1),
        final(t).gate.owner().is_none(),final(t).data==old(t).data,
        writer_service()(at_gate(old(t).gate,target),at_gate(final(t).gate,target)),
        event(at_gate(old(t).gate,target),at_gate(final(t).gate,target),
            if recheck.is_some() {Input::GateRelease} else {Input::ForwardSelected}),
        out.0.is_some()==recheck.is_some(),
        if let Some(r)=out.0 {
            final(t).issued(r@,true) && r@.value().1==old(t).data@.value()
            && final(t).refs==old(t).refs+1
        } else {final(t).readers==old(t).readers && final(t).refs==old(t).refs},
{
    proof {t.gate.prefix(id,target);}
    let (reader,wake)=match recheck {
        Some(fresh)=>{
            let _=t.gate.selected_turn(Turn::Read,id,fresh);
            let snapshot=t.admit();
            (Some(snapshot),t.gate.release_notice().unwrap())
        },
        None=>{
            let (retired,next)=t.gate.cancel_notice(id);
            (None,next.unwrap())
        },
    };
    proof {
        let before=old(t).gate;
        let k=wake.0;
        before.prefix(id,k);
        let ahead=before.queue().dom().filter(|i:u128|i<target);
        let after=t.gate.queue().dom().filter(|i:u128|i<target);
        assert(after =~= ahead.remove(k));
        if k==target {assert(ahead =~= Set::empty());}
        else {assert(ahead.contains(k));}
    }
    (reader,wake)
}
}
