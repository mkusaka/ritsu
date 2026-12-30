// One induction invariant for live futures, both ordered observer maps,
// the actual payload deque and the accepted, delivered and discarded
// histories. Each operation is one mutex cut, in any interleaving.
#[path = "fair_channel.rs"]
mod rank;
include!("suspension.rs");
include!("shared/fifo_due.rs");

verus! {
spec fn detached_maps<W>(r:Map<u128,W>,w:Map<u128,W>,
    batch:Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>)->bool {
    match batch {
        Some((a,b))=>btree_map_wf(&a) && btree_map_wf(&b) && a@==r && b@==w,
        None=>r.is_empty() && w.is_empty(),
    }
}

struct Channel<T,W> {
    fifo:VecDeque<T>,
    limit:usize,
    closed:bool,
    readers:BTreeMap<u128,W>,
    writers:BTreeMap<u128,W>,
    rd:BTreeSet<u128>,
    wd:BTreeSet<u128>,
    rn:u128,
    wn:u128,
    log:Ghost<Journal<T>>,
}
struct Journal<T> {
    rl:Owners,
    wl:Owners,
    offered:nat,
    private:Map<nat,T>,
    returned:Seq<T>,
    cancelled:Seq<T>,
    accepted:Seq<T>,
    delivered:Seq<T>,
    discarded:Seq<T>,
}

// Every outstanding writer, including detached ones, still owns an
// offer. A single future can never occupy two tickets in either map.
spec fn unique(m:Owners)->bool {
    forall|k:u128| #[trigger] m.contains_key(k) ==> assigned(m,m[k],Some(k))
}
spec fn backed<T>(m:Owners,values:Map<nat,T>)->bool {
    forall|k:u128| #[trigger] m.contains_key(k) ==> values.contains_key(m[k])
}
proof fn move_unique(m:Owners,f:nat,prior:Option<u128>,next:Option<u128>)
    requires unique(m),assigned(m,f,prior),advances(m,f,prior,next),
    ensures unique(update(m,f,prior,next)),
{
    let now=update(m,f,prior,next);
    assert forall|k:u128| #[trigger] now.contains_key(k) implies assigned(now,now[k],Some(k)) by {
        if next!=Some(k) {
            assert(m.contains_key(k) && now[k]==m[k] && prior!=Some(k));
            owner_at(m,f,prior,k);
            assert(assigned(m,m[k],Some(k)));
        }
    }
}
proof fn move_offer<T>(m:Owners,f:nat,prior:Option<u128>,next:Option<u128>,values:Map<nat,T>)
    requires backed(m,values),assigned(m,f,prior),values.contains_key(f),
    ensures backed(update(m,f,prior,next),if next.is_some(){values}else{values.remove(f)}),
{
    let now=update(m,f,prior,next);
    let after=if next.is_some(){values}else{values.remove(f)};
    assert forall|k:u128| #[trigger] now.contains_key(k) implies after.contains_key(now[k]) by {
        if next!=Some(k) {
            assert(m.contains_key(k) && now[k]==m[k] && prior!=Some(k));
            owner_at(m,f,prior,k);
        }
    }
}

impl<T,W> Channel<T,W> {
    spec fn waiting(self,send:bool)->Map<u128,W> {
        if send {self.writers@}else{self.readers@}
    }

    spec fn owners(self,send:bool)->Owners {
        if send {self.log@.wl}else{self.log@.rl}
    }

    spec fn ready(self,send:bool,t:Option<u128>)->bool {
        if send {entitled(self.wd@,t,self.limit-self.fifo@.len(),self.closed)}
        else {entitled(self.rd@,t,self.fifo@.len() as int,self.closed)}
    }

    spec fn can_poll(self,send:bool,t:Option<u128>)->bool {
        t.is_some() || self.ready(send,t) || (if send {self.wn}else{self.rn})<u128::MAX
    }

    // Physical supply, not admission.
    spec fn accessible(self,send:bool)->bool {
        self.closed || if send {self.fifo@.len()<self.limit} else {self.fifo@.len()>0}
    }

