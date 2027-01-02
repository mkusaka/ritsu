"""Check FIFO reservation cuts and metered commit order against the proof clients."""
import runpy
from pathlib import Path

helpers = runpy.run_path(str(Path(__file__).with_name("future-cuts.py")))
compact, body, source = helpers["compact"], helpers["body"], helpers["source"]
exact = helpers["exact"]


def check_admission(primitives, locks):
    # The selected fast path may bypass budget, but an immediate grant
    # must check it again after the user-provided Waker clone.
    exact(body(primitives, "impl Future for Acquire"), "fn poll(", """
        #[cfg(not(feature = "runtime-debug"))]
        return self.poll_grant(cx).map(OwnedPermit);
        #[cfg(feature = "runtime-debug")]
        {
            let this=self.get_mut();
            let result=Pin::new(&mut *this).poll_grant(cx);
            if this.ticket.is_some(){
                let resource=this.pool.as_ref().and_then(|pool|pool.debug.as_ref());
                if let Some((attempt,resource))=this.attempt.as_mut().zip(resource){attempt.pending(resource);}
            }
            result.map(|pool|{
                let hold=this.attempt.as_mut().zip(pool.debug.as_ref())
                    .map_or_else(Hold::default, |(attempt,resource)|{attempt.acquired(resource)});
                OwnedPermit(pool,hold)
            })
        }
    """)
    exact(locks, "fn try_lock(", """
        let guard=self.try_lock_raw()?;
        #[cfg(feature = "runtime-debug")]
        let guard=guard.observed(self.2.acquired());
        Some(guard)
    """)
    exact(locks, "fn try_lock_raw(", """
        let mut state=self.0.lock().unwrap();
        let reserved=state.reserved;
        let value=crate::primitives::try_lock_slot(&mut state.data,reserved)?;
        #[cfg(feature = "runtime-debug")]
        self.debug_owner(crate::runtime_debug::current_task());
        Some(MutexGuard{lock:self,value:Some(value),#[cfg(feature = "runtime-debug")] debug:Hold::default(),})
    """)
    exact(body(locks, "impl<'a,T> Future for Lock<"), "fn poll(", """
        let this=self.get_mut();
        assert!(!this.done,"lock future polled after completion");
        if this.ticket.is_none() && !crate::coop::exhausted(){
            if let Some(guard)=this.lock.try_lock_raw(){
                this.done=true;
                crate::coop::spend();
                #[cfg(feature = "runtime-debug")]
                let guard=guard.observed(this.attempt.acquired(&this.lock.2));
                return Poll::Ready(guard);
            }
        }
        let result=this.contended(cx);
        if result.is_ready(){this.done=true;}
        #[cfg(feature = "runtime-debug")]
        let result=result.map(|guard|guard.observed(this.attempt.acquired(&this.lock.2)));
        #[cfg(feature = "runtime-debug")]
        if result.is_pending(){
            if this.ticket.is_some(){this.attempt.pending(&this.lock.2);}
            crate::runtime_debug::waiting_at(
                crate::runtime_debug::Wait::Lock{
                    acquired_by:this.lock.1.load(std::sync::atomic::Ordering::Relaxed),
                },
                Some(this.attempt.site()),
            );
        }
        result
    """)
    exact(locks, "fn contended(", """
        let this=self;
        if this.ticket.is_some(){
            let mut state=this.lock.0.lock().unwrap();
            let State{data,reserved,queue,}=&mut *state;
            let(value,prior)=queue.claim_lock(data,reserved,&mut this.ticket);
            if prior.is_some_and(|old|old.will_wake(cx.waker())){return Poll::Pending;}
            if let Some(value)=value{
                #[cfg(feature = "runtime-debug")]
                this.lock.debug_owner(crate::runtime_debug::current_task());
                crate::coop::spend();
                return Poll::Ready(MutexGuard{lock:this.lock,value:Some(value),#[cfg(feature = "runtime-debug")] debug:Hold::default(),});
            }
        }
        let next=cx.waker().clone();
        let mut state=this.lock.0.lock().unwrap();
        let State{data,reserved,queue,}=&mut *state;
        let available=data.is_some()&&!*reserved;
        if this.ticket.is_none()&&available&&crate::coop::exhausted(){
            drop(state);
            crate::primitives::retire_committed(Some(next));
            return crate::coop::defer(cx);
        }
        let(value,old)=queue.poll_lock(data,reserved,&mut this.ticket,next);
        #[cfg(feature = "runtime-debug")]
        if value.is_some(){this.lock.debug_owner(crate::runtime_debug::current_task());}
        drop(state);
        let result=match value{
            None=>Poll::Pending,
            Some(value)=>Poll::Ready(MutexGuard{lock:this.lock,value:Some(value),#[cfg(feature = "runtime-debug")] debug:Hold::default(),}),
        };
        if result.is_ready(){crate::coop::spend();}
        crate::primitives::retire_observer(old);
        result
    """)
    exact(primitives, "fn claim_lock<T>(", "claim_mutex(slot,reserved,&self.pending,ticket)")
    exact(primitives, "fn poll_lock<T>(", """
        poll_lock(slot,reserved,&mut self.pending,&mut self.next,ticket,wake,)
    """)


def check_withdrawal(primitives, locks):
    # An undelivered permit and a selected waiter use different rollback
    # paths. The latter may forward a second callback, never the first.
    exact(body(primitives, "impl Drop for Delivery"), "fn drop(", """
        if let Some(pool)=&self.0 {release(pool);}
    """)
    exact(body(primitives, "impl Drop for OwnedPermit"), "fn drop(", """
        #[cfg(feature = "runtime-debug")] self.1.release();
        release(&self.0);
    """)
    exact(primitives, "fn release(pool:", """
        let mut state=pool.lock().unwrap();
        let Pool{coalesce,free,queue,}=&mut *state;
        let wake=give(&mut queue.pending,free,*coalesce);
        drop(state);
        request_grant(wake);
    """)
    exact(body(primitives, "impl Drop for Acquire"), "fn drop(", """
        if let (Some(pool),Some(_))=(&self.pool,self.ticket){
            let mut state=pool.lock().unwrap();
            let Pool{coalesce,free,queue,}=&mut *state;
            let(old,wake)=cancel_credit(&mut queue.pending,&mut self.ticket,free,*coalesce);
            drop(state);
            request_grant(wake);
            retire_observer(old);
        }
    """)

    exact(locks, "fn release(", """
        let mut state=self.0.lock().unwrap();
        #[cfg(feature = "runtime-debug")]
        self.debug_owner(0);
        restore_guard(&mut state.data,value);
        if state.queue.is_empty(){return;}
        let State{queue,reserved,..}=&mut *state;
        let wake=queue.select_lock(reserved);
        drop(state);
        if let Some(waker)=wake{
            #[cfg(feature = "runtime-debug")]
            let _source=crate::runtime_debug::from(crate::runtime_debug::Event::Lock,0);
            crate::primitives::wake_selected(waker);
        }
    """)
    for guard in ("MutexGuard", "OwnedMutexGuard"):
        exact(body(locks, "impl<T> Drop for " + guard), "fn drop(", """
            #[cfg(feature = "runtime-debug")] self.debug.release();
            self.lock.release(&mut self.value);
        """)
    exact(body(locks, "impl<T> Drop for Lock<"), "fn drop(", """
        if self.ticket.is_some(){
            let mut state=self.lock.0.lock().unwrap();
            let State{queue,reserved,..}=&mut *state;
            let(removed,wake)=queue.cancel_lock(reserved,&mut self.ticket);
            drop(state);
            if let Some(waker)=wake{crate::primitives::wake_selected(waker);}
            crate::primitives::retire_observer(removed);
        }
    """)
    exact(primitives, "fn cancel_lock(", """
        let(removed,next)=cancel_lock(&mut self.pending,reserved,ticket);
        (removed,next.map(|(_,w)|w))
    """)
    exact(primitives, "fn select_lock(", "select_lock(&mut self.pending,reserved).map(|(_,w)|w)")
    exact(primitives, "fn wake_selected(", "finish_observer(waker,Waker::wake);")
    exact(primitives, "fn retire_observer(", "if let Some(waker)=waker{finish_observer(waker,drop);}")
    exact(primitives, "fn finish_observer(", """
        finish_one((waker,finish),std::thread::panicking(),
            |(waker,finish)|{let _=crate::blocking::isolated(||finish(waker));},
            |(waker,finish)|finish(waker),);
    """)


