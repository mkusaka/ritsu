#!/usr/bin/env python3
"""Guard the lock and callback boundaries of the observer and listener proofs."""
import runpy
import sys
from pathlib import Path

helpers = runpy.run_path(str(Path(__file__).with_name("future-cuts.py")))
compact, body = helpers["compact"], helpers["body"]
exact = helpers["exact"]


def check(source, registration):
    slot = body(registration, "impl AtomicWaker")
    exact(slot, "fn register(", """
        let next = observer.clone();
        let old = register(&mut *self.0.lock().unwrap(), next);
        super::retire_observer(old);
    """)
    exact(slot, "fn take(", "claim(&mut *self.0.lock().unwrap())")
    exact(slot, "fn wake(", "if let Some(waker)=self.take(){super::wake_selected(waker);}")
    exact(registration, "impl Drop for AtomicWaker", """
        fn drop(&mut self) {
            let slot=self.0.get_mut().unwrap_or_else(|poisoned|poisoned.into_inner());
            super::retire_observer(claim(slot));
        }
    """)
    exact(source, "fn wake_selected(", "finish_observer(waker,Waker::wake);")
    exact(source, "fn retire_observer(", """
        if let Some(waker)=waker {finish_observer(waker,drop);}
    """)
    exact(source, "fn finish_observer(", """
        finish_one((waker,finish),std::thread::panicking(),
            |(waker,finish)|{let _=crate::blocking::isolated(||finish(waker));},
            |(waker,finish)|finish(waker),);
    """)

    queue = body(registration, "impl WaitQueue")
    exact(queue, "fn register(", "self.0.listen()")
    exact(queue, "fn wake_one(", """
        let queue=&self.0;
        let next=queue.0.lock().unwrap().select();
        if let Some((_,waker))=next{
            if let Some(w)=waker{super::wake_selected(w);}
            true
        } else {false}
    """)
    exact(queue, "fn wake_all(", "self.0.notify_all()")
    storage = body(source, "impl EventQueue")
    exact(storage, "fn subscribe(", """
        let mut queue=state.lock().unwrap();
        let EventQueue{next,head,tail}=&mut *queue;
        subscribe_event(head,tail,next,None)
    """)
    exact(storage, "fn select(", "select_event(&mut self.head,&mut self.tail)")
    exact(storage, "fn batch(", "detach_event(&mut self.head,&mut self.tail)")
    event = body(source.partition("pubstructEvent(")[2], "impl Event")
    exact(event, "fn listen(", "Listener(Enrollment{ticket:self.subscribe(),queue:self.0.clone(),})")
    exact(event, "fn subscribe(", "EventQueue::subscribe(&self.0)")
    exact(event, "fn notify_all(", """
        let (head,tail)=self.0.lock().unwrap().batch();
        let count=usize::from(head.is_some())+tail.len();
        if tail.is_empty(){
            if let Some((_,Some(waker)))=head{wake_selected(waker);}
        } else {
            wake_batch(head.into_iter().map(|(_,w)|w).chain(tail.into_values()).flatten(),);
        }
        count
    """)
    exact(body(source, "Future for Enrollment<Q>"), "fn poll(", """
        let this=self.get_mut();
        if !listening(this.ticket){return Poll::Ready(());}
        let next=cx.waker().clone();
        let mut queue=this.queue.lock().unwrap();
        let EventQueue{head,tail,..}=&mut *queue;
        let replacement=refresh_event(head,tail,&mut this.ticket,Some(next));
        drop(queue);
        match replacement{
            Ok(old)=>{retire_observer(old);Poll::Pending}
            Err(unused)=>{retire_observer(unused);Poll::Ready(())}
        }
    """)
    exact(body(source, "Drop for Enrollment<Q>"), "fn drop(", """
        if listening(self.ticket){
            let old={
                let mut queue=self.queue.lock().unwrap();
                let EventQueue{head,tail,..}=&mut *queue;
                cancel_event(head,tail,self.ticket)
            };
            retire_observer(old.flatten());
        }
    """)
    exact(source, "fn wake_batch(", "run_batch(observers,Waker::wake);")
    exact(source, "fn run_batch<T>(", """
        let failure=visit_all(items,|item|{
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run(item)))
                .err().map(|payload|(payload,std::thread::panicking()))
        },|discard|{let _=crate::blocking::isolated(||drop(discard));},);
        if let Some(payload)=failure{std::panic::resume_unwind(payload);}
    """)


