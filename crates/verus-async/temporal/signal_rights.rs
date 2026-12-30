// A send may unlock long before notify_one runs. Keep a distinct
// obligation for every such call, including calls that outlive close.
verus! {
// A sleeping reader only needs notification for unreserved values.
spec fn readable_units<T,W>(q:&Channel<T,W>)->nat {
    if q.fifo@.len()>q.rd@.len() {(q.fifo@.len()-q.rd@.len()) as nat}else{0nat}
}

type Signal=GhostPointsTo<nat,()>;
type Broadcast=GhostPointsTo<(),()>;
struct Signals {
    count:usize,
    ready:Ghost<nat>,
    next:Ghost<nat>,
    one:Tracked<GhostMapAuth<nat,()>>,
    all:Tracked<GhostMapAuth<(),()>>,
}
impl Signals {
    spec fn pending(&self)->nat {self.one@@.dom().len()}
    spec fn broadcast(&self)->bool {self.all@@.contains_key(())}
    spec fn shutdown(&self)->Shutdown {view(self.count as int,self.ready@,self.broadcast())}
    spec fn keeps(&self,s:&Self)->bool {
        self.one@.id()==s.one@.id() && self.all@.id()==s.all@.id()
    }
    spec fn valid(&self,used:nat,closed:bool)->bool {
        &&& accounted(self.count as int,self.ready@,self.pending(),self.broadcast(),used,closed)
        &&& forall|k:nat| #[trigger] self.one@@.contains_key(k) ==> k<self.next@
    }

    fn new()->(out:Self)
        ensures out.valid(0,false),out.count==0,out.pending()==0,!out.broadcast(),
    {
        let tracked (one,_)=GhostMapAuth::new(Map::empty());
        let tracked (all,_)=GhostMapAuth::new(Map::empty());
        Self{count:0,ready:Ghost(0nat),next:Ghost(0nat),one:Tracked(one),all:Tracked(all)}
    }

    fn committed(&mut self,Ghost(before):Ghost<nat>)->(out:(bool,Tracked<Option<Signal>>))
        requires old(self).valid(before,false),
        ensures final(self).valid(before+1,false),final(self).keeps(old(self)),
            final(self).count==old(self).count,final(self).ready==old(self).ready,
            out.0==(old(self).count>0),out.1@.is_some()==out.0,
            final(self).pending()==old(self).pending()+if out.0 {1nat} else {0nat},
            if let Some(token)=out.1@ {
                token.id()==final(self).one@.id() && token.key()==old(self).next@
            } else {true},
    {
        let needed=signal(self.count);
        let tracked mut right=None;
        proof {
            if needed {
                let k=self.next@;
                assert(!self.one@@.contains_key(k));
                right=Some(self.one.borrow_mut().insert(k,()));
                self.next=Ghost(k+1);
                assert(self.one@@.dom() =~= old(self).one@@.dom().insert(k));
                assert forall|i:nat| #[trigger] self.one@@.contains_key(i) implies i<self.next@ by {
                    if i!=k {assert(old(self).one@@.contains_key(i));}
                }
            }
        }
        (needed,Tracked(right))
    }

    fn notify(&mut self,Tracked(token):Tracked<Signal>,Ghost(used):Ghost<nat>,closed:bool)
        requires old(self).valid(used,closed),token.id()==old(self).one@.id(),
        ensures final(self).valid(used,closed),final(self).keeps(old(self)),
            final(self).pending()+1==old(self).pending(),
            final(self).all==old(self).all,final(self).count==old(self).count,
            shutdown_step()(old(self).shutdown(),final(self).shutdown()),
    {
        proof {
            token.agree(self.one.borrow());
            let k=token.key();
            self.one.borrow_mut().delete_points_to(token);
            assert(self.one@@.dom() =~= old(self).one@@.dom().remove(k));
            assert forall|i:nat| #[trigger] self.one@@.contains_key(i) implies i<self.next@ by {
                assert(old(self).one@@.contains_key(i));
            }
            sent_or_spurious(self.count,used,closed,self.ready@,old(self).pending(),self.broadcast(),false);
            if self.ready@<self.count {self.ready=Ghost(self.ready@+1);}
        }
    }

    fn notify_closed(&mut self,Tracked(token):Tracked<Broadcast>,Ghost(used):Ghost<nat>)
        requires old(self).valid(used,true),token.id()==old(self).all@.id(),
        ensures final(self).valid(used,true),final(self).keeps(old(self)),!final(self).broadcast(),
            final(self).one==old(self).one,final(self).count==old(self).count,
            notify_all()(old(self).shutdown(),final(self).shutdown()),
    {
        proof {
            token.agree(self.all.borrow());
            broadcast_delivery(self.count,used,self.ready@,self.pending());
            self.all.borrow_mut().delete_points_to(token);
            self.ready=Ghost(self.count as nat);
        }
    }
}