def check_many(channel, many):
    for endpoint, one in (("Receiver", "false"), ("SingleReceiver", "true")):
        exact(body(many, f"impl<T> {endpoint}<T>"), "fn recv_many(",
              f"self.0.many::<{one}>(out,limit).await")
    exact(many, "fn many<const ONE:bool>(", """
        if limit==0{return 0;}
        let mut receive=self.recv::<ONE>();
        let(count,writer)=std::future::poll_fn(|cx|{
            receive.retry(cx,|shared,state,(),_|{
                let Ok((first,writer))=shared.pop(state) else{return(0,None);};
                let left=state.queue.len();
                let free=if state.closed{left}else{state.readers.unreserved(left)};
                let count=batch::append(&mut state.queue,out,first,free,limit);
                if count>1{shared.hint.publish(shared.limit,state.queue.len());}
                (count,writer)
            })
        }).await;
        if let Some(wake)=writer{wake_committed(wake);}
        count
    """)
    exact(channel, "fn recv<const ONE:bool>(", "Subscription{shared:&self.shared,pending:suspend(()),}")
    exact(channel, "fn retry<R>(", """
        if self.pending.role.ticket.is_none(){
            assert!(self.pending.payload.is_some(),"channel future polled after completion");
            let mut state=self.shared.state.lock().unwrap();
            if self.ready_first(&mut state){
                if crate::coop::exhausted(){drop(state);return crate::coop::defer(cx);}
                crate::coop::spend();
                return Poll::Ready(operation(self.shared,&mut state,consume_pending(&mut self.pending),false,));
            }
            drop(state);
        }
        self.queued(cx,operation)
    """)