def check_guarded(source, readiness, polling, edge):
    exact(body(source, "impl Future for Listener"), "fn poll(", """
        Pin::new(&mut self.get_mut().0).poll(cx)
    """)
    exact(body(source, "impl EventQueue"), "fn notify_guarded(", """
        let (head,tail)={
            let mut queue=state.lock().unwrap();
            if empty_event(&queue.head,&queue.tail){return 0;}
            queue.batch()
        };
        let count=usize::from(head.is_some())+tail.len();
        if let Some((_,Some(waker)))=head{wake_committed(waker);}
        for waker in tail.into_values().flatten(){wake_committed(waker);}
        count
    """)
    exact(source, "fn wake_committed(", "let _=crate::blocking::isolated(||waker.wake());")
    borrowed = body(source, "impl BorrowedEvent")
    exact(borrowed, "fn listen(", """
        Enrollment{ticket:EventQueue::subscribe(&self.0),queue:&self.0,}
    """)
    exact(borrowed, "fn notify_guarded(", "EventQueue::notify_guarded(&self.0);")
    event = body(source.partition("pubstructEvent(")[2], "impl Event")
    exact(event, "fn notify_guarded(", "EventQueue::notify_guarded(&self.0)")
    exact(body(readiness, "impl Direction"), "fn notify_guarded(", """
        self.futures.notify_guarded();
        self.polls.notify_guarded();
    """)
    waiters = body(polling, "impl Waiters")
    exact(waiters, "fn subscribe(", """
        self.0.lock().unwrap().get_or_insert_with(Event::new).listen()
    """)
    exact(waiters, "fn notify_guarded(", """
        let event=self.0.lock().unwrap().clone();
        if let Some(event)=event{event.notify_guarded();}
    """)
    inline = body(edge, "impl Edge")
    exact(inline, "fn listen(", """
        let id={
            let mut state=self.state.lock().unwrap();
            let State{high,slot}=&mut *state;
            enroll(high,slot)
        };
        match id{
            Some(id)=>Registration::Direct(self,id),
            None=>Registration::Shared(self.overflow.get_or_init(Event::new).listen()),
        }
    """)
    exact(inline, "fn notify_guarded(", """
        let held={
            let mut state=self.state.lock().unwrap();
            let id=state.high;
            detach_edge(&mut state.slot,id)
        };
        if let Some(other)=self.overflow.get(){other.notify_guarded();}
        if let Some(waker)=held{let _=crate::blocking::isolated(||waker.wake());}
    """)
    exact(body(edge, "impl Future for Registration<'_>"), "fn poll(", """
        match self.get_mut(){
            Self::Shared(wait)=>Pin::new(wait).poll(cx),
            Self::Direct(edge,id)=>{
                let next=cx.waker().clone();
                let (pending,retired)=refresh_edge(&mut edge.state.lock().unwrap().slot,*id,next);
                crate::primitives::retire_observer(retired);
                if pending{Poll::Pending}else{Poll::Ready(())}
            }
        }
    """)
    exact(body(edge, "impl Drop for Registration<'_>"), "fn drop(", """
        if let Self::Direct(edge,id)=self{
            let old=detach_edge(&mut edge.state.lock().unwrap().slot,*id);
            crate::primitives::retire_observer(old);
        }
    """)


def check_park(word, public):
    parker = body(public, "impl Parker")
    exact(parker, "fn park(", "self.0.park();")
    exact(parker, "fn park_timeout(", """
        if self.0.claim(){return true;}
        let start=Instant::now();
        let mut guard=self.0.sleeping.lock().unwrap();
        while self.0.waiting(){
            let rest=duration.saturating_sub(start.elapsed());
            if rest.is_zero(){break;}
            guard=self.0.changed.wait_timeout(&self.0.sleeping,guard,rest);
        }
        self.0.finish()
    """)
    exact(body(public, "impl Unparker"), "fn unpark(", "self.0.wake();")
    state = body(word, "impl ParkState")
    exact(state, "fn park(", """
        if self.claim(){return;}
        let mut guard=self.sleeping.lock().unwrap();
        while self.waiting(){guard=self.changed.wait(guard).unwrap();}
        let ready=self.finish();
        debug_assert!(ready);
    """)
    exact(state, "fn wake(", "if self.advertise(){self.notify_registered();}")
    exact(state, "fn notify_registered(", """
        let _guard=self.sleeping.lock().unwrap();
        self.changed.notify_one();
    """)