fn seal_and_post<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
        signals:&mut Signals,discard:bool)
    ->(out:(Batch<W>,Option<Vec<T>>,Tracked<Option<Broadcast>>))
    requires coupled(old(q),old(s)),old(signals).valid(readable_units(old(q)),old(q).closed),
    ensures coupled(final(q),final(s)),final(q).closed,final(signals).keeps(old(signals)),
        final(signals).valid(final(q).fifo@.len(),true),final(signals).one==old(signals).one,
        out.0.is_some()==!old(q).closed,out.2@.is_some()==out.0.is_some(),
        final(signals).count==old(signals).count,
        !discard ==> final(s).rights.fifo==old(s).rights.fifo,
        final(s).reads==old(s).reads,final(s).writes==old(s).writes,
        if let Some(t)=out.2@ {
            t.id()==final(signals).all@.id() && final(signals).broadcast()
                && posted(old(signals).count as nat)(final(signals).shutdown())
        } else {final(signals).shutdown()==old(signals).shutdown()},
{
    let (batch,values)=close_session(q,Tracked(&mut *s),discard);
    let tracked mut all=None;
    proof {
        if batch.is_some() {all=Some(signals.all.borrow_mut().insert((),()));}
    }
    (batch,values,Tracked(all))
}
}

verus! {
// The same poll transfers the payload permission into the FIFO,
// detaches peers and conditionally hands the caller a signal right.
fn write_and_post<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
        signals:&mut Signals,state:&mut Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,
        wake:W,waited:bool)
    ->(out:(Option<Result<(),T>>,Tracked<Option<Token<PPtr<T>>>>,Option<W>,
        Option<(u128,W)>,Option<(u128,W)>,bool,Tracked<Option<Signal>>))
    requires coupled(old(q),old(s)),old(signals).valid(readable_units(old(q)),old(q).closed),
        bound_token(&old(s).writes,&h,old(state)),
        old(q).can_poll(true,old(state).role.ticket),
        !waited ==> old(state).role.ticket.is_none() && old(q).ready(true,None),
    ensures coupled(final(q),final(s)),final(signals).keeps(old(signals)),
        final(signals).valid(readable_units(final(q)),final(q).closed),
        final(signals).shutdown()==old(signals).shutdown(),final(signals).count==old(signals).count,
        final(q).closed==old(q).closed,final(s).reads==old(s).reads,final(q).rd@==old(q).rd@,
        !waited && !old(q).closed ==> out.0==Some(Ok::<(),T>(())),
        out.0.is_some() ==> final(s).writes.live@.dom()==old(s).writes.live@.dom().remove(h.key()),
        out.5==(out.0.is_some() && out.0.unwrap().is_ok() && old(signals).count>0),
        out.6@.is_some()==out.5,final(signals).pending()==old(signals).pending()+if out.5 {1nat}else{0nat},
        out.6@.is_some() ==> out.6@.unwrap().id()==final(signals).one@.id(),
        out.0==Some(Ok::<(),T>(())) ==> final(s).rights.fifo==old(s).rights.fifo.push(
            old(s).rights.private[h.key()]),
        out.1@.is_some()==out.0.is_none(),
        out.1@.is_some() ==> bound_token(&final(s).writes,&out.1@.unwrap(),final(state)),
{
    let (reply,token,old_wake,reader,writer)=write_poll(q,Tracked(&mut *s),state,Tracked(h),wake,waited);
    proof {
        if !waited && !old(q).closed {
            assert(reply.is_some() && reply.unwrap().is_ok());
            match reply {Some(Ok(v))=>{assert(v==());},_=>{assert(false);}}
            assert(reply==Some(Ok::<(),T>(())));
        }
    }
    let (needed,signal)=if reply.is_some() && reply.as_ref().unwrap().is_ok() {
        signals.committed(Ghost(readable_units(old(q))))
    } else {(false,Tracked(None))};
    (reply,token,old_wake,reader,writer,needed,signal)
}
}