    spec fn inv(self)->bool {
        &&& self.limit>0
        &&& btree_set_wf(&self.rd) && btree_set_wf(&self.wd)
        &&& self.rd@.subset_of(self.log@.rl.dom()) && self.wd@.subset_of(self.log@.wl.dom())
        &&& ranked(self.readers@,self.log@.rl.dom(),self.fifo@.len())
        &&& ranked(self.writers@,self.log@.wl.dom(),if self.fifo@.len()<self.limit {1nat}else{0nat})
        &&& unique(self.log@.rl) && unique(self.log@.wl)
        &&& backed(self.log@.wl,self.log@.private)
        &&& btree_map_wf(&self.readers) && btree_map_wf(&self.writers)
        &&& covers(self.readers@,self.log@.rl.dom(),self.rn,self.fifo@.len() as int,self.limit,self.closed,false)
        &&& covers(self.writers@,self.log@.wl.dom(),self.wn,self.fifo@.len() as int,self.limit,self.closed,true)
        &&& self.log@.accepted==self.log@.delivered+self.fifo@+self.log@.discarded
        &&& self.log@.discarded.len()>0 ==> self.closed && self.fifo@.len()==0
        &&& self.log@.offered==self.log@.private.dom().len()+self.log@.returned.len()+self.log@.cancelled.len()+self.log@.accepted.len()
    }

    spec fn owns(self,f:nat,s:Suspended<T,true>)->bool {
        self.log@.private.contains_key(f) && s.payload==Some(self.log@.private[f]) && assigned(self.log@.wl,f,s.role.ticket)
    }

    fn empty(limit:usize)->(out:Self)
        requires limit>0,
        ensures out.inv(),!out.closed,out.limit==limit,out.log@.offered==0,out.wn==0,out.rn==0,
            out.fifo@.len()==0,out.wd@==Set::empty(),out.rd@==Set::empty(),
            out.log@.rl==Map::<u128,nat>::empty(),out.log@.wl==Map::<u128,nat>::empty(),
            out.log@.private==Map::<nat,T>::empty(),
    {
        let ghost zero=0nat;
        let out=Self{
            fifo:VecDeque::new(),limit,closed:false,
            readers:BTreeMap::new(),writers:BTreeMap::new(),rn:0,wn:0,
            rd:BTreeSet::new(),wd:BTreeSet::new(),
            log:Ghost(Journal{rl:Map::empty(),wl:Map::empty(),offered:zero,
            private:Map::empty(),returned:seq![],cancelled:seq![],
            accepted:seq![],delivered:seq![],discarded:seq![]}),
        };
        proof {
            assert(out.readers@ =~= Map::<u128,W>::empty());
            assert(out.writers@ =~= Map::<u128,W>::empty());
            assert(out.log@.rl.dom() =~= Set::<u128>::empty());
            assert(out.log@.private.dom() =~= Set::<nat>::empty());
            initial::<W>(limit);
            assert(out.log@.accepted =~= out.log@.delivered+out.fifo@+out.log@.discarded);
        }
        out
    }

    proof fn reconciled(self)
        requires self.inv(),self.closed,self.log@.private.is_empty(),self.fifo@.len()==0,
        ensures self.log@.offered==self.log@.returned.len()+self.log@.cancelled.len()
            +self.log@.delivered.len()+self.log@.discarded.len(),
            self.log@.accepted==self.log@.delivered+self.log@.discarded,
            self.log@.wl.is_empty(),self.writers@.is_empty(),self.readers@.is_empty(),
    {
        assert(self.log@.private.dom() =~= Set::<nat>::empty());
        assert(self.log@.wl =~= Map::<u128,nat>::empty());
        assert(self.log@.accepted =~= self.log@.delivered+self.log@.discarded);
    }

    fn begin_offer(&mut self,value:T,Ghost(f):Ghost<nat>)->(state:Suspended<T,true>)
        requires old(self).inv(),!old(self).log@.private.contains_key(f),
            assigned(old(self).log@.wl,f,None),
        ensures final(self).limit==old(self).limit,final(self).wn==old(self).wn,final(self).rn==old(self).rn,
            final(self).rd@==old(self).rd@,final(self).wd@==old(self).wd@,
            old(self).readers@==final(self).readers@,old(self).writers@==final(self).writers@,
            old(self).accessible(false) ==> final(self).accessible(false),
            old(self).accessible(true) ==> final(self).accessible(true),
            final(self).closed==old(self).closed,
            final(self).inv(),final(self).owns(f,state),state.payload==Some(value),state.role.ticket.is_none(),
            final(self).log@==(Journal{private:old(self).log@.private.insert(f,value),
                offered:old(self).log@.offered+1,..old(self).log@}),
            final(self).log@.offered==old(self).log@.offered+1,final(self).fifo@==old(self).fifo@,
            forall|g:nat,t:Suspended<T,true>|g!=f && #[trigger] old(self).owns(g,t)
                ==> final(self).owns(g,t),
    {
        let ghost mut history=self.log@;
        proof {
            history.private=self.log@.private.insert(f,value);
            history.offered=history.offered+1;
            assert(history.private.dom() =~= old(self).log@.private.dom().insert(f));
        }
        self.log=Ghost(history);
        suspend::<_,true>(value)
    }