def check_writer(locks):
    """Preserve the mutex and callback order projected by writer_physical.rs."""
    drain = body(locks, "impl<'a,T> Future for Drain<'a,T>")
    exact(drain, "fn poll(", """
        let this=self.get_mut();
        let mut data=this.lock.data.lock().unwrap();
        let count=data.references;
        let value=if let Some(value)=reserve(&mut data.value,count) {
            value
        } else {
            if data.writer.as_ref().is_some_and(|w|w.will_wake(cx.waker())) {
                return Poll::Pending;
            }
            drop(data);
            let next=cx.waker().clone();
            let mut data=this.lock.data.lock().unwrap();
            let (ready,old)=wait_writer(data.references,&mut data.writer,next);
            drop(data);
            crate::primitives::retire_observer(old);
            if !ready {return Poll::Pending;}
            this.lock.take_exclusive().unwrap()
        };
        Poll::Ready(RwLockWriteGuard{
            lock:this.lock,permit:lock_steps::withdraw(&mut this.permit),value:Some(value),
        })
    """)
    exact(locks, "impl<T> Drop for Drain<'_, T>", """
        fn drop(&mut self){
            if self.permit.is_some(){
                let old=claim(&mut self.lock.data.lock().unwrap().writer);
                crate::primitives::retire_observer(old);
            }
        }
    """)
    lock = body(locks, "impl<T> RwLock<T>")
    exact(lock, "fn write(", """
        let permit=self.gate.acquire().await;
        Drain{lock:self,permit:Some(permit),}.await
    """)
    exact(lock, "fn take_exclusive(", """
        let mut cell=self.data.lock().unwrap();
        let count=cell.references;
        reserve(&mut cell.value,count)
    """)
    exact(lock, "fn leave(", """
        drop(value.take());
        let wake={
            let mut data=self.data.lock().unwrap();
            let Shared{references,writer,..}=&mut *data;
            finish_reader(references,writer)
        };
        if let Some(wake)=wake {crate::primitives::wake_selected(wake);}
    """)
    exact(lock, "fn put_back(", "restore_guard(&mut self.data.lock().unwrap().value,value);")
    exact(locks, "impl<L> Drop for GuardOwner<L>", """
        fn drop(&mut self) {
            if let Some(owner)=guard_steps::take_on_panic(&mut self.0,std::thread::panicking()) {
                let _=crate::blocking::isolated(||drop(owner));
            }
        }
    """)
    exact(locks, "struct OwnedRwLockWriteGuard<T>", """
        _permit:Option<OwnedPermit>,lock:GuardOwner<RwLock<T>>,value:Option<Arc<T>>,
    """)
    for guard in ("RwLockWriteGuard<'_, T>", "OwnedRwLockWriteGuard<T>"):
        destructor = body(locks, "impl<T> Drop for " + guard)
        exact(destructor, "fn drop(", "self.lock.put_back(&mut self.value);")


def writer_controls(locks):
    mutate = runpy.run_path(str(Path(__file__).with_name("mutate.py")))["mutate"]
    check_writer(locks)
    controls = [
        ("drop(data);letnext=cx.waker().clone();", "letnext=cx.waker().clone();"),
        ("drop(data);crate::primitives::retire_observer(old);", "drop(old);"),
        ("lock_steps::withdraw(&mutthis.permit)", "None"),
        ("self.permit.is_some()", "self.permit.is_none()"),
        ("crate::blocking::isolated(||drop(owner))", "drop(owner)"),
        ("drop(value.take());", ""),
        ("finish_reader(references,writer)", "None"),
        ("restore_guard(&mutself.data.lock().unwrap().value,value);", ""),
        ("_permit:Option<OwnedPermit>,lock:GuardOwner<RwLock<T>>,", "lock:GuardOwner<RwLock<T>>,_permit:Option<OwnedPermit>,"),
    ]
    for old, new in controls:
        changed = mutate(locks, old, new)
        try:
            check_writer(changed)
        except ValueError:
            continue
        raise ValueError(f"missed writer mutation: {old}")
    print(f"Writer cuts matched, {len(controls)} source mutations rejected")