verus! {
// The condition variable chooses any enrolled receiver. Protect each
// enrollment with its own token. A spurious or overtaken resumption
// that has to sleep again always creates a fresh enrollment.
type Sleeper=GhostPointsTo<nat,()>;
struct Blocking {
    signals:Signals,
    members:Tracked<GhostMapAuth<nat,()>>,
    generation:Ghost<nat>,
}

impl Blocking {
    spec fn valid(&self,used:nat,closed:bool)->bool {
        &&& self.signals.valid(used,closed)
        &&& self.members@@.dom().len()==self.signals.count
        &&& forall|i:nat| #[trigger] self.members@@.contains_key(i) ==> i<self.generation@
    }
    spec fn incoming(&self,prior:Option<Sleeper>)->bool {
        prior.is_some() ==> prior.unwrap().id()==self.members@.id() && self.signals.ready@>0
    }
    spec fn kept(&self,s:&Self)->bool {
        &&& self.members@.id()==s.members@.id()
        &&& self.signals.one==s.signals.one && self.signals.all==s.signals.all
    }

    fn new()->(out:Self)
        ensures out.valid(0,false),out.signals.count==0,out.signals.pending()==0,
    {
        let tracked (members,_)=GhostMapAuth::new(Map::empty());
        Self{signals:Signals::new(),members:Tracked(members),generation:Ghost(0nat)}
    }

    // The following payload operation uses this same guard. Charge
    // its removal before releasing the lock, even on a batch receive.
    fn recheck(&mut self,returning:bool,Tracked(prior):Tracked<Option<Sleeper>>,
            used:usize,closed:bool,batch:bool)
        ->(out:(bool,Tracked<Option<Sleeper>>))
        requires old(self).valid(used as nat,closed),old(self).incoming(prior),
            returning==prior.is_some(),
            !returning && !closed && used==0 ==> old(self).signals.count<usize::MAX,
        ensures final(self).valid(if batch || used==0 {0nat} else {(used-1) as nat},closed),
            final(self).kept(old(self)),out.0==(!closed && used==0),out.1@.is_some()==out.0,
            out.1@.is_some() ==> out.1@.unwrap().id()==final(self).members@.id()
                && out.1@.unwrap().key()==old(self).generation@,
            returning ==> !final(self).members@@.contains_key(prior.unwrap().key()),
            final(self).signals.count as int==old(self).signals.count as int
                -(if returning {1int}else{0int})+(if out.0 {1int}else{0int}),
            closed && returning ==> returned()(old(self).signals.shutdown(),final(self).signals.shutdown()),
            closed && !returning ==> final(self).signals.shutdown()==old(self).signals.shutdown(),
    {
        if returning {
            proof {
                let tracked token=prior.tracked_unwrap();
                token.agree(self.members.borrow());
                let k=token.key();
                self.members.borrow_mut().delete_points_to(token);
                assert(self.members@@.dom() =~= old(self).members@@.dom().remove(k));
                self.signals.ready=Ghost((self.signals.ready@-1) as nat);
            }
            resume(&mut self.signals.count);
        }
        let again=enroll(&mut self.signals.count,used,closed);
        let tracked mut next=None;
        proof {
            let keys=self.members@@.dom();
            let key=self.generation@;
            if again {
                assert(!self.members@@.contains_key(key));
                next=Some(self.members.borrow_mut().insert(key,()));
                assert(self.members@@.dom() =~= keys.insert(key));
                self.generation=Ghost(key+1);
            }
            assert forall|i:nat| #[trigger] self.members@@.contains_key(i) implies i<self.generation@ by {
                if !again || i!=key {assert(old(self).members@@.contains_key(i));}
            }
        }
        (again,Tracked(next))
    }
}
}