def check(fair, primitives, channel, rendezvous, proof, payload, coop, priority, mailbox, hint, locks, fanout, many):
    check_many(channel, many)
    exact(body(channel, "impl WakeSet"), "fn deliver(", """
        if self.sleeping{available.notify_one();}
        #[cfg(feature = "runtime-debug")]
        let _source=crate::runtime_debug::from(crate::runtime_debug::Event::Channel,0);
        wake_pair::deliver(self.writer,self.reader,wake_committed);
    """)
    exact(channel, "fn wait_readable(", """
        let mut state=self.state.lock().unwrap();
        loop{
            let State{queue,closed,sleepers,readers,..}=&mut *state;
            if !enroll(sleepers,readers.unreserved(queue.len()),*closed){return state;}
            state=self.available.wait(state).unwrap();
            resume(&mut state.sleepers);
        }
    """)
    exact(body(channel, "impl<T> Consumers<T>"), "fn recv_batch_blocking(", """
        assert!(out.is_empty());
        let shared=&self.shared;
        let mut state=shared.wait_readable();
        let before=state.queue.len();
        if !detach_batch(&mut state.queue,out){return Err(RecvError);}
        shared.hint.publish(shared.limit,state.queue.len());
        let writer=if start_writer(before,shared.limit){state.writers.select()}else{None};
        drop(state);
        if let Some(wake)=writer{wake_committed(wake);}
        Ok(())
    """)
    exact(body(rendezvous, "impl<T> Drop for Offer<"), "fn drop(", """
        let Some(id)=self.ticket else{return};
        let mut state=self.channel.lock().unwrap();
        let observer=withdraw(&mut state.writers,id);
        let mut value=withdraw(&mut state.offers,id);
        drop(state);
        super::abandon_input(observer,None,&mut value);
    """)
    exact(rendezvous, "fn close(&self,guarded:bool)", """
        let mut state=self.0.lock().unwrap();
        if state.closed{return false;}
        state.closed=true;
        let readers=state.readers.batch();
        let writers=detach(&mut state.writers);
        drop(state);
        super::close_observers(readers.into_values().chain(writers.into_values()),guarded);
        true
    """)
    exact(rendezvous, "if let Some(id)=offer.ticket", """
        let accepted=!offers.contains_key(&id);
        if accepted||*closed{
            if crate::coop::exhausted(){
                drop(state);
                retire_committed(Some(wake));
                return crate::coop::defer(cx);
            }
            crate::coop::spend();
        }
        if accepted{
            offer.ticket=None;
            drop(state);
            retire_committed(Some(wake));
            return Poll::Ready(Ok(()));
        }
        if *closed{
            offer.ticket=None;
            let value=withdraw(offers,id).unwrap();
            drop(state);
            retire_committed(Some(wake));
            return Poll::Ready(Err(SendError(value)));
        }
        let old=refresh(writers,id,wake).unwrap();
        drop(state);
        crate::primitives::retire_observer(Some(old));
        return Poll::Pending;
    """)
    # The replaced observer may synchronously re-enter this direct receive.
    exact(rendezvous, "pub fn try_recv(&self)->Result<T,TryRecvError>", """
        let mut state=self.0.0.lock().unwrap();
        if state.closed{return Err(TryRecvError::Closed);}
        if state.readers.unreserved(state.offers.len())==0{return Err(TryRecvError::Empty);}
        let State{writers,offers,..}=&mut *state;
        let (observer,value)=accept(writers,offers).ok_or(TryRecvError::Empty)?;
        drop(state);
        wake_committed(observer);
        Ok(value)
    """)
    # A notify-before-poll race can repeat even if no transfer commits.
    exact(channel, "fn wait_for_retry(", """
        let mut immediate=true;
        std::future::poll_fn(|cx|{
            let result=Pin::new(&mut listener).poll(cx);
            #[cfg(feature = "runtime-debug")]
            if result.is_pending(){crate::runtime_debug::waiting(crate::runtime_debug::Wait::Channel);}
            if retry_charge::observe(&mut immediate,result.is_ready()){crate::coop::spend();}
            result
        }).await;
    """)
    state = body(fanout, "impl<T> State<T>")
    exact(state, "fn boundary(", """
        if index==0{&mut self.first}else{&mut self.history[index-1].1}
    """)
    exact(state, "fn retire(", """
        release_front(&mut self.history,&mut self.first)
    """)
    exact(fanout, "fn check(shared:", """
        let mut state=shared.state.lock().unwrap();
        if shared.watch{
            return observe(state.revision,state.closed,seen).map(|revision|match revision{
                Some(_)=>Ok(state.history.back().unwrap().0.clone()),
                None=>Err(broadcast::RecvError::Closed),
            });
        }
        match locate(state.revision,state.history.len(),state.closed,seen){
            Position::Wait=>None,
            Position::Closed=>Some(Err(broadcast::RecvError::Closed)),
            Position::Lagged(n)=>Some(Err(broadcast::RecvError::Lagged(n))),
            Position::Index(index)=>{
                leave(state.boundary(index));
                add_readers(state.boundary(index+1),1);
                Some(Ok(state.retire().unwrap_or_else(||state.history[index].0.clone())))
            }
        }
    """)
    publisher = body(fanout, "impl<T> Publisher<T>")
    exact(publisher, "fn snapshot(", """
        let state=self.0.state.lock().unwrap();
        let value=state.history.back().unwrap().0.clone();
        (value,state.revision,state.closed)
    """)
    exact(publisher, "fn replace(", """
        let mut state=self.0.state.lock().unwrap();
        let (next,closed)=match update::prepare(state.revision,state.closed,expected){
            update::Update::Closed=>return Err(SendError(value)),
            update::Update::Conflict=>{
                drop(state);
                drop(value);
                return Ok(None);
            }
            update::Update::Publish(next,closed)=>(next,closed),
        };
        let old=append(&mut state.history,self.0.limit,(Arc::new(value),0));
        state.revision=next;
        state.closed=closed;
        drop(state);
        self.0.changed.notify_guarded();
        Ok(old.map(|(value,_)|value))
    """)
    exact(fanout, "pub fn send_modify(", """
        loop{
            let (current,revision,closed)=self.0.snapshot();
            if closed{return false;}
            let mut value=T::clone(&current);
            drop(current);
            modify(&mut value);
            match self.0.replace(value,Some(revision)){
                Ok(Some(_))=>return true,
                Ok(None)=>{}
                Err(_)=>return false,
            }
        }
    """)
    exact(publisher, "fn subscribe(", """
        let shared=self.0.clone();
        let mut state=shared.state.lock().unwrap();
        state.receivers+=1;
        if !shared.watch{
            let end=state.history.len();
            add_readers(state.boundary(end),1);
        }
        let seen=state.revision;
        drop(state);
        Cursor{shared,seen}
    """)
    exact(body(fanout, "impl<T> Clone for Cursor<T>"), "fn clone(", """
        let shared=self.shared.clone();
        let mut state=shared.state.lock().unwrap();
        state.receivers+=1;
        if !shared.watch{
            let index=frontier(state.revision,state.history.len(),self.seen);
            add_readers(state.boundary(index),1);
        }
        drop(state);
        Self{shared,seen:self.seen,}
    """)
    exact(publisher, "fn send(&self,value:T)", """
        let mut state=self.0.state.lock().unwrap();
        let (next,closed,ok)=advance(state.revision,state.closed);
        if !ok||state.receivers==0{return Err(SendError(value));}
        let count=state.receivers;
        if self.0.limit==1&&state.history.capacity()==0{state.history.reserve_exact(1);}
        let evicted=append(&mut state.history,self.0.limit,(Arc::new(value),0));
        if let Some((_,waiting))=&evicted{
            add_readers(&mut state.first,*waiting);
        }
        state.revision=next;
        state.closed=closed;
        drop(state);
        self.0.changed.notify_guarded();
        drop(evicted);
        Ok(count)
    """)
    exact(body(fanout, "impl<T> Drop for Cursor<T>"), "fn drop(", """
        let mut state=self.shared.state.lock().unwrap();
        state.receivers-=1;
        if self.shared.watch{return;}
        if state.receivers==0{
            state.first=0;
            let old=std::mem::take(&mut state.history);
            drop(state);
            crate::primitives::run_batch(old,drop);
            return;
        }
        let index=frontier(state.revision,state.history.len(),self.seen);
        leave(state.boundary(index));
        let State{history,first,..}=&mut *state;
        let retired=release_prefix(history,first);
        drop(state);
        crate::primitives::run_batch(retired,drop);
    """)
    exact(fanout, "async fn recv(&mut self)->Result<Arc<T>,broadcast::RecvError>", """
        loop{
            std::future::poll_fn(crate::coop::poll_available).await;
            if let Some(value)=Self::check(&self.shared,&mut self.seen){
                crate::coop::spend();
                return value;
            }
            let wait=self.shared.changed.listen();
            if let Some(value)=Self::check(&self.shared,&mut self.seen){
                crate::coop::spend();
                return value;
            }
            super::wait_for_retry(wait).await;
        }
    """)
    exact(channel, "impl<T,const SEND:bool> Drop for EndpointGroup<T,SEND>", """
        fn drop(&mut self){self.shared.close(final_endpoint(SEND));}
    """)
    exact(channel, "fn close(&self,kind:CloseKind)", """
        let(discard,guarded)=policy(kind);
        let mut state=self.state.lock().unwrap();
        let State{queue,closed,..}=&mut *state;
        let(batch,discarded)=close_channel!(
            close_fifo(queue,closed,discard),state.readers.batch(),state.writers.batch());
        drop(state);
        let changed=batch.is_some();
        if let Some((readers,writers))=batch{
            self.available.notify_all();
            close_observers(readers.into_values().chain(writers.into_values()),guarded);
        }
        if let Some(values)=discarded{crate::primitives::run_batch(values,drop);}
        changed
    """)
    exact(channel, "fn close_guarded(", "self.shared().close(CloseKind::ProducersGone);")
    exact(channel, "fn close_observers(", """
        if guarded{observers.for_each(wake_committed);}else{wake_batch(observers);}
    """)
    exact(primitives, "fn wake_committed(", "let _=crate::blocking::isolated(||waker.wake());")
    check_admission(primitives, locks)
    check_withdrawal(primitives, locks)
    exact(hint, "fn publish(", """
        if let Some(occupied)=sample_occupancy(limit,used){
            store_hint(&self.occupied,occupied);
        }
    """)
    exact(hint, "fn probe(", """
        let misses=self.misses.load(Ordering::Relaxed);
        let mut left=hint::spins(probe_limit(misses));
        loop{
            let occupied=load_hint(&self.occupied);
            left=probe_again(left,sending,occupied);
            if left==0{
                if sending==occupied{self.misses.store(miss_count(misses),Ordering::Relaxed);}
                else if misses!=0{self.misses.store(0,Ordering::Relaxed);}
                break;
            }
            hint::spin_loop();
        }
    """)
    if channel.count(".hint.publish(") != 3 or channel.count(".hint.probe(") != 1:
        raise ValueError("review all channel probe sites")
    queue = body(fair, "impl FairQueue")
    exact(queue, "fn recover_exclusive(", """
        self.waiting.recover(ticket);
    """)
    for endpoint, method, argument, exclusive in [
        ("SingleSender", "send", "value", "true"),
        ("SingleReceiver", "recv", "", "true"),
        ("Sender", "send", "value", "false"),
        ("Receiver", "recv", "", "false"),
    ]:
        forward = f"self.0.{method}::<{exclusive}>({argument})"
        if method == "recv":
            forward = f'''let recv={forward};
                #[cfg(feature = "runtime-debug")] let recv=crate::runtime_debug::at(recv);
                recv'''
        exact(body(channel, f"impl<T> {endpoint}<T>"), f"pub fn {method}(", forward)
    exact(queue, "fn unreserved(", "reservation::unreserved(available,self.overdue.len())")
    exact(queue, "fn admits(", "reservation::admits(available,self.overdue.range(..ticket).count())")
    # The proof of a loss that wakes nobody. It names no forwarded observer.
    if "->(marked:Ghost<Set<u128>>)" not in proof or "covers(final(waiting)@.dom(),selected.remove(id)," not in proof:
        raise ValueError("review the invariant that a loss keeps")
    exact(queue, "fn grantable(", """
        match ticket{
            None=>closed||self.unreserved(available)>0,
            Some(id)=>!self.waiting.contains(id)&&(closed||self.admits(id,available)),
        }
    """)
    exact(payload, "fn grantable<W>(", """
        match ticket{
            None=>closed||unreserved(available,reserved)>0,
            Some(id)=>!waiting.contains_key(&id)&&(closed||admits(available,older)),
        }
    """)
    exact(primitives, "fn try_acquire(", """
        let mut state=self.0.lock().unwrap();
        #[cfg(not(feature = "runtime-debug"))]
        return take_signal(&mut state.free).then(||OwnedPermit(self.0.clone()));
        #[cfg(feature = "runtime-debug")]
        {
            if !take_signal(&mut state.free){return None;}
            drop(state);
            let hold=match &self.0.debug{
                Some(resource)=>resource.acquired(),
                None=>Hold::default(),
            };
            Some(OwnedPermit(self.0.clone(),hold))
        }
    """)
    exact(primitives, "fn poll_grant(", """
        let this=self.get_mut();
        if this.ticket.is_none(){
            let mut state=this.pool.as_ref().expect("completed acquisition").lock().unwrap();
            if needs_budget(this.ticket,state.free)&&crate::coop::exhausted(){drop(state);return crate::coop::defer(cx);}
            if take_signal(&mut state.free){
                drop(state); crate::coop::spend(); return Poll::Ready(commit_lease(&mut this.pool));
            }
        }
        let next=cx.waker().clone();
        let mut state=this.pool.as_ref().expect("completed acquisition").lock().unwrap();
        let Pool{free,queue,..}=&mut *state;
        if crate::coop::exhausted()&&needs_budget(this.ticket,*free){
            drop(state); retire_committed(Some(next)); return crate::coop::defer(cx);
        }
        let (ready,old)=poll_credit(&mut queue.pending,&mut queue.next,&mut this.ticket,free,next,);
        drop(state);
        let mut delivery=Delivery(stage_lease(&mut this.pool,ready));
        if ready{crate::coop::spend();}
        retire_observer(old);
        if ready{Poll::Ready(commit_lease(&mut delivery.0))}else{Poll::Pending}
    """)
    exact(primitives, "fn contains(&self,ticket:Ticket)", "self.pending.contains_key(&ticket)")
    exact(coop, "fn with_budget<T>(", """
        struct Reset(Option<u32>);
        impl Drop for Reset{fn drop(&mut self){LEFT.set(self.0);}}
        #[cfg(feature="diagnostics")]
        crate::diagnostics::count_poll_event(&crate::diagnostics::POLLS);
        let _guard=Reset(LEFT.replace(budget));
        poll()
    """)
    exact(coop, "fn defer<T>(", """
        #[cfg(feature="diagnostics")]
        crate::diagnostics::count_poll_event(&crate::diagnostics::BUDGET_YIELDS);
        cx.waker().wake_by_ref();
        Poll::Pending
    """)
    exact(coop, "fn yield_now(", """
        let mut first=true;
        poll_fn(|cx|{
            if std::mem::take(&mut first){
                #[cfg(feature="diagnostics")]
                crate::diagnostics::count_poll_event(&crate::diagnostics::EXPLICIT_YIELDS);
                cx.waker().wake_by_ref();
                Poll::Pending
            }else{Poll::Ready(())}
        }).await
    """)
    exact(coop, "fn exhausted(", "LEFT.get()==Some(0)")
    exact(coop, "fn poll_available(", "if exhausted(){defer(cx)}else{Poll::Ready(())}")
    exact(coop, "fn spend(", """
        if let Some(left)=LEFT.get(){
            LEFT.set(Some(verus_async::budget::charge(left).0));
        }
    """)
    exact(queue, "fn poll(", """
        let mut turn=Turn{granted:false,retired:None,};
        let Some(id)=*ticket else{
            let ready=closed||self.unreserved(available)>0;
            (turn.granted,turn.retired)=self.waiting.poll_retry(ticket,waker,ready);
            return turn;
        };
        if self.waiting.contains(id){
            (_,turn.retired)=self.waiting.poll_retry(ticket,waker,false);
        }else if closed||self.admits(id,available){
            reservation::release(&mut self.overdue,id);
            (turn.granted,turn.retired)=self.waiting.poll_retry(ticket,waker,true);
        }else{
            reservation::mark(&mut self.overdue,id);
            self.waiting.restore(id,waker);
        }
        turn
    """)
    exact(queue, "fn select(", "self.waiting.select().map(|(_,waker)|waker)")
    exact(queue, "fn abandon(", """
        if let Some(id)=ticket{reservation::release(&mut self.overdue,*id);}
        self.waiting.abandon(ticket)
    """)
    exact(primitives, "fn recover(", "recover(&self.pending,ticket);")
    exact(primitives, "fn restore(", """
        let absent=rejoin(&mut self.pending,ticket,waker);
        assert!(absent,"ticket was still waiting");
    """)
    exact(primitives, "fn select(&mut self)->Option<(Ticket,W)>", """
        if self.is_empty(){return None;}
        extract(&mut self.pending)
    """)
    # Pin both sides of the admission and payload proof. Fragment checks
    # alone cannot see an early return, a second charge or a moved unlock.
    exact(channel, "fn queued<R>(", """
        let wake=cx.waker().clone();
        if self.pending.role.ticket.is_none()&&self.shared.limit==1{self.shared.hint.probe(SEND);}
        let mut state=self.shared.state.lock().unwrap();
        let available=state.available(SEND,self.shared.limit);
        let closed=state.closed;
        if ONE{Self::queue(&mut state).recover_exclusive(&mut self.pending.role.ticket);}
        if crate::coop::exhausted()&&Self::queue(&mut state).grantable(self.pending.role.ticket,available,closed){
            drop(state);retire_committed(Some(wake));return crate::coop::defer(cx);
        }
        let turn=Self::queue(&mut state).poll(&mut self.pending.role.ticket,wake,available,closed);
        if turn.granted{crate::coop::spend();}
        let(result,old)=retry_cut!((turn.granted,turn.retired),
            operation(self.shared,&mut state,consume_pending(&mut self.pending),true));
        drop(state);
        match result{
            Some(result)=>{retire_committed(old);Poll::Ready(result)}
            None=>{
                crate::primitives::retire_observer(old);
                #[cfg(feature = "runtime-debug")]
                crate::runtime_debug::waiting(crate::runtime_debug::Wait::Channel);
                Poll::Pending
            }
        }
    """)
    exact(channel, "fn push(", """
        commit(&mut state.queue,state.closed,self.limit,value)?;
        self.hint.publish(self.limit,state.queue.len());
        let reader=state.readers.select();
        let writer=if pass_writer(waited,state.queue.len(),self.limit){state.writers.select()}else{None};
        Ok(WakeSet{sleeping:signal(state.sleepers),reader,writer,})
    """)
    exact(channel, "fn pop(", """
        let before=state.queue.len();
        let value=consume(&mut state.queue,state.closed)?;
        self.hint.publish(self.limit,state.queue.len());
        let writer=if start_writer(before,self.limit){state.writers.select()}else{None};
        Ok((value,writer))
    """)
    ordered = helpers["ordered"]
    ordered(body(payload, "fn push<T,W>("),
            "let turn=tracked_poll(writers,next,ticket,wake,limit-used,false,reserved,older,left,",
            "assert(turn.2);", "payload_transfer::send(fifo,false,limit,value)",
            "supply(readers,false,used,limit,", "finish_turn(writers,true,used,limit,id,")
    ordered(body(payload, "fn pop<T,W>("),
            "let turn=tracked_poll(readers,next,ticket,wake,used,false,reserved,older,left,",
            "assert(turn.2);", "payload_transfer::receive(fifo,false)",
            "finish_turn(readers,false,used,limit,id,", "supply(writers,true,used,limit,")
    drop = channel.split("DropforSubscription<", 1)
    if len(drop) != 2:
        raise ValueError("missing subscription cancellation")
    exact(drop[1].split("structWakeSet", 1)[0], "fn drop(", """
        if self.pending.role.ticket.is_none(){
            if SEND&&std::mem::needs_drop::<P>()&&self.pending.payload.is_some(){
                abandon_input(None,None,&mut self.pending.payload);
            }
            return;
        }
        let mut state=self.shared.state.lock().unwrap();
        let(old,forward)=cancel_retry!(
            Self::queue(&mut state).abandon(&mut self.pending.role.ticket),
            self.ready(&state),Self::queue(&mut state).select());
        let sleeping=!SEND&&signal(state.sleepers)&&state.readers.unreserved(state.queue.len())>0;
        drop(state);
        if sleeping{self.shared.available.notify_one();}
        if SEND&&std::mem::needs_drop::<P>(){
            abandon_input(old,forward,&mut self.pending.payload);
            return;
        }
        crate::primitives::retire_observer(old);
        if let Some(wake)=forward{crate::primitives::wake_selected(wake)}
    """)
    producer = channel.partition("impl<T>Producers<T>{")[2].partition("impl<T>Sender<T>{")[0]
    exact(producer, "fn try_send_with<P>(", """
        let shared=&self.shared;
        let mut state=shared.state.lock().unwrap();
        let available=state.available(true,shared.limit);
        let free=state.writers.unreserved(available);
        let input=admit_input(state.closed,free,input)?;
        let Ok(wake)=shared.push(&mut state,build(input),false)else{
            unreachable!("capacity was checked under the same lock")
        };
        drop(state);
        wake.deliver(&shared.available);
        Ok(())
    """)
    exact(channel, "async fn send_with<P>(", """
        let shared=self.shared();
        let mut waiting=Subscription::<_,_,true>{shared,pending:suspend(input),};
        let mut build=Some(build);
        let result=std::future::poll_fn(|cx|{
            waiting.retry(cx,|shared,state,input,waited|{
                if state.closed{return Err(SendError(input));}
                let build=build.take().expect("sent once");
                match shared.push(state,build(input),waited){
                    Ok(wake)=>Ok(wake),
                    Err(_)=>unreachable!("writer rechecked under the same lock"),
                }
            })
        }).await;
        result.map(|wake|wake.deliver(&shared.available))
    """)
    exact(channel, "fn wait_readable(", """
        let mut state=self.state.lock().unwrap();
        loop{
            let State{queue,closed,sleepers,readers,..}=&mut *state;
            if !enroll(sleepers,readers.unreserved(queue.len()),*closed){return state;}
            state=self.available.wait(state).unwrap();
            resume(&mut state.sleepers);
        }
    """)
    exact(channel, "fn ready_first(", """
        let available=state.available(SEND,self.shared.limit);
        state.closed||Self::queue(state).unreserved(available)>0
    """)
    exact(channel, "fn available(", """
        if sending { limit - self.queue.len() } else { self.queue.len() }
    """)
    exact(channel, "fn ready(&self,state:", """
        retry_ready(SEND,state.closed,state.queue.len(),self.shared.limit)
    """)
    exact(priority, "fn send_now(", """
        let shared=self.shared();
        let mut state=shared.state.lock().unwrap();
        if state.closed{
            if metered{crate::coop::spend();}
            return Err(TrySendError::Closed(value));
        }
        if state.queue.len()>=shared.limit{return Err(TrySendError::Full(value));}
        let State{queue,next,closed,}=&mut *state;
        let first=queue.is_empty();
        let exhausted=enqueue(queue,next,closed,priority,value);
        drop(state);
        if metered{crate::coop::spend();}
        if exhausted{shared.notify_closed();}
        else if first{shared.readable.notify_guarded();}
        Ok(())
    """)
    exact(priority, "fn recv_now(", """
        let shared=self.shared();
        let mut state=shared.state.lock().unwrap();
        let full=state.queue.len()==shared.limit;
        let Some((_,payload))=extract(&mut state.queue) else{
            return Err(if state.closed{
                if metered{crate::coop::spend();}
                TryRecvError::Closed
            }else{TryRecvError::Empty});
        };
        let empty=state.queue.is_empty();
        reset_after_extract(&mut state.next,empty);
        drop(state);
        if metered{crate::coop::spend();}
        if full{shared.writable.notify_guarded();}
        Ok(payload)
    """)
    exact(priority, "fn close(&self,discard:bool)", """
        let mut state=self.state.lock().unwrap();
        let changed=!state.closed;
        state.closed=true;
        let retired=discard.then(||detach(&mut state.queue));
        drop(state);
        if changed{self.notify_closed();}
        if let Some(values)=retired{crate::primitives::run_batch(values.into_values(),drop);}
        changed
    """)
    exact(priority, "fn try_send(", "self.send_now(priority,value,false)")
    exact(priority, "fn try_recv(", "self.recv_now(false)")
    # Only the closed branches are sound after receiver retirement. A
    # nonempty packed word can then point at the detached array.
    inner = mailbox.partition("impl<T>Inner<T>{")[2].partition("structProducers<T>")[0]
    exact(inner, "fn close(", """
        {
            let mut slots=self.slots.lock().unwrap();
            if slots.closed{return false;}
            slots.closed=true;
            self.tickets.close();
        }
        self.writable.notify_guarded();
        self.readable.notify_guarded();
        true
    """)
    exact(mailbox, "fn recv_now(", """
        let value={
            let mut slots=self.slots.lock().unwrap();
            let id=self.tickets.try_recv().map_err(|error|match error{
                tickets::RecvError::Empty=>TryRecvError::Empty,
                tickets::RecvError::Closed=>TryRecvError::Closed,
            })?;
            reclaim(&mut slots.values,id)
        };
        if metered{crate::coop::spend();}
        self.writable.notify_guarded();
        Ok(value)
    """)
    exact(mailbox, "fn send_now(", """
        let inner=&self.0.as_ref().0;
        {
            let mut slots=inner.slots.lock().unwrap();
            if slots.closed{return Err(TrySendError::Closed(value));}
            let Some(id)=vacancy(&slots.values)else{return Err(TrySendError::Full(value));};
            inner.tickets.try_send(id).expect("free slot implies ticket capacity");
            install(&mut slots.values,id,value);
        }
        if metered{crate::coop::spend();}
        inner.readable.notify_guarded();
        Ok(())
    """)
    exact(mailbox.partition("DropforReceiver<T>")[2], "fn drop(", """
        self.close();
        let discarded=retire(&mut self.inner.slots.lock().unwrap().values);
        crate::primitives::run_batch(discarded,drop);
    """)
    exact(mailbox, "fn try_send(", "self.send_now(value,false)")
    exact(mailbox, "fn try_recv(", "self.inner.recv_now(false)")
    for text, operation in [
        (channel, "impl<T> Clone for $endpoint<T>{fn clone(&self)->Self{Self(self.0.clone())}}"),
        (channel, "common!(Sender);"),
        (channel, "common!(Receiver);"),
        (channel, "observers!(SingleSender);"),
        (channel, "observers!(SingleReceiver);"),
        (channel, "type Producers<T>=EndpointGroup<T,true>;type Consumers<T>=EndpointGroup<T,false>;"),
        (channel, "pub struct Sender<T>(Arc<Producers<T>>);"),
        (channel, "pub struct Receiver<T>(Arc<Consumers<T>>);"),
        (channel, "pub struct SingleSender<T>(Producers<T>);"),
        (channel, "pub struct SingleReceiver<T>(Consumers<T>);"),
        (channel, "wait_for_retry(waiting.0.as_mut().unwrap()).await;waiting.1.take().unwrap()"),
        (channel, "impl<T> Drop for SendInput<T>{#[inline]fn drop(&mut self){if std::mem::needs_drop::<T>()&&self.0.is_some()&&std::thread::panicking(){abandon_input(None,None,&mut self.0);}}}"),
        (priority, "self.send_guarded(priority,super::SendInput(Some(value)))"),
        (priority, "value=super::wait_with_input(value,listener).await;input=super::SendInput(Some(value));"),
        (mailbox, "self.send_guarded(crate::channel::SendInput(Some(value)))"),
        (mailbox, "listener=Some(self.0.as_ref().0.writable.listen());}input=crate::channel::SendInput(Some(value));"),
        (rendezvous, "self.send_guarded(super::SendInput(Some(value)))"),
        (rendezvous, "let value=input.take();if *closed{"),
        (priority, "Err(TryRecvError::Empty)=>super::wait_for_retry(listener).await,"),
        (mailbox, "value=crate::channel::wait_with_input(value,wait).await;"),
        (mailbox, "crate::channel::wait_for_retry(wait).await;"),
        (priority, "loop{std::future::poll_fn(crate::coop::poll_available).await;let mut value=input.take();drop(input);value=match self.send_now(priority,value,true){"),
        (priority, "loop{std::future::poll_fn(crate::coop::poll_available).await;match self.recv_now(true){"),
        (priority, "let listener=self.shared().writable.listen();match self.send_now(priority,value,true){"),
        (priority, "let listener=self.shared().readable.listen();match self.recv_now(true){"),
        (mailbox, "loop{std::future::poll_fn(crate::coop::poll_available).await;let mut value=input.take();drop(input);value=match resolve_send(self.send_now(value,true)){"),
        (mailbox, "loop{std::future::poll_fn(crate::coop::poll_available).await;if let Some(done)=resolve_receive(self.inner.recv_now(true)){"),
        (mailbox, "if done.is_err(){crate::coop::spend();}return done.map_err(SendError);"),
        (mailbox, "if done.is_none(){crate::coop::spend();}return done.ok_or(RecvError);"),
        (channel, "if self.ready_first(&mut state){if crate::coop::exhausted(){drop(state);return crate::coop::defer(cx);}crate::coop::spend();return Poll::Ready(operation("),
        (channel, "if start_writer(before,shared.limit){state.writers.select()}else{None}"),
        (channel, "if !detach_batch(&mut state.queue,out){return Err(RecvError);}shared.hint.publish(shared.limit,state.queue.len());"),
        (channel, "let free=state.readers.unreserved(state.queue.len());if !permit_read(state.closed,free){return Err(TryRecvError::Empty);}let(value,writer)=shared.pop(&mut state)?;"),
        (rendezvous, "async fn send_guarded(&self,mut input:super::SendInput<T>)->Result<(),SendError<T>>{crate::coop::checkpoint().await;let mut offer=Offer{"),
        (rendezvous, "if crate::coop::exhausted()&&readers.grantable(request.ticket,offers.len(),*closed){drop(state);retire_committed(Some(wake));return crate::coop::defer(cx);}let turn=readers.poll("),
        (rendezvous, """
            let id=book(writers,next,wake);
            offer.ticket=Some(id);
            deposit(offers,id,value);
            let reader=readers.select();
            drop(state);
            if let Some(reader)=reader{wake_committed(reader);}
            Poll::Pending
        """),
        (rendezvous, """
            let turn=readers.poll(&mut request.ticket,wake,offers.len(),*closed);
            if turn.granted{crate::coop::spend();}
            let result=if !turn.granted{None}
                else if *closed{Some(Err(RecvError))}
                else{Some(Ok(accept(writers,offers).unwrap()))};
            drop(state);
            let Some(result)=result else{
                crate::primitives::retire_observer(turn.retired);
                return Poll::Pending;
            };
            let result=result.map(|(observer,value)|{wake_committed(observer);value});
            retire_committed(turn.retired);
            Poll::Ready(result)
        """),
        (rendezvous, "state.readers.unreserved(state.offers.len())==0"),
    ]:
        if text.count(compact(operation)) != 1:
            raise ValueError(f"review reservation site: {operation}")

    for code in (priority, mailbox):
        if code.count("crate::coop::spend();") != 4 or code.count("crate::coop::") != 6:
            raise ValueError("review pending and terminal budget charges")