    // Only a new exclusive borrow can establish that the previous owner
    // cannot poll again. Rebind its waiting key, never its private value.
    fn recover_exclusive<const SEND:bool>(&mut self,role:&mut RetryRole<SEND>,Ghost(f):Ghost<nat>)
        requires old(self).inv(),SEND ==> old(self).log@.private.contains_key(f),
            assigned(old(self).owners(SEND),f,old(role).ticket),
        ensures final(self).inv(),final(self).fifo@==old(self).fifo@,
            final(self).readers@==old(self).readers@,final(self).writers@==old(self).writers@,
            final(self).rd@==old(self).rd@,final(self).wd@==old(self).wd@,
            final(self).rn==old(self).rn,final(self).wn==old(self).wn,
            final(self).closed==old(self).closed,final(self).limit==old(self).limit,
            final(role).ticket.is_some()==(old(role).ticket.is_some() || !old(self).waiting(SEND).is_empty()),
            ({
                let q=old(self).waiting(SEND);
                let m=old(self).owners(SEND);
                let t=final(role).ticket;
                let now=update(m,f,None,t);
                &&& assigned(now,f,t)
                &&& now.dom()==m.dom()
                &&& final(self).log@==if SEND {Journal{wl:now,..old(self).log@}}
                    else {Journal{rl:now,..old(self).log@}}
                &&& if old(role).ticket.is_some() {t==old(role).ticket && now==m}
                    else if q.is_empty() {t.is_none() && now==m}
                    else {t.is_some() && q.contains_key(t.unwrap()) && m[t.unwrap()]!=f
                        && forall|j:u128| #[trigger] q.contains_key(j) ==> t.unwrap()<=j}
            }),
    {
        let fresh=role.ticket.is_none();
        wait_steps::recover(if SEND {&self.writers}else{&self.readers},&mut role.ticket);
        if fresh {
            proof {
                let mut history=self.log@;
                let m=self.owners(SEND);
                let now=update(m,f,None,role.ticket);
                if let Some(id)=role.ticket {
                    assert(m.contains_key(id));
                    assert(m[id]!=f);
                    assert(now.dom() =~= m.dom());
                    assert forall|k:u128| #[trigger] now.contains_key(k) implies assigned(now,now[k],Some(k)) by {
                        if k!=id {
                            assert(m.contains_key(k));
                            assert(assigned(m,m[k],Some(k)));
                        }
                    }
                }
                if SEND {history.wl=now;} else {history.rl=now;}
                self.log=Ghost(history);
            }
        } else {
            proof {
                let m=self.owners(SEND);
                assert(update(m,f,None,role.ticket) =~= m);
            }
        }
    }

