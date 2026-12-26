// A send may unlock long before notify_one runs. Keep a distinct
// obligation for every such call, including calls that outlive close.
verus! {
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
    requires coupled(old(q),old(s)),old(signals).valid(old(q).fifo@.len(),old(q).closed),
    ensures coupled(final(q),final(s)),final(q).closed,final(signals).keeps(old(signals)),
        final(signals).valid(final(q).fifo@.len(),true),final(signals).one==old(signals).one,
        out.0.is_some()==!old(q).closed,out.2@.is_some()==out.0.is_some(),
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
    requires coupled(old(q),old(s)),old(signals).valid(old(q).fifo@.len(),old(q).closed),
        bound_token(&old(s).writes,&h,old(state)),
        may_poll(old(q).writers@,old(state).role.ticket,old(q).wn,old(q).closed,
            old(q).fifo@.len(),old(q).limit,true),
        !waited ==> old(state).role.ticket.is_none() &&
            (old(q).closed || old(q).fifo@.len()<old(q).limit),
    ensures coupled(final(q),final(s)),final(signals).keeps(old(signals)),
        final(signals).valid(final(q).fifo@.len(),final(q).closed),
        final(signals).shutdown()==old(signals).shutdown(),
        out.5==(out.0.is_some() && out.0.unwrap().is_ok() && old(signals).count>0),
        out.6@.is_some()==out.5,final(signals).pending()==old(signals).pending()+if out.5 {1nat}else{0nat},
        out.6@.is_some() ==> out.6@.unwrap().id()==final(signals).one@.id(),
        out.0==Some(Ok::<(),T>(())) ==> final(s).rights.fifo==old(s).rights.fifo.push(
            old(s).rights.private[h.key()]),
        out.1@.is_some()==out.0.is_none(),
        out.1@.is_some() ==> bound_token(&final(s).writes,&out.1@.unwrap(),final(state)),
{
    let (reply,token,old_wake,reader,writer)=write_poll(q,Tracked(&mut *s),state,Tracked(h),wake,waited);
    let (needed,signal)=if reply.is_some() && reply.as_ref().unwrap().is_ok() {
        signals.committed(Ghost(old(q).fifo@.len()))
    } else {(false,Tracked(None))};
    (reply,token,old_wake,reader,writer,needed,signal)
}
}