verus! {
impl Blocking {
    // A blocking reader has no async observer. A ready poll uses the
    // same consume path without inserting a waiting ticket.
    fn read<T,W>(&mut self,q:&mut Channel<PPtr<T>,Option<W>>,Tracked(s):Tracked<&mut Session<T>>,
            returning:bool,prior:Tracked<Option<Sleeper>>)
        ->(out:(Option<Option<T>>,Tracked<Option<Sleeper>>,Option<(u128,Option<W>)>))
        requires coupled(old(q),old(s)),old(self).valid(readable_units(old(q)),old(q).closed),
            old(self).incoming(prior@),returning==prior@.is_some(),
            !returning && !old(q).ready(false,None) ==> old(self).signals.count<usize::MAX,
        ensures coupled(final(q),final(s)),final(self).valid(readable_units(final(q)),final(q).closed),
            final(q).rd@==old(q).rd@,final(q).wd@==old(q).wd@,
            final(self).kept(old(self)),final(q).closed==old(q).closed,
            final(s).writes==old(s).writes,
            final(self).signals.count as int==old(self).signals.count as int
                -(if returning {1int}else{0int})+(if out.1@.is_some() {1int}else{0int}),
            out.0.is_some()==old(q).ready(false,None),out.1@.is_some()==out.0.is_none(),
            out.1@.is_some() ==> out.1@.unwrap().id()==final(self).members@.id(),
            returning ==> !final(self).members@@.contains_key(prior@.unwrap().key()),
            old(q).closed && returning ==> returned()(old(self).signals.shutdown(),final(self).signals.shutdown()),
            final(s).reads.live@.dom()==old(s).reads.live@.dom(),
            if !old(q).ready(false,None) {final(s).rights.fifo==old(s).rights.fifo}
            else if old(s).rights.fifo.len()>0 {
                out.0==Some(Some(old(s).rights.fifo[0].value()))
                    && final(s).rights.fifo==old(s).rights.fifo.drop_first()
            } else {final(s).rights.fifo.len()==0 && (old(q).closed ==> out.0==Some(None::<T>))},
    {
        let free=reservation::unreserved(q.fifo.len(),q.rd.len());
        let (again,next)=self.recheck(returning,prior,free,q.closed,false);
        if again {return (None,next,None);}
        let (mut state,token)=begin_reader(q,Tracked(&mut *s));
        let (reply,_,_,writer)=read_poll(q,Tracked(&mut *s),&mut state,token,None);
        assert(s.reads.live@.dom() =~= old(s).reads.live@.dom());
        (reply,next,writer)
    }

    fn read_batch<T,W>(&mut self,q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
            returning:bool,prior:Tracked<Option<Sleeper>>)
        ->(out:(Option<Vec<T>>,Tracked<Option<Sleeper>>,Option<(u128,W)>))
        requires coupled(old(q),old(s)),old(self).valid(readable_units(old(q)),old(q).closed),
            old(self).incoming(prior@),returning==prior@.is_some(),
            !returning && !old(q).ready(false,None) ==> old(self).signals.count<usize::MAX,
        ensures coupled(final(q),final(s)),final(self).valid(readable_units(final(q)),final(q).closed),
            final(self).kept(old(self)),final(q).closed==old(q).closed,
            final(s).writes==old(s).writes,
            final(self).signals.count as int==old(self).signals.count as int
                -(if returning {1int}else{0int})+(if out.1@.is_some() {1int}else{0int}),
            out.0.is_some()==old(q).ready(false,None),out.1@.is_some()==out.0.is_none(),
            out.1@.is_some() ==> out.1@.unwrap().id()==final(self).members@.id(),
            returning ==> !final(self).members@@.contains_key(prior@.unwrap().key()),
            old(q).closed && returning ==> returned()(old(self).signals.shutdown(),final(self).signals.shutdown()),
            final(s).reads==old(s).reads,final(s).writes==old(s).writes,
            if out.0.is_some() {final(s).rights.fifo.len()==0 && out.0.unwrap()@==view_values(old(s).rights.fifo)}
            else {final(s).rights.fifo==old(s).rights.fifo},
    {
        let free=reservation::unreserved(q.fifo.len(),q.rd.len());
        let (again,next)=self.recheck(returning,prior,free,q.closed,true);
        if again {return (None,next,None);}
        let (batch,writer)=drain_session(q,Tracked(&mut *s));
        (Some(batch),next,writer)
    }
}
}

verus! {
// Either a competing receiver consumes the payload or the original
// sleeper takes it after broadcast. The deferred notify_one runs last.
fn overtaken<T>(value:T,compete:bool)->(out:(Option<T>,Vec<T>))
    ensures if compete {out.0==Some(value) && out.1@.len()==0}
        else {out.0.is_none() && out.1@==seq![value]},
{
    let (mut q,Tracked(mut s))=launch::<T,Option<()>>(1);
    assert(q.log@.wl =~= Map::empty());
    assert(q.log@.rl =~= Map::empty());
    assert(q.wd@ =~= Set::empty());
    assert(q.rd@ =~= Set::empty());
    let mut b=Blocking::new();
    let (_,waiter,_)=b.read(&mut q,Tracked(&mut s),false,Tracked(None));
    assert(waiter@.is_some());
    let (mut offer,token)=begin_writer(&mut q,Tracked(&mut s),value);
    let (_,_,_,_,_,needed,Tracked(one))=write_and_post(&mut q,Tracked(&mut s),
        &mut b.signals,&mut offer,token,None,false);
    assert(needed);
    assert(s.writes.live@.dom() =~= Set::empty());
    let stolen=if compete {
        let (result,_,_)=b.read(&mut q,Tracked(&mut s),false,Tracked(None));
        result.unwrap()
    } else {None};
    let (_,_,Tracked(all))=seal_and_post(&mut q,Tracked(&mut s),&mut b.signals,false);
    b.signals.notify_closed(Tracked(all.tracked_unwrap()),Ghost(q.fifo@.len()));
    let (rest,_,_)=b.read_batch(&mut q,Tracked(&mut s),true,waiter);
    assert(b.signals.count==0 && b.signals.pending()==1);
    b.signals.notify(Tracked(one.tracked_unwrap()),Ghost(q.fifo@.len()),true);
    assert(b.signals.pending()==0 && !b.signals.broadcast());
    assert(b.members@@.is_empty());
    proof {settled(&q,&s);}
    let values=rest.unwrap();
    if !compete {assert(values@ =~= seq![value]);}
    (stolen,values)
}
}