    // The first fast attempt is admitted only for a ready queue.
    // Registration, spurious repolls and selected retry all use waited.
    fn send_turn(&mut self,state:&mut Suspended<T,true>,wake:W,waited:bool,Ghost(f):Ghost<nat>)
        ->(out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
        requires old(self).inv(),old(self).owns(f,*old(state)),
            old(self).can_poll(true,old(state).role.ticket),
            !waited ==> old(state).role.ticket.is_none() && old(self).ready(true,None),
        ensures final(self).limit==old(self).limit,
            !waited ==> out.3.is_none(),
            out.0.is_some() || old(state).role.ticket.is_some() ==> final(self).wn==old(self).wn,
            final(self).rd@==old(self).rd@,
            final(self).wd@==due_after(old(self).writers@,old(self).wd@,old(state).role.ticket,out.0.is_some()),
            out.0.is_none() && old(state).role.ticket.is_some() ==> final(state).role.ticket==old(state).role.ticket,
            watch_change(old(self).writers@,final(self).writers@,final(state).role.ticket,Some(wake),out.1,out.3),
            old(self).accessible(false) ==> final(self).accessible(false),
            removal(old(self).readers@,final(self).readers@,out.2),out.0.is_none() ==> out.2.is_none(),
            final(self).inv(),final(self).log@.offered==old(self).log@.offered,
            final(self).closed==old(self).closed,final(self).log@.rl==old(self).log@.rl,
            advances(old(self).log@.wl,f,old(state).role.ticket,final(state).role.ticket),
            out.0.is_some()==final(state).payload.is_none(),
            out.0.is_some()==final(state).role.ticket.is_none(),
            out.0.is_some()==!final(self).log@.private.contains_key(f),
            out.0.is_some()==(!queued(old(self).writers@,old(state).role.ticket)
                && old(self).ready(true,old(state).role.ticket)),
            final(self).log@==(Journal{
                wl:update(old(self).log@.wl,f,old(state).role.ticket,final(state).role.ticket),
                accepted:if out.0.is_some() && out.0.unwrap().is_ok() {old(self).log@.accepted.push(old(state).payload.unwrap())}else{old(self).log@.accepted},
                returned:if out.0.is_some() && out.0.unwrap().is_err(){old(self).log@.returned.push(old(state).payload.unwrap())}else{old(self).log@.returned},
                private:if out.0.is_some(){old(self).log@.private.remove(f)}else{old(self).log@.private},
                ..old(self).log@}),
            forall|g:nat,t:Suspended<T,true>|g!=f && #[trigger] old(self).owns(g,t)
                ==> final(self).owns(g,t),
            match out.0 {
                None=>final(self).owns(f,*final(state)) && final(state).payload==old(state).payload &&
                    final(self).fifo@==old(self).fifo@ &&
                    queued(final(self).writers@,final(state).role.ticket),
                Some(Ok(()))=>!old(self).closed &&
                    final(self).fifo@==old(self).fifo@.push(old(state).payload.unwrap()) &&
                    final(self).log@.accepted==old(self).log@.accepted.push(old(state).payload.unwrap()),
                Some(Err(v))=>old(self).closed && Some(v)==old(state).payload &&
                    final(self).fifo@==old(self).fifo@ && final(self).log@.returned==old(self).log@.returned.push(v),
            },
    {
        let prior=state.role.ticket;
        let before=self.wn;
        assert(prior.is_some() ==> self.log@.wl.contains_key(prior.unwrap()));
        assert(!self.log@.wl.contains_key(self.wn));
        let used=self.fifo.len();
        let (grant,observer)=prepare(&mut self.writers,&mut self.wd,&mut self.wn,&mut state.role.ticket,
            wake,used,self.limit,self.closed,true,Ghost(self.log@.wl.dom()));
        let out=if grant {
            let result=send(&mut self.fifo,self.closed,self.limit,&mut state.payload,
                &mut self.readers,&mut self.writers,self.rn,&mut self.wn,&mut state.role.ticket,
                observer.unwrap(),waited,Ghost(self.log@.rl.dom()),Ghost(self.log@.wl.dom()));
            proof {
                assert(result.0.is_some());
                rerank(old(self).readers@,self.readers@,self.log@.rl.dom(),None,result.2,used as nat,self.fifo@.len());
                rerank(old(self).writers@,self.writers@,self.log@.wl.dom(),prior,result.3,
                    if used<self.limit {1nat}else{0nat},if self.fifo@.len()<self.limit {1nat}else{0nat});
            }
            result
        } else {(None,observer,None,None)};
        let ghost mut history=self.log@;
        proof {
            advance(history.wl,f,prior,state.role.ticket,before);
            move_unique(history.wl,f,prior,state.role.ticket);
            move_offer(history.wl,f,prior,state.role.ticket,history.private);
            history.wl=update(history.wl,f,prior,state.role.ticket);
            if out.0.is_some() {
                history.private=history.private.remove(f);
                assert(history.private.dom() =~= old(self).log@.private.dom().remove(f));
                if out.0.unwrap().is_ok() {
                    history.accepted=history.accepted.push(old(self).log@.private[f]);
                    assert(history.accepted =~= history.delivered+self.fifo@+history.discarded);
                } else {
                    history.returned=history.returned.push(old(self).log@.private[f]);
                }
            }
        }
        self.log=Ghost(history);
        proof {
            assert forall|g:nat,t:Suspended<T,true>|g!=f && #[trigger] old(self).owns(g,t)
                implies self.owns(g,t) by {
                assert(assigned(old(self).log@.wl,g,t.role.ticket));
            }
        }
        out
    }

    fn receive_turn(&mut self,state:&mut Suspended<(),false>,wake:W,Ghost(f):Ghost<nat>)
        ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
        requires old(self).inv(),old(state).payload.is_some(),
            old(self).can_poll(false,old(state).role.ticket),
            assigned(old(self).log@.rl,f,old(state).role.ticket),
        ensures final(self).limit==old(self).limit,
            final(self).wd@==old(self).wd@,
            final(self).rd@==due_after(old(self).readers@,old(self).rd@,old(state).role.ticket,out.0.is_some()),
            out.0.is_some() || old(state).role.ticket.is_some() ==> final(self).rn==old(self).rn,
            out.0.is_none() && old(state).role.ticket.is_some() ==> final(state).role.ticket==old(state).role.ticket,
            watch_change(old(self).readers@,final(self).readers@,final(state).role.ticket,Some(wake),out.1,None),
            old(self).accessible(true) ==> final(self).accessible(true),
            removal(old(self).writers@,final(self).writers@,out.2),out.0.is_none() ==> out.2.is_none(),
            out.0.is_some() && old(self).fifo@.len()==old(self).limit && !old(self).writers@.is_empty() ==> out.2.is_some(),
            final(self).inv(),final(self).log@.accepted==old(self).log@.accepted,
            final(self).closed==old(self).closed,final(self).log@.wl==old(self).log@.wl,
            final(self).log@.private==old(self).log@.private,
            advances(old(self).log@.rl,f,old(state).role.ticket,final(state).role.ticket),
            final(self).log@==(Journal{
                rl:update(old(self).log@.rl,f,old(state).role.ticket,final(state).role.ticket),
                delivered:if out.0.is_some() && out.0.unwrap().is_some(){old(self).log@.delivered.push(out.0.unwrap().unwrap())}else{old(self).log@.delivered},
                ..old(self).log@}),
            out.0.is_some()==final(state).payload.is_none(),out.0.is_some()==final(state).role.ticket.is_none(),
            out.0.is_some()==(!queued(old(self).readers@,old(state).role.ticket)
                && old(self).ready(false,old(state).role.ticket)),
            match out.0 {
                None=>queued(final(self).readers@,final(state).role.ticket) && final(self).fifo@==old(self).fifo@,
                Some(None)=>old(self).closed && old(self).fifo@.len()==0 && final(self).fifo@==old(self).fifo@,
                Some(Some(v))=>old(self).fifo@.len()>0 && v==old(self).fifo@[0] &&
                    final(self).fifo@==old(self).fifo@.drop_first() &&
                    final(self).log@.delivered==old(self).log@.delivered.push(v),
            },
    {
        let prior=state.role.ticket;
        let before=self.rn;
        let ghost mut history=self.log@;
        assert(prior.is_some() ==> history.rl.contains_key(prior.unwrap()));
        assert(!history.rl.contains_key(self.rn));
        let used=self.fifo.len();
        let (grant,observer)=prepare(&mut self.readers,&mut self.rd,&mut self.rn,&mut state.role.ticket,
            wake,used,self.limit,self.closed,false,Ghost(history.rl.dom()));
        let out=if grant {
            let result=receive(&mut self.fifo,self.closed,self.limit,&mut self.readers,&mut self.writers,
                &mut self.rn,self.wn,&mut state.role.ticket,observer.unwrap(),Ghost(history.rl.dom()),Ghost(history.wl.dom()));
            proof {
                assert(result.0.is_some());
                rerank(old(self).readers@,self.readers@,history.rl.dom(),prior,None,used as nat,self.fifo@.len());
                rerank(old(self).writers@,self.writers@,history.wl.dom(),None,result.2,
                    if used<self.limit {1nat}else{0nat},if self.fifo@.len()<self.limit {1nat}else{0nat});
            }
            result
        } else {(None,observer,None)};
        if out.0.is_some() {consume_pending(state);}
        proof {
            advance(history.rl,f,prior,state.role.ticket,before);
            move_unique(history.rl,f,prior,state.role.ticket);
            history.rl=update(history.rl,f,prior,state.role.ticket);
            if out.0.is_some() && out.0.unwrap().is_some() {
                let v=out.0.unwrap().unwrap();
                history.delivered=history.delivered.push(v);
                assert(history.accepted =~= history.delivered+self.fifo@+history.discarded);
            }
        }
        self.log=Ghost(history);
        out
    }

    fn batch_turn(&mut self,buffer:&mut VecDeque<T>)->(out:(bool,Option<(u128,W)>))
        requires old(self).inv(),old(buffer)@.len()==0,
        ensures final(self).limit==old(self).limit,
            final(self).rd@==old(self).rd@,final(self).wd@==old(self).wd@,
            removal(old(self).writers@,final(self).writers@,out.1),old(self).readers@==final(self).readers@,
            old(self).accessible(true) ==> final(self).accessible(true),
            final(self).closed==old(self).closed,
            final(self).inv(),final(self).fifo@.len()==0,old(self).fifo@==final(buffer)@,
            final(self).log@==(Journal{delivered:old(self).log@.delivered+final(buffer)@,..old(self).log@}),
            final(self).log@.accepted==old(self).log@.accepted,
            final(self).log@.rl==old(self).log@.rl,final(self).log@.wl==old(self).log@.wl,
            final(self).log@.private==old(self).log@.private,
    {
        let ghost mut history=self.log@;
        let result=receive_batch(&mut self.fifo,buffer,self.closed,self.limit,&mut self.writers,
            self.wn,Ghost(history.wl.dom()));
        proof {
            rerank(old(self).writers@,self.writers@,history.wl.dom(),None,result.1,
                if buffer@.len()<self.limit {1nat}else{0nat},1);
            history.delivered=history.delivered+buffer@;
            assert(history.accepted =~= history.delivered+self.fifo@+history.discarded);
        }
        self.log=Ghost(history);
        result
    }

    fn seal_turn(&mut self,discard:bool)
        ->(out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<VecDeque<T>>))
        requires old(self).inv(),
        ensures final(self).limit==old(self).limit,
            final(self).rd@==old(self).rd@,final(self).wd@==old(self).wd@,
            detached_maps(old(self).readers@,old(self).writers@,out.0),
            old(self).accessible(false) ==> final(self).accessible(false),
            old(self).accessible(true) ==> final(self).accessible(true),
            final(self).inv(),final(self).closed,out.0.is_some()==!old(self).closed,
            final(self).log@.accepted==old(self).log@.accepted,
            final(self).log@.delivered==old(self).log@.delivered,
            final(self).log@.rl==old(self).log@.rl,final(self).log@.wl==old(self).log@.wl,
            final(self).log@.private==old(self).log@.private,
            final(self).log@==(Journal{discarded:if discard {old(self).log@.discarded+old(self).fifo@}else{old(self).log@.discarded},..old(self).log@}),
            if discard {
                out.1.is_some() && out.1.unwrap()@==old(self).fifo@ && final(self).fifo@.len()==0 &&
                final(self).log@.accepted==final(self).log@.delivered+final(self).log@.discarded
            } else {out.1.is_none() && final(self).fifo@==old(self).fifo@},
    {
        let ghost mut history=self.log@;
        let out=seal_and_detach(&mut self.fifo,&mut self.closed,discard,&mut self.readers,
            &mut self.writers,self.rn,self.wn,self.limit,Ghost(history.rl.dom()),Ghost(history.wl.dom()));
        proof {
            if discard {
                history.discarded=history.discarded+out.1.unwrap()@;
                assert(history.accepted =~= history.delivered+history.discarded);
                assert(history.accepted =~= history.delivered+self.fifo@+history.discarded);
            }
        }
        self.log=Ghost(history);
        out
    }