def main(root):
    src = root / "crates/ritsu/src"
    sources = [compact((src / file).read_text()) for file in
               ("primitives.rs", "primitives/registration.rs")]
    check(*sources)
    writer_controls(compact((src / "sync/locks.rs").read_text()))
    controls = [
        (1, "super::retire_observer(old);"), (1, "super::retire_observer(claim(slot));"),
        (1, "super::wake_selected(waker);"), (1, "queue.0.lock().unwrap().select()"),
        (0, "std::thread::panicking()"), (0, "finish_observer(waker,drop);"),
        (0, "ticket:self.subscribe()"), (0, "refresh_event(head,tail,&mutthis.ticket,Some(next))"),
        (0, "drop(queue);matchreplacement"), (0, "retire_observer(old);Poll::Pending"),
        (0, "retire_observer(unused);Poll::Ready(())"), (0, "cancel_event(head,tail,self.ticket)"),
        (0, "retire_observer(old.flatten());"),
        (0, "self.0.lock().unwrap().batch()"), (0, ".chain(tail.into_values())"),
        (0, "run_batch(observers,Waker::wake);"), (0, "std::panic::resume_unwind(payload);"),
    ]
    for index, operation in controls:
        changed = sources.copy()
        changed[index] = changed[index].replace(operation, "")
        try:
            check(*changed)
        except ValueError:
            continue
        raise ValueError(f"missed observer mutation: {operation}")
    print(f"Observer and listener cuts matched, {len(controls)} source mutations rejected")
    guarded = [sources[0]] + [compact((src / "io" / name).read_text()) for name in
                              ("readiness.rs", "polling.rs", "edge.rs")]
    check_guarded(*guarded)
    changes = [
        (0, "Pin::new(&mutself.get_mut().0).poll(cx)", "Poll::Ready(())"),
        (0, "queue.batch()", "(None,Tail::new())"),
        (0, "tail.into_values().flatten()", "tail.into_values().flatten().take(1)"),
        (0, "crate::blocking::isolated(||waker.wake())", "waker.wake()"),
        (0, "ticket:EventQueue::subscribe(&self.0)", "ticket:0"),
        (0, "EventQueue::notify_guarded(&self.0);", ""),
        (0, "EventQueue::notify_guarded(&self.0)}", "self.notify_all()}"),
        (1, "self.futures.notify_guarded();", ""), (1, "self.polls.notify_guarded();", ""),
        (2, ".get_or_insert_with(Event::new)", ".insert(Event::new())"),
        (2, "event.notify_guarded();", "event.notify_all();"),
        (3, "self.overflow.get_or_init(Event::new).listen()", "Event::new().listen()"),
        (3, "detach_edge(&mutstate.slot,id)", "state.slot.as_ref().and_then(|(_,w)|w.clone())"),
        (3, "other.notify_guarded();", ""), (3, "crate::blocking::isolated(||waker.wake())", "waker.wake()"),
        (3, "Pin::new(wait).poll(cx)", "Poll::Ready(())"),
        (3, "unwrap().slot,*id,next", "unwrap().slot,0,next"),
        (3, "crate::primitives::retire_observer(retired);", "drop(retired);"),
        (3, "unwrap().slot,*id);", "unwrap().slot,0);"),
        (3, "crate::primitives::retire_observer(old);", "drop(old);"),
    ]
    for index, operation, replacement in changes:
        changed = guarded.copy()
        if changed[index].count(operation) != 1:
            raise ValueError(f"ambiguous publication mutation: {operation}")
        changed[index] = changed[index].replace(operation, replacement)
        try:
            check_guarded(*changed)
        except ValueError:
            continue
        raise ValueError(f"missed guarded publication mutation: {operation}")
    print(f"Guarded publication cuts matched, {len(changes)} source mutations rejected")
    park = [compact((src / "primitives" / name).read_text()) for name in ("park.rs", "signals.rs")]
    check_park(*park)
    for index, operation in [
        (0, "let_guard=self.sleeping.lock().unwrap();"), (0, "self.advertise()"),
        (0, "whileself.waiting()"), (1, "self.0.claim()"), (1, "self.0.waiting()"),
        (1, "self.0.finish()"),
    ]:
        changed = park.copy()
        changed[index] = changed[index].replace(operation, "")
        try:
            check_park(*changed)
        except ValueError:
            continue
        raise ValueError(f"missed park mutation: {operation}")
    print("Parker cuts matched, six source mutations rejected")


if __name__ == "__main__":
    main(Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1])