if __name__ == "__main__":
    inputs = [source("crates/ritsu/" + path) for path in (
        "src/channel/fair.rs", "src/primitives.rs", "src/channel.rs",
        "src/channel/rendezvous.rs", "proofs/fair_channel.rs", "proofs/fair_payload.rs", "src/coop.rs",
        "src/channel/priority.rs", "src/mailbox.rs", "src/channel_hint.rs", "src/sync/locks.rs", "src/channel/fanout.rs",
        "src/channel/many.rs",
    )]
    check(*inputs)
    changes = [
        (12, "state.readers.unreserved(left)", "left"),
        (12, "(count,writer)}", "(0,writer)}"),
        (12, "wake_committed(wake);", "drop(wake);"),
        (2, "ifstart_writer(before,self.limit)", "iftrue"),
        (2, "ifstart_writer(before,self.limit)", "iffalse"),
        (2, "ifturn.granted{crate::coop::spend();}",
         "ifturn.granted{crate::coop::spend();}else{state.queue.pop_front();}"),
        (2, "ifcrate::coop::exhausted(){drop(state);returncrate::coop::defer(cx);",
         "ifcrate::coop::exhausted(){state.queue.pop_front();drop(state);returncrate::coop::defer(cx);"),
        (0, "self.waiting.recover(ticket)", "*ticket=None"),
        (1, "recover(&self.pending,ticket)", "*ticket=None"),
        (2, "ifONE{Self::queue", "if!ONE{Self::queue"),
        (2, "self.0.send::<true>", "self.0.send::<false>"),
        (2, "self.0.recv::<false>", "self.0.recv::<true>"),
        (2, "Self(self.0.clone())", "Self(self.0)"),
        (2, "common!(Receiver);", "observers!(Receiver);"),
        (2, "final_endpoint(SEND)", "final_endpoint(!SEND)"),
        (2, "typeConsumers<T>=EndpointGroup<T,false>", "typeConsumers<T>=EndpointGroup<T,true>"),
        (2, "state.readers.batch(),state.writers.batch()", "state.writers.batch(),state.readers.batch()"),
        (2, "close_fifo(queue,closed,discard)", "close_fifo(queue,closed,false)"),
        (2, "self.shared().close(CloseKind::ProducersGone)", "self.shared().close(CloseKind::ConsumersGone)"),
        (2, "self.writer,self.reader,wake_committed", "self.reader,self.writer,wake_committed"),
        (2, "observers.for_each(wake_committed)", "drop(observers)"),
        (2, "wake_batch(observers);", "drop(observers);"),
        (3, ".chain(writers.into_values())", ""),
        (1, "isolated(||waker.wake())", "isolated(||drop(waker))"),
        (7, "reset_after_extract(&mutstate.next,empty);", "reset_after_extract(&mutstate.next,true);"),
        (7, "enqueue(queue,next,closed,priority,value);", "enqueue(queue,next,&mutfalse,priority,value);"),
        (7, "discard.then(||detach(&mutstate.queue))", "Some(detach(&mutstate.queue))"),
        (11, "super::wait_for_retry(wait).await", "wait.await"),
        (11, "drop(state);crate::primitives::run_batch(old,drop);", "drop(old);drop(state);"),
        (11, "run_batch(retired,drop);", "run_batch(retired.into_iter().rev(),drop);"),
        (11, "release_prefix(history,first)", "Vec::new()"),
        (11, "add_readers(&mutstate.first,*waiting);", ""),
        (11, "history[index-1].1", "history[index].1"),
        (11, "update::prepare(state.revision,state.closed,expected)", "update::prepare(state.revision,state.closed,None)"),
        (11, "drop(state);drop(value);returnOk(None)", "drop(value);drop(state);returnOk(None)"),
        (11, "self.0.replace(value,Some(revision))", "self.0.replace(value,None)"),
        (11, "add_readers(state.boundary(end),1);", "add_readers(state.boundary(0),1);"),
        (11, "add_readers(state.boundary(index),1);", ""),
        (11, "add_readers(state.boundary(index+1),1);", ""),
        (11, "state.retire().unwrap_or_else", "None.unwrap_or_else"),
        (11, "self.0.changed.notify_guarded();drop(evicted);", "drop(evicted);self.0.changed.notify_guarded();"),
        (11, "crate::coop::spend();", ""),
        (2, "retry_charge::observe(&mutimmediate,result.is_ready())", "result.is_ready()"),
        (2, "retry_charge::observe(&mutimmediate,result.is_ready())", "false"),
        (2, "wait_for_retry(waiting.0.as_mut().unwrap()).await;", "waiting.0.as_mut().unwrap().await;"),
        (7, "super::wait_for_retry(listener).await", "listener.await"),
        (8, "crate::channel::wait_for_retry(wait).await", "wait.await"),
        (3, "crate::coop::checkpoint().await;", ""),
        (3, "letwriters=detach(&mutstate.writers);", "letwriters=detach(&mutstate.offers);"),
        (3, "drop(state);super::close_observers", "super::close_observers"),
        (3, "ifaccepted{offer.ticket=None;", "if*closed{offer.ticket=None;"),
        (3, "letvalue=withdraw(offers,id).unwrap();", "letvalue=withdraw(offers,99).unwrap();"),
        (3, "letold=refresh(writers,id,wake).unwrap();", "letold=wake;"),
        (3, "offer.ticket=Some(id);", ""),
        (3, "deposit(offers,id,value);", ""),
        (3, "letreader=readers.select();", "letreader=None;"),
        (3, "accept(writers,offers).unwrap()", "unreachable!()"),
        (3, "wake_committed(observer);value", "value"),
        (3, "retire_committed(turn.retired);", "drop(turn.retired);"),
        (3, "withdraw(&mutstate.offers,id)", "None"),
        (3, "withdraw(&mutstate.writers,id)", "None"),
        (2, "readers.unreserved(queue.len())", "queue.len()"),
        (2, "letbefore=state.queue.len();", "letbefore=0;"),
        (2, "if!detach_batch(&mutstate.queue,out)", "iftrue"),
        (10, "data.is_some()&&!*reserved", "data.is_some()"),
        (10, "assert!(!this.done,", "assert!(true,"),
        (10, "ifresult.is_ready(){this.done=true;}", ""),
        (1, "stage_lease(&mutthis.pool,ready)", "stage_lease(&mutthis.pool.clone(),ready)"),
        (1, "commit_lease(&mutthis.pool)", "commit_lease(&mutthis.pool.clone())"),
        (2, "self.pending.payload.is_some()", "true"),
        (10, "this.ticket.is_none()&&available", "available"),
        (10, "letreserved=state.reserved;", "letreserved=false;"),
        (10, "ifresult.is_ready(){crate::coop::spend();}", "crate::coop::spend();"),
        (10, "drop(state);letresult=matchvalue", "crate::primitives::retire_observer(old);drop(state);letresult=matchvalue"),
        (10, "old.will_wake(cx.waker())", "true"),
        (1, "claim_mutex(slot,reserved,&self.pending,ticket)", "claim_mutex(slot,reserved,&self.pending,&mutNone)"),
        (1, "release(pool);", ""),
        (1, "release(&self.0);", ""),
        (1, "free,*coalesce);drop(state);", "free,false);drop(state);"),
        (1, "drop(state);request_grant(wake);retire_observer(old);",
         "retire_observer(old);drop(state);request_grant(wake);"),
        (1, "request_grant(wake);retire_observer(old);",
         "retire_observer(old);request_grant(wake);"),
        (1, "drop(state);request_grant(wake);", "request_grant(wake);drop(state);"),
        (1, "request_grant(wake);", "drop(wake);"),
        (1, "(removed,next.map(|(_,w)|w))", "(next.map(|(_,w)|w),removed)"),
        (1, "finish_observer(waker,Waker::wake)", "finish_observer(waker,drop)"),
        (1, "crate::blocking::isolated(||finish(waker))", "finish(waker)"),
        (10, "self.lock.release(&mutself.value);", ""),
        (10, "restore_guard(&mutstate.data,value);", ""),
        (10, "queue.select_lock(reserved)", "None"),
        (10, "let(removed,wake)=queue.cancel_lock", "let(wake,removed)=queue.cancel_lock"),
        (10, "drop(state);ifletSome(waker)=wake{crate::primitives::wake_selected(waker);}crate::primitives::retire_observer(removed);",
         "crate::primitives::retire_observer(removed);drop(state);ifletSome(waker)=wake{crate::primitives::wake_selected(waker);}"),
        (10, "ifletSome(waker)=wake{crate::primitives::wake_selected(waker);}crate::primitives::retire_observer(removed);",
         "crate::primitives::retire_observer(removed);ifletSome(waker)=wake{crate::primitives::wake_selected(waker);}"),
        (2, ".hint.publish(self.limit,state.queue.len())", ".hint.publish(self.limit,0)"),
        (2, "self.shared.hint.probe(SEND);", "self.shared.hint.probe(SEND);returnPoll::Pending;"),
        (9, "load_hint(&self.occupied)", "true"),
        (9, "store_hint(&self.occupied,occupied)", "store_hint(&self.occupied,!occupied)"),
        (0, "self.overdue.len()", "0"),
        (0, "range(..ticket)", "range(..=ticket)"),
        (0, "reservation::mark(&mutself.overdue,id);", ""),
        (0, "self.waiting.restore(id,waker)", "self.waiting.restore(id+1,waker)"),
        (0, "reservation::release(&mutself.overdue,*id);", ""),
        (1, "take_signal(&mutstate.free).then", "true.then"),
        (1, "needs_budget(this.ticket,state.free)&&crate::coop::exhausted()", "false"),
        (1, "needs_budget(this.ticket,*free)", "false"),
        (1, "ifready{Poll::Ready(commit_lease(&mutdelivery.0))}else{Poll::Pending}", "Poll::Pending"),
        (1, "ifready{crate::coop::spend();}", ""),
        (1, "rejoin(&mutself.pending,ticket,waker)", "rejoin(&mutself.pending,self.next,waker)"),
        (2, "admit_input(state.closed,free,input)", "admit_input(false,free,input)"),
        (2, "permit_read(state.closed,free)", "permit_read(false,free)"),
        (2, "readers.unreserved(queue.len())", "queue.len()"),
        (3, "state.readers.unreserved(state.offers.len())", "state.offers.len()"),
        (4, "covers(final(waiting)@.dom(),selected.remove(id),", "covers(final(waiting)@.dom(),selected,"),
        (0, "self.overdue.range(..ticket).count()", "self.overdue.len()"),
        (2, "pass_writer(waited,", "pass_writer(false,"),
        (2, "start_writer(before,self.limit)", "start_writer(0,self.limit)"),
        (2, "start_writer(before,shared.limit)", "start_writer(0,shared.limit)"),
        (2, "letreader=state.readers.select();", "letreader=None;"),
        (2, "self.ready(&state),Self::queue", "false,Self::queue"),
        (2, "limit-self.queue.len()", "limit"),
        (0, "!self.waiting.contains(id)", "true"),
        (2, "consume_pending(&mutself.pending),true", "consume_pending(&mutself.pending),false"),
        (2, "turn.retired),operation(", "turn.retired),returnoperation("),
        (2, "letbefore=state.queue.len();letvalue=consume", "letbefore=0;letvalue=consume"),
        (2, "letwriter=ifpass_writer", "crate::coop::spend();letwriter=ifpass_writer"),
        (5, "tracked_poll(writers,", "poll_retry(writers,"),
        (5, "tracked_poll(readers,", "poll_retry(readers,"),
        (2, "letsleeping=!SEND&&", "letsleeping=SEND&&"),
        (2, "unreserved(state.queue.len())>0", "unreserved(state.queue.len())>1"),
        (2, "drop(state);ifsleeping", "ifsleeping"),
        (2, "abandon_input(old,forward,", "abandon_input(old,None,"),
        (2, "crate::primitives::wake_selected(wake)", "drop(wake)"),
        (2, "readers.unreserved(queue.len()),*closed", "queue.len(),*closed"),
        (2, "resume(&mutstate.sleepers);", ""),
        (2, "self.available.wait(state).unwrap();", "self.available.wait(state).unwrap();returnstate;"),
        (2, "ifstate.closed{returnErr(SendError(input));}", ""),
        (2, "shared.push(state,build(input),waited)", "shared.push(state,build(input),false)"),
        (2, "letbuild=build.take().expect", "letbuild=build.as_ref().expect"),
        (2, "letmutbuild=Some(build);", "letmutbuild=Some(build(input));"),
        (2, "drop(state);wake.deliver(&shared.available);", "wake.deliver(&shared.available);drop(state);"),
        (2, "ifturn.granted", "if!turn.granted"),
        (2, "drop(state);returncrate::coop::defer(cx);", "returncrate::coop::defer(cx);"),
        (5, "!waiting.contains_key(&id)", "true"),
        (6, "LEFT.set(self.0);", ""),
        (6, "diagnostics::EXPLICIT_YIELDS", "diagnostics::BUDGET_YIELDS"),
        (6, "cx.waker().wake_by_ref();", ""),
        (6, "LEFT.get()==Some(0)", "false"),
        (6, "ifexhausted(){defer(cx)}", "iffalse{defer(cx)}"),
        (7, "std::future::poll_fn(crate::coop::poll_available)", "crate::coop::checkpoint()"),
        (7, "self.send_now(priority,value,true)", "self.send_now(priority,value,false)"),
        (7, "self.recv_now(true)", "self.recv_now(false)"),
        (7, "letfirst=queue.is_empty();", "crate::coop::spend();letfirst=queue.is_empty();"),
        (8, "ifslots.closed{returnfalse;}", ""),
        (8, "ifslots.closed{returnErr(TrySendError::Closed(value));}", ""),
        (8, "self.close();letdiscarded", "letdiscarded"),
        (8, "slots.closed=true;self.tickets.close();", "self.tickets.close();"),
        (8, "tickets::RecvError::Closed=>TryRecvError::Closed", "tickets::RecvError::Closed=>TryRecvError::Empty"),
        (8, "ifmetered{crate::coop::spend();}self.writable.notify_guarded();", "self.writable.notify_guarded();ifmetered{crate::coop::spend();}"),
        (8, "ifdone.is_none()", "iftrue"),
        (8, "ifdone.is_err()", "iftrue"),
        (8, "ifmetered{crate::coop::spend();}inner.readable.notify_guarded();", "inner.readable.notify_guarded();ifmetered{crate::coop::spend();}"),
        (2, "abandon_input(None,None,&mutself.0);", ""),
        (7, "input=super::SendInput(Some(value));", ""),
        (8, "input=crate::channel::SendInput(Some(value));", ""),
        (3, "letvalue=input.take();", ""),
        (3, "ifaccepted||*closed", "if*closed"),
        (3, "ifturn.granted", "if!turn.granted"),
        (3, "readers.grantable(request.ticket,", "readers.grantable(None,"),
        (3, "retire_committed(turn.retired);Poll::Ready", "Poll::Ready"),
        (3, "drop(state);wake_committed(observer);Ok(value)", "wake_committed(observer);drop(state);Ok(value)"),
        (3, "wake_committed(observer);Ok(value)", "drop(observer);Ok(value)"),
        (3, "ifstate.closed{returnErr(TryRecvError::Closed);}", ""),
        (3, "drop(state);crate::primitives::retire_observer(Some(old));", "drop(old);drop(state);"),
    ]
    for index, old, new in changes:
        changed = inputs.copy()
        changed[index] = changed[index].replace(old, new)
        try:
            check(*changed)
        except ValueError:
            continue
        raise ValueError(f"accepted reservation mutation: {old}")
    print(f"Channel reservation cuts matched, {len(changes)} mutations rejected")