    fn cancel_offer(&mut self,mut state:Suspended<T,true>,Ghost(f):Ghost<nat>)
        ->(out:(T,Option<W>,Option<(u128,W)>))
        requires old(self).inv(),old(self).owns(f,state),
        ensures final(self).limit==old(self).limit,
            final(self).rd@==old(self).rd@,final(self).wd@==remove_ticket(old(self).wd@,state.role.ticket),
            watch_change(old(self).writers@,final(self).writers@,state.role.ticket,None,out.1,out.2),
            old(self).accessible(false) ==> final(self).accessible(false),
            old(self).accessible(true) ==> final(self).accessible(true),
            old(self).readers@==final(self).readers@,
            final(self).closed==old(self).closed,
            final(self).inv(),Some(out.0)==state.payload,
            advances(old(self).log@.wl,f,state.role.ticket,None),
            final(self).log@==(Journal{cancelled:old(self).log@.cancelled.push(out.0),
                wl:update(old(self).log@.wl,f,state.role.ticket,None),
                private:old(self).log@.private.remove(f),..old(self).log@}),
            final(self).fifo@==old(self).fifo@,final(self).log@.accepted==old(self).log@.accepted,
            !final(self).log@.private.contains_key(f),final(self).log@.rl==old(self).log@.rl,
            out.1.is_some() ==> out.2.is_none(),
            state.role.ticket.is_none() ==> out.1.is_none() && out.2.is_none(),
            forall|g:nat,t:Suspended<T,true>|g!=f && #[trigger] old(self).owns(g,t)
                ==> final(self).owns(g,t),
    {
        let prior=state.role.ticket;
        let ghost mut history=self.log@;
        if let Some(id)=prior {reservation::release(&mut self.wd,id);}
        let (old_wake,forward)=drop_subscription(&mut state.role,&mut self.readers,&mut self.writers,
            self.wn,self.fifo.len(),self.limit,self.closed,Ghost(history.wl),Ghost(f));
        let value=consume_pending(&mut state);
        proof {
            let n=if self.fifo@.len()<self.limit {1nat}else{0nat};
            rerank(old(self).writers@,self.writers@,history.wl.dom(),prior,forward,n,n);
            move_unique(history.wl,f,prior,None);
            move_offer(history.wl,f,prior,None,history.private);
            history.wl=update(history.wl,f,prior,None);
            history.private=history.private.remove(f);
            history.cancelled=history.cancelled.push(value);
            assert(history.private.dom() =~= old(self).log@.private.dom().remove(f));
        }
        self.log=Ghost(history);
        proof {
            assert forall|g:nat,t:Suspended<T,true>|g!=f && #[trigger] old(self).owns(g,t)
                implies self.owns(g,t) by {
                assert(assigned(old(self).log@.wl,g,t.role.ticket));
            }
        }
        (value,old_wake,forward)
    }

    fn cancel_receive(&mut self,mut state:Suspended<(),false>,Ghost(f):Ghost<nat>)
        ->(out:(Option<W>,Option<(u128,W)>))
        requires old(self).inv(),assigned(old(self).log@.rl,f,state.role.ticket),
        ensures final(self).limit==old(self).limit,
            final(self).wd@==old(self).wd@,final(self).rd@==remove_ticket(old(self).rd@,state.role.ticket),
            watch_change(old(self).readers@,final(self).readers@,state.role.ticket,None,out.0,out.1),
            old(self).accessible(false) ==> final(self).accessible(false),
            old(self).accessible(true) ==> final(self).accessible(true),
            old(self).writers@==final(self).writers@,
            final(self).closed==old(self).closed,
            final(self).inv(),final(self).fifo@==old(self).fifo@,
            final(self).log@.accepted==old(self).log@.accepted,
            final(self).log@.wl==old(self).log@.wl,final(self).log@.private==old(self).log@.private,
            advances(old(self).log@.rl,f,state.role.ticket,None),
            final(self).log@==(Journal{rl:update(old(self).log@.rl,f,state.role.ticket,None),..old(self).log@}),
            out.0.is_some() ==> out.1.is_none(),
    {
        let prior=state.role.ticket;
        let ghost mut history=self.log@;
        if let Some(id)=prior {reservation::release(&mut self.rd,id);}
        let result=drop_subscription(&mut state.role,&mut self.readers,&mut self.writers,
            self.rn,self.fifo.len(),self.limit,self.closed,Ghost(history.rl),Ghost(f));
        proof {
            rerank(old(self).readers@,self.readers@,history.rl.dom(),prior,result.1,self.fifo@.len(),self.fifo@.len());
            move_unique(history.rl,f,prior,None);
            history.rl=update(history.rl,f,prior,None);
        }
        self.log=Ghost(history);
        result
    }
}
}
